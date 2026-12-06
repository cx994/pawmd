//! The sync runtime behind [`super::Cloud`] (cloud-sync.md §6.3): a thread
//! per synced folder that decides when to sync and runs
//! [`local::sync_folder`] (never on the main thread), a file watcher and a
//! live feed per folder that wake it, and a pump on the main thread that
//! turns what the threads report into the [`super::Cloud`] status.
//!
//! When a folder syncs: 3 s after its files stop changing (at most 30 s
//! after the first change); when the live feed says another device moved
//! the head (polling the head every 60 s while the feed is down); when a
//! window comes forward; at start and hourly (a full scan); and again after
//! a failure, as [`local::retry_at`] says. Before each sync the windows save
//! what they hold, so a download never meets an unsaved edit of the same
//! file (and if one comes in between, the save refuses to write over it).

use fdl_core::remote::cloud::api::{self, DeletedLibrary, Export, Library, Usage, User};
use fdl_core::remote::cloud::live;
use fdl_core::remote::cloud::local::{self, Device, Done, Home, Link, Run};
use fdl_core::remote::cloud::status::{Phase, SyncState};
use fdl_core::remote::engine;
use fdl_core::remote::{Error, Http};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// After the last change (the editor saves 0.5 s into a pause in typing).
const QUIET: Duration = Duration::from_millis(1500);
const MOST: Duration = Duration::from_secs(30);
const FULL_SCAN: Duration = Duration::from_secs(3600);
const POLL: Duration = Duration::from_secs(60);
const LIVE_MAX_BACKOFF: Duration = Duration::from_secs(300);
const PING: Duration = Duration::from_secs(45);
/// A file sync just wrote, reported by the watcher within this and still as sync left it, is sync's own write.
const OWN_WRITE: Duration = Duration::from_secs(5);
/// What quitting waits for an upload under way.
pub const QUIT_WAIT: Duration = Duration::from_secs(5);

/// What the threads tell the main thread.
pub enum Event {
    /// Token (None: signed out) and this device, read off the main thread at start.
    Boot(Option<String>, Device),
    Folder(String, SyncState),
    /// The service refused the session.
    Expired,
    Account { usage: Option<Usage>, sign_ins: Option<Vec<api::SignInMethod>>, libraries: Option<Vec<Library>>, sessions: Option<Vec<api::Session>>, deleted: Option<Vec<DeletedLibrary>>, export: Option<Option<Export>> },
    /// A way to sign in added or taken away: the account's ways now, or why not (`auth::link`).
    SignIns(Result<Vec<api::SignInMethod>, String>),
    /// A device was signed out from here (Settings › Sync); Err: why not.
    Revoked(Result<(), String>),
    /// A fresh one-time link to the latest export, to open in the browser; or why not.
    ExportLink(Result<String, String>),
    /// The account is gone from the service: sign out here.
    AccountDeleted,
    /// Folder `key`'s library was removed from the cloud at this device's asking (iOS: its copy here goes too).
    RemovedFromCloud(String),
    /// A library removed from the cloud is back: its folders here sync again.
    Restored(String),
    /// An account action failed (restoring, exporting, deleting): logged and shown.
    Failed(String),
    SignedIn(Result<(User, String), String>),
    /// A folder linked (turning sync on), or why not.
    Linked(String, Result<Link, Error>),
    /// A library downloaded into a new folder under a stand-in key: (stand-in key, folder, library).
    /// Save what the windows hold, then answer.
    Flush(Sender<()>),
}

enum Cmd { Dirty(Vec<String>), Pull, Now, Pause(bool), Stop }

struct Worker {
    tx: Sender<Cmd>,
    stop: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    _watcher: Option<notify::RecommendedWatcher>,
}

impl Drop for Worker {
    fn drop(&mut self) { self.stop.store(true, Ordering::SeqCst); let _ = self.tx.send(Cmd::Stop); }
}

/// What a folder's threads share with the runtime.
#[derive(Clone)]
pub struct Ctx {
    pub home: Home,
    pub http: Arc<dyn Http + Send + Sync>,
    pub token: String,
    pub user: String,
    pub device: Device,
    pub events: Sender<Event>,
}

impl Ctx {
    fn run(&self) -> Run<'_> {
        Run { home: &self.home, http: self.http.clone(), token: self.token.clone(), user: self.user.clone(), device: self.device.clone(), app: local::app_header(local::platform()) }
    }
}

pub struct Runtime {
    pub home: Home,
    pub http: Arc<dyn Http + Send + Sync>,
    pub events: Sender<Event>,
    pub token: Option<String>,
    pub device: Option<Device>,
    workers: HashMap<String, Worker>,
    pub states: HashMap<String, SyncState>,
    pub usage: Option<Usage>,
    pub libraries: Vec<Library>,
    /// Where the account is signed in, as last asked.
    pub sessions: Vec<api::Session>,
    pub deleted: Vec<DeletedLibrary>,
    pub export: Option<Export>,
    pub signing_in: Option<Arc<AtomicBool>>,
    /// The account's ways to sign in, and one being added (its provider; set to stop its wait).
    pub sign_ins: Vec<api::SignInMethod>,
    pub adding: Option<(String, Arc<AtomicBool>)>,
    pub sign_in_error: Option<String>,
    /// Cloud folders being brought to this computer, waiting for their folder to be listed: (folder, library).
    pub joining: Vec<(PathBuf, String)>,
    /// Folders being turned on (a library being made or joined).
    pub linking: std::collections::HashSet<String>,
    last_account: Option<Instant>,
}

impl Runtime {
    /// The runtime and the receiving end of its events; the session is read off the main thread.
    pub fn start() -> (Runtime, Receiver<Event>) {
        let (tx, rx) = channel();
        let home = Home::new();
        let rt = Runtime {
            http: http_for(&home.base, None), home: home.clone(), events: tx.clone(), token: None, device: None, workers: HashMap::new(), states: HashMap::new(),
            usage: None, libraries: vec![], sessions: vec![], deleted: vec![], export: None, signing_in: None, sign_ins: vec![], adding: None, sign_in_error: None, joining: vec![], linking: Default::default(), last_account: None,
        };
        std::thread::Builder::new().name("cloud-boot".into()).spawn(move || {
            let t = Instant::now();
            let token = home.token();
            if t.elapsed() > Duration::from_secs(1) { log(&format!("cloud: reading the session took {:.1} s", t.elapsed().as_secs_f32())) }
            match home.device() { Ok(d) => { let _ = tx.send(Event::Boot(token, d)); } Err(e) => log(&format!("cloud: no device id: {e}")) }
        }).ok();
        (rt, rx)
    }

    /// With the system proxy (found off the main thread; `scutil` can take a moment).
    pub fn set_proxy(&mut self, proxy: Option<String>) { self.http = http_for(&self.home.base, proxy.as_deref()); live::set_system_proxy(proxy); }

    pub fn ctx(&self) -> Option<Ctx> {
        let c = self.home.load();
        if c.expired { return None }
        Some(Ctx { home: self.home.clone(), http: self.http.clone(), token: self.token.clone()?, user: c.user?.id, device: self.device.clone()?, events: self.events.clone() })
    }

    /// Starts the threads of every linked folder that has none, stops those no longer linked.
    pub fn reconcile(&mut self) {
        let links = self.home.load().folders;
        self.workers.retain(|k, _| links.iter().any(|l| &l.key == k));
        let Some(ctx) = self.ctx() else { self.workers.clear(); return };
        for l in links {
            if self.workers.contains_key(&l.key) { continue }
            self.states.entry(l.key.clone()).or_insert_with(|| SyncState::Syncing { phase: Phase::Checking, done: 0, total: 0, bytes: None });
            self.workers.insert(l.key.clone(), Worker::start(ctx.clone(), l));
        }
    }

    pub fn stop_all(&mut self) { self.workers.clear() }
    pub fn stop(&mut self, key: &str) { self.workers.remove(key); self.states.remove(key); }

    fn send(&self, key: Option<&str>, cmd: impl Fn() -> Cmd) {
        for (k, w) in &self.workers { if key.is_none_or(|x| x == k) { let _ = w.tx.send(cmd()); } }
    }
    pub fn sync_now(&self, key: Option<&str>) { self.send(key, || Cmd::Now) }
    pub fn pull_all(&self) { self.send(None, || Cmd::Pull) }
    pub fn pause(&self, key: &str, paused: bool) { self.send(Some(key), || Cmd::Pause(paused)) }

    /// The account's usage and libraries, at most once a minute unless `force`d.
    pub fn refresh_account(&mut self, force: bool) {
        if !force && self.last_account.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) { return }
        let Some(token) = self.token.clone() else { return };
        self.last_account = Some(Instant::now());
        let (home, http, tx) = (self.home.clone(), self.http.clone(), self.events.clone());
        background("cloud-account", move || {
            let mut api = home.api(http, local::platform());
            api.token = Some(token);
            let me = api.me();
            if matches!(me, Err(Error::Auth(_))) { let _ = tx.send(Event::Expired); return }
            if let Some(url) = home.load().user.and_then(|u| u.picture) { fetch_avatar(&home, &*api.http, &url) }
            let (usage, sign_ins) = me.ok().map(|m| (m.usage, m.sign_ins)).unzip();
            let _ = tx.send(Event::Account { usage, sign_ins, libraries: api.libraries().ok(), sessions: api.sessions().ok(), deleted: api.deleted().ok(), export: api.exports().ok().map(|e| e.into_iter().next()) });
        });
    }

    /// Waits up to [`QUIT_WAIT`] for syncs under way, after telling every thread to stop.
    pub fn quit(&mut self) {
        let busy: Vec<Arc<AtomicBool>> = self.workers.values().map(|w| w.busy.clone()).collect();
        for w in self.workers.values() { w.stop.store(true, Ordering::SeqCst); let _ = w.tx.send(Cmd::Stop); }
        let until = Instant::now() + QUIT_WAIT;
        while busy.iter().any(|b| b.load(Ordering::SeqCst)) && Instant::now() < until { std::thread::sleep(Duration::from_millis(50)) }
        self.workers.clear();
    }

    pub fn is_paused(&self, key: &str) -> bool { self.workers.get(key).is_some_and(|w| w.paused.load(Ordering::SeqCst)) }
}

pub fn background(name: &str, f: impl FnOnce() + Send + 'static) { let _ = std::thread::Builder::new().name(name.into()).spawn(f); }

pub fn log(s: &str) { crate::logging::write(s) }

// ------------------------------------------------------------ one folder's threads

impl Worker {
    fn start(ctx: Ctx, link: Link) -> Worker {
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let busy = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(link.paused));
        let watcher = watch(&link.path, tx.clone());
        if watcher.is_none() { log(&format!("cloud: can't watch {}; syncing on the clock", link.path.display())) }
        {
            let (ctx, lib, tx, stop) = (ctx.clone(), link.library.clone(), tx.clone(), stop.clone());
            background("cloud-live", move || live_loop(&ctx, &lib, &tx, &stop));
        }
        {
            let (busy, paused, stop) = (busy.clone(), paused.clone(), stop.clone());
            background("cloud-sync", move || sync_loop(ctx, link, rx, busy, paused, stop));
        }
        Worker { tx, stop, busy, paused, _watcher: watcher }
    }
}

/// A watcher on `root` that reports changed synced files (an empty list: look at everything).
fn watch(root: &Path, tx: Sender<Cmd>) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    let base = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let plain = root.to_path_buf();
    let mut w = notify::recommended_watcher(move |r: notify::Result<notify::Event>| {
        let paths = match r {
            Ok(e) if e.need_rescan() => vec![],
            Ok(e) => {
                let rel: Vec<String> = e.paths.iter().filter_map(|p| p.strip_prefix(&base).or_else(|_| p.strip_prefix(&plain)).ok()).map(|p| p.to_string_lossy().replace('\\', "/")).filter(|p| !p.is_empty() && engine::synced(p)).collect();
                if rel.is_empty() { return }
                rel
            }
            Err(_) => vec![],
        };
        let _ = tx.send(Cmd::Dirty(paths));
    }).ok()?;
    w.watch(root, notify::RecursiveMode::Recursive).ok()?;
    Some(w)
}

/// The live feed of `library`: a head moved elsewhere → pull. Reconnects with
/// backoff (to 5 min) and pulls every minute while it can't.
fn live_loop(ctx: &Ctx, library: &str, tx: &Sender<Cmd>, stop: &AtomicBool) {
    let mut backoff = Duration::from_secs(1);
    let app = local::app_header(local::platform());
    // Across reconnects: a feed that can't connect at all (a network that lets no WebSocket through)
    // still pulls every minute, not only once the backoff has grown past one.
    let mut polled = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        match live::connect(&ctx.home.base, &ctx.token, &app, library) {
            Ok(mut feed) => {
                backoff = Duration::from_secs(1);
                let mut pinged = Instant::now();
                loop {
                    if stop.load(Ordering::SeqCst) { feed.close(); return }
                    match feed.read() {
                        Ok(Some(fdl_core::remote::cloud::api::Live::Head { .. })) => { let _ = tx.send(Cmd::Pull); }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                    if pinged.elapsed() > PING { if feed.ping().is_err() { break } pinged = Instant::now() }
                }
            }
            // The sync thread finds these out and says so; the feed has nothing more to try.
            Err(Error::Auth(_) | Error::NotFound(_) | Error::Upgrade) => return,
            Err(_) => {}
        }
        // Down: poll the head meanwhile, and come back later.
        let until = Instant::now() + backoff;
        while Instant::now() < until && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(250));
            if polled.elapsed() >= POLL { let _ = tx.send(Cmd::Pull); polled = Instant::now() }
        }
        backoff = (backoff * 2).min(LIVE_MAX_BACKOFF);
    }
}

/// Asks the main thread to save the windows' edits; waits up to 2 s.
fn flush(events: &Sender<Event>) {
    let (tx, rx) = channel();
    if events.send(Event::Flush(tx)).is_ok() { let _ = rx.recv_timeout(Duration::from_secs(2)); }
}

fn sync_loop(ctx: Ctx, link: Link, rx: Receiver<Cmd>, busy: Arc<AtomicBool>, paused: Arc<AtomicBool>, stop: Arc<AtomicBool>) {
    let key = link.key.clone();
    let report = |s: SyncState| { let _ = ctx.events.send(Event::Folder(key.clone(), s)); };
    // At start: a full scan.
    let mut due = !paused.load(Ordering::SeqCst);
    let (mut first_change, mut last_change): (Option<Instant>, Option<Instant>) = (None, None);
    let mut retry: Option<Instant> = None;
    let mut failures = 0u32;
    let mut blocked = false;
    let mut scanned = Instant::now();
    let mut state = ctx.home.last_state(&key).unwrap_or_default();
    // Files sync wrote, when, and as what (modified, length): their watcher events are its own while
    // they stay so; an edit in those seconds (another app saving after a pull) is not.
    let mut own: HashMap<String, (Instant, Option<(std::time::SystemTime, u64)>)> = HashMap::new();
    let stamp = |p: &str| std::fs::metadata(link.path.join(p)).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    if paused.load(Ordering::SeqCst) { report(match state { SyncState::Paused { .. } => state.clone(), _ => SyncState::Paused { done: 0, total: 0 } }) }
    loop {
        if stop.load(Ordering::SeqCst) { return }
        let now = Instant::now();
        let mut wake = [Some(scanned + FULL_SCAN), retry, last_change.map(|t| t + QUIET), first_change.map(|t| t + MOST)].into_iter().flatten().min().unwrap_or(now + FULL_SCAN);
        if due { wake = now }
        match rx.recv_timeout(wake.saturating_duration_since(now)) {
            Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(Cmd::Dirty(paths)) => {
                own.retain(|_, (t, _)| t.elapsed() < OWN_WRITE);
                if !paths.is_empty() && paths.iter().all(|p| own.get(p).is_some_and(|(_, s)| *s == stamp(p))) { continue }
                let t = Instant::now();
                first_change.get_or_insert(t);
                last_change = Some(t);
            }
            Ok(Cmd::Pull) => due = true,
            Ok(Cmd::Now) => { due = true; blocked = false; failures = 0 }
            Ok(Cmd::Pause(p)) => {
                paused.store(p, Ordering::SeqCst);
                let _ = ctx.home.update(|c| if let Some(l) = c.link_mut(&key) { l.paused = p });
                if p { if let SyncState::Syncing { done, total, .. } = state { state = SyncState::Paused { done, total }; report(state.clone()) } } else { due = true }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if stop.load(Ordering::SeqCst) { return }
        let now = Instant::now();
        let settled = last_change.is_some_and(|t| now >= t + QUIET) || first_change.is_some_and(|t| now >= t + MOST);
        let go = due || settled || retry.is_some_and(|t| now >= t) || now >= scanned + FULL_SCAN;
        if !go || paused.load(Ordering::SeqCst) || (blocked && !due) { continue }
        let changed = first_change.is_some();
        // Only an edit here (no pull asked for): the head is taken to be where it was.
        let edit = changed && !due;
        (due, first_change, last_change, retry) = (false, None, None, None);
        scanned = now;
        flush(&ctx.events);
        busy.store(true, Ordering::SeqCst);
        if changed { report(SyncState::Syncing { phase: Phase::Uploading, done: 0, total: 0, bytes: None }) }
        // The link as it is now (merge chosen, paused …).
        let link = ctx.home.load().link(&key).cloned().unwrap_or_else(|| link.clone());
        let last = Mutex::new(Instant::now() - Duration::from_secs(1));
        let progress = |p: Phase, done: u64, total: u64, bytes: Option<(u64, u64)>| {
            if total == 0 || !matches!(p, Phase::FirstUpload | Phase::FirstDownload) { return }
            let mut l = last.lock().unwrap();
            if l.elapsed() < Duration::from_millis(100) && done < total { return }
            *l = Instant::now();
            report(SyncState::Syncing { phase: p, done, total, bytes });
        };
        let sync = if edit { local::sync_edit } else { local::sync_folder };
        let r = sync(&ctx.run(), &link, &|| paused.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst), &progress);
        busy.store(false, Ordering::SeqCst);
        if let Ok((_, o)) = &r {
            let t = Instant::now();
            for p in o.downloaded.iter().chain(&o.merged).chain(o.conflicts.iter().map(|c| &c.0)) { own.insert(p.clone(), (t, stamp(p))); }
        }
        if let Ok((Done::Paused { .. }, _)) = &r { paused.store(true, Ordering::SeqCst); let _ = ctx.home.update(|c| if let Some(l) = c.link_mut(&key) { l.paused = true }); }
        match &r {
            Ok(_) => { failures = 0; blocked = false }
            Err(e) => {
                failures += 1;
                if matches!(e, Error::Auth(_)) { let _ = ctx.events.send(Event::Expired); }
                match local::retry_at(e, failures) {
                    Some(at) => retry = Some(Instant::now() + Duration::from_millis(at.saturating_sub(fdl_core::remote::cloud::now()))),
                    None => blocked = true,
                }
                log(&format!("cloud: {} didn't sync: {e}", link.path.display()));
            }
        }
        let next = local::folder_state(&state, &r);
        // The service's own trouble: say so only once it keeps on.
        let next = match (&r, &next) { (Err(Error::Other(_)), _) if failures < 3 => state.clone(), _ => next };
        state = next;
        ctx.home.set_last_state(&key, &state);
        report(state.clone());
    }
}

// ------------------------------------------------------------ actions off the main thread

/// The HTTP sync talks through: the shared one kept open between requests, NSURLSession on iOS.
fn http_for(base: &str, proxy: Option<&str>) -> Arc<dyn Http + Send + Sync> {
    #[cfg(target_os = "ios")]
    { let _ = (base, proxy); Arc::new(crate::url_session::NsHttp::new()) }
    #[cfg(not(target_os = "ios"))]
    local::http_for(base, proxy)
}

/// An account action off the main thread with a signed-in [`local::Api`]; its result as an event.
pub fn account_action(home: Home, http: Arc<dyn Http + Send + Sync>, token: String, tx: Sender<Event>, name: &'static str, f: impl FnOnce(&local::Api) -> Result<Option<Event>, Error> + Send + 'static) {
    background(name, move || {
        let mut api = home.api(http, local::platform());
        api.token = Some(token);
        match f(&api) {
            Ok(Some(e)) => { let _ = tx.send(e); }
            Ok(None) => {}
            Err(e) => { log(&format!("cloud: {name}: {e}")); let _ = tx.send(Event::Failed(e.to_string())); }
        }
    });
}

/// Where the account's picture at `url` is kept on this computer (GPUI's `img` has no HTTP client
/// here, so the picture is fetched once and shown from the file).
pub fn avatar_path(home: &Home, url: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    home.data.join("cloud-avatar").join(format!("{:016x}", h.finish()))
}

fn fetch_avatar(home: &Home, http: &(dyn Http + Send + Sync), url: &str) {
    let path = avatar_path(home, url);
    if path.exists() || !url.starts_with("https://") { return }
    let req = fdl_core::remote::Request { method: "GET".into(), url: url.into(), headers: vec![], body: None };
    match http.send(req) {
        Ok(r) if r.status == 200 && !r.body.is_empty() => {
            if let Some(dir) = path.parent() { let _ = std::fs::remove_dir_all(dir); let _ = std::fs::create_dir_all(dir); }
            let tmp = path.with_extension("part");
            if std::fs::write(&tmp, &r.body).is_ok() { let _ = std::fs::rename(&tmp, &path); }
        }
        Ok(r) => log(&format!("cloud: avatar: HTTP {}", r.status)),
        Err(e) => log(&format!("cloud: avatar: {e}")),
    }
}

/// Turns sync on for folder `key` at `path` (a new library named after it, or `join`).
pub fn link(home: Home, http: Arc<dyn Http + Send + Sync>, token: String, key: String, path: PathBuf, join: Option<String>, tx: Sender<Event>) {
    background("cloud-link", move || {
        let mut api = home.api(http, local::platform());
        api.token = Some(token);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "PawMD".into());
        let r = local::turn_on(&home, &api, &key, &path, &name, join.as_deref());
        let _ = tx.send(Event::Linked(key, r));
    });
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;

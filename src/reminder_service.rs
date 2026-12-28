//! Global singleton reminder scheduler & cross-document to-do coordinator.
//! Runs independently of any single `Workspace` window so reminders keep firing
//! while minimized to the Windows tray, catches up reminders missed during
//! sleep/restart, drives Nag Mode, and synchronizes mutations across open windows.

use fdl_core::model::{InlineReminder, TodoReminderItem};
use fdl_core::tasks::{self, DAY_MS, MINUTE_MS};
use gpui::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::task::{Poll, Waker};
use std::time::Duration;

/// Catch-up window on startup/resume: unacknowledged reminders up to 7 days old.
const CATCHUP_WINDOW_MS: i64 = 7 * DAY_MS;

/// Local-only persisted scheduler state (`quiet-md/reminder_state.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ReminderState {
    pub last_checked_ms: i64,
    /// `"{doc_id}|{block_ref}|{notify_ms}"` -> acknowledged timestamp (unix ms).
    pub acknowledged: HashMap<String, i64>,
    /// `"{doc_id}|{block_ref}"` -> snoozed until unix ms.
    pub snoozed_until: HashMap<String, i64>,
    /// `"{doc_id}|{block_ref}|{notify_ms}"` -> `(nag_count, last_nag_ms)`.
    pub nags: HashMap<String, (u32, i64)>,
}

/// One due/overdue reminder shown in the strong alert window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueAlert {
    pub key: String,
    pub item: TodoReminderItem,
    pub effective_notify_ms: i64,
    pub nag_count: u32,
}

#[derive(Default)]
struct WakeSignal {
    hit: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl WakeSignal {
    fn fire(&self) {
        self.hit.store(true, Ordering::Release);
        if let Some(w) = self.waker.lock().ok().and_then(|mut w| w.take()) { w.wake(); }
    }
    async fn wait(&self, timeout: Duration, bg: &BackgroundExecutor) {
        let mut timer = Box::pin(bg.timer(timeout));
        std::future::poll_fn(|cx| {
            if self.hit.swap(false, Ordering::AcqRel) { return Poll::Ready(()); }
            if let Ok(mut w) = self.waker.lock() { *w = Some(cx.waker().clone()); }
            if self.hit.swap(false, Ordering::AcqRel) { return Poll::Ready(()); }
            timer.as_mut().poll(cx).map(|_| ())
        }).await
    }
}

pub struct ReminderService {
    state: ReminderState,
    pending: Vec<DueAlert>,
    signal: Arc<WakeSignal>,
    generation: u64,
}

impl Global for ReminderService {}

fn state_path() -> PathBuf {
    if std::env::var_os("PAWMD_HOME").is_some() || std::env::var_os("PAWMD_FOLDERS").is_some() {
        return crate::store::Store::settings_dir().join("reminder_state.json");
    }
    dirs::data_local_dir().unwrap_or_else(fdl_core::vfs::temp_dir).join("pawmd").join("reminder_state.json")
}

fn load_state() -> ReminderState {
    fdl_core::vfs::read(state_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<ReminderState>(&b).ok())
        .unwrap_or_default()
}

fn save_state(state: &ReminderState) {
    let path = state_path();
    if let Some(dir) = path.parent() { let _ = fdl_core::vfs::create_dir_all(dir); }
    if let Ok(bytes) = serde_json::to_vec_pretty(state) {
        let _ = fdl_core::vfs::write(&path, bytes);
    }
}

fn alert_key(doc_id: &str, block_ref: &str, notify_ms: i64) -> String {
    format!("{doc_id}|{block_ref}|{notify_ms}")
}

fn item_key(doc_id: &str, block_ref: &str) -> String {
    format!("{doc_id}|{block_ref}")
}

/// Parse `"HH:mm"` into minutes since midnight (`0..1440`).
fn parse_hm_minutes(s: &str) -> Option<u32> {
    let s = s.trim().replace('：', ":");
    let (h, m) = s.split_once(':')?;
    let (h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Whether `now_ms` falls inside quiet hours (`start..end`, supporting overnight wrap like `22:00..08:00`).
pub fn in_quiet_hours(now_ms: i64, start: &str, end: &str) -> bool {
    let (Some(s), Some(e)) = (parse_hm_minutes(start), parse_hm_minutes(end)) else { return false };
    if s == e { return false; }
    let (_, _, _, h, mi) = crate::time::civil(now_ms.max(0) as u64 / 1000);
    let cur = h * 60 + mi;
    if s < e { cur >= s && cur < e } else { cur >= s || cur < e }
}

/// Cross-platform OS passive notification (macOS osascript, Windows tray balloon, Linux notify-send).
pub fn notify_system(title: &str, body: &str) {
    if crate::devtools::scripted() || cfg!(target_family = "wasm") {
        return eprintln!("notification: {title} / {body}");
    }
    #[cfg(target_os = "windows")]
    {
        crate::tray::show_balloon(title, body);
    }
    #[cfg(target_os = "macos")]
    {
        let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"{}\"", q(body), q(title));
        std::thread::spawn(move || std::process::Command::new("osascript").arg("-e").arg(script).status());
    }
    #[cfg(target_os = "linux")]
    {
        let (title, body) = (title.to_string(), body.to_string());
        std::thread::spawn(move || { let _ = std::process::Command::new("notify-send").arg(&title).arg(&body).status(); });
    }
}

/// Play a gentle system alert sound without blocking the UI thread.
pub fn play_alert_sound() {
    if crate::devtools::scripted() || !crate::settings::prefs().reminder_sound { return; }
    #[cfg(target_os = "windows")]
    {
        std::thread::spawn(|| unsafe {
            use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC};
            use windows::core::PCWSTR;
            let alias: Vec<u16> = "SystemNotification".encode_utf16().chain([0]).collect();
            if !PlaySoundW(PCWSTR(alias.as_ptr()), None, SND_ALIAS | SND_ASYNC).as_bool() {
                let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(
                    windows::Win32::UI::WindowsAndMessaging::MB_ICONEXCLAMATION,
                );
            }
        });
    }
    #[cfg(target_os = "macos")]
    {
        std::thread::spawn(|| { let _ = std::process::Command::new("afplay").arg("/System/Library/Sounds/Glass.aiff").status(); });
    }
}

/// Flash a window in the Windows taskbar to catch the user's eye.
pub fn flash_window(window: &Window) {
    let handle = crate::printing::parent_of(window);
    if handle == 0 { return; }
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{FLASHW_ALL, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx};
        let info = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd: HWND(handle as *mut std::ffi::c_void),
            dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
            uCount: 3,
            dwTimeout: 0,
        };
        let _ = FlashWindowEx(&info);
    }
}

/// Collect all cross-document tasks & reminders from the cached store rows,
/// optionally overlaying unsaved edits for a single currently open document.
/// Safe to call during any GPUI `render` (never reads windows on the stack).
pub fn all_items_with_live(
    extra: Option<(&str, String, Vec<fdl_core::model::DocTask>)>,
    cx: &App,
) -> Vec<TodoReminderItem> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>() else { return vec![] };
    store.listed(|groups| {
        let mut out = Vec::new();
        let mut seen_ids: HashSet<&str> = HashSet::new();
        for (_, entries) in groups {
            for e in entries {
                if e.meta.folder.is_some() || !seen_ids.insert(e.id.as_str()) { continue; }
                if let Some((id, ref title, ref tasks)) = extra && e.id == id {
                    for t in tasks {
                        out.push(t.to_item(e.top.clone(), e.id.clone(), title.clone()));
                    }
                } else {
                    out.extend(e.todo_items());
                }
            }
        }
        out
    })
}

/// Collect all cross-document tasks & reminders from the store cache.
/// Safe to call from any `render` method (never touches `cx.windows()`).
pub fn all_items(cx: &App) -> Vec<TodoReminderItem> {
    all_items_with_live(None, cx)
}

/// Collect all tasks & reminders for the background scheduler, safely overlaying
/// any open `Workspace` windows via `update` (which skips windows on the stack).
fn all_items_live(cx: &mut App) -> Vec<TodoReminderItem> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else { return vec![] };
    let mut live: HashMap<String, (String, Vec<fdl_core::model::DocTask>)> = HashMap::new();
    for handle in cx.windows() {
        if let Some(ws) = handle.downcast::<crate::app::Workspace>()
            && let Ok(Some((id, title, tasks))) = ws.update(cx, |w, _, cx| {
                let (Some(id), Some(ed)) = (&w.current, &w.editor) else { return None };
                let doc = &ed.read(cx).core.doc;
                Some((id.clone(), fdl_core::model::display_title(&doc.title.text), doc.tasks_and_reminders()))
            })
        {
            live.insert(id, (title, tasks));
        }
    }
    store.listed(|groups| {
        let mut out = Vec::new();
        let mut seen_ids: HashSet<&str> = HashSet::new();
        for (_, entries) in groups {
            for e in entries {
                if e.meta.folder.is_some() || !seen_ids.insert(e.id.as_str()) { continue; }
                if let Some((title, tasks)) = live.get(&e.id) {
                    for t in tasks {
                        out.push(t.to_item(e.top.clone(), e.id.clone(), title.clone()));
                    }
                } else {
                    out.extend(e.todo_items());
                }
            }
        }
        out
    })
}

/// Current pending alerts for the strong reminder window.
pub fn pending_alerts(cx: &App) -> Vec<DueAlert> {
    cx.try_global::<ReminderService>().map(|s| s.pending.clone()).unwrap_or_default()
}

/// Wake the scheduler immediately (after save, external change, settings change, or action).
pub fn poke(cx: &mut App) {
    if cx.has_global::<ReminderService>() {
        let svc = cx.global_mut::<ReminderService>();
        svc.generation = svc.generation.wrapping_add(1);
        svc.signal.fire();
    }
}

/// Pure evaluation helper for testing and scheduling:
/// Returns `(newly_triggered_or_nagged, all_currently_due, next_wakeup_ms)`.
fn evaluate_due(
    items: &[TodoReminderItem],
    state: &mut ReminderState,
    now_ms: i64,
    nag_minutes: u32,
    nag_max: u32,
    dnd: bool,
) -> (Vec<DueAlert>, Vec<DueAlert>, Option<i64>) {
    let nag_interval_ms = i64::from(nag_minutes) * MINUTE_MS;
    let floor_ms = if state.last_checked_ms > 0 {
        state.last_checked_ms.min(now_ms - CATCHUP_WINDOW_MS)
    } else {
        now_ms - CATCHUP_WINDOW_MS
    };
    let mut fired = Vec::new();
    let mut active = Vec::new();
    let mut next_wake: Option<i64> = None;

    for it in items {
        let Some(rem) = it.reminder else { continue };
        if !rem.should_notify || (it.is_todo && it.done) { continue; }
        let ikey = item_key(&it.doc_id, &it.block_ref);
        let snooze = state.snoozed_until.get(&ikey).copied().unwrap_or(0);
        let eff = rem.notify.max(snooze);
        if eff > now_ms {
            next_wake = Some(next_wake.map_or(eff, |n| n.min(eff)));
            continue;
        }
        if eff < floor_ms { continue; }
        let akey = alert_key(&it.doc_id, &it.block_ref, eff);
        if state.acknowledged.contains_key(&akey) { continue; }

        let (count, last_nag) = state.nags.get(&akey).copied().unwrap_or((0, 0));
        let due_initial = count == 0;
        let due_nag = count > 0
            && nag_interval_ms > 0
            && (nag_max == 0 || count < nag_max)
            && now_ms.saturating_sub(last_nag) >= nag_interval_ms;

        if !dnd && (due_initial || due_nag) {
            let new_count = count + 1;
            state.nags.insert(akey.clone(), (new_count, now_ms));
            let alert = DueAlert { key: akey.clone(), item: it.clone(), effective_notify_ms: eff, nag_count: new_count };
            fired.push(alert.clone());
            active.push(alert);
            if nag_interval_ms > 0 && (nag_max == 0 || new_count < nag_max) {
                let next_nag = now_ms + nag_interval_ms;
                next_wake = Some(next_wake.map_or(next_nag, |n| n.min(next_nag)));
            }
        } else {
            active.push(DueAlert { key: akey.clone(), item: it.clone(), effective_notify_ms: eff, nag_count: count });
            if !dnd && count > 0 && nag_interval_ms > 0 && (nag_max == 0 || count < nag_max) {
                let next_nag = last_nag + nag_interval_ms;
                if next_nag > now_ms {
                    next_wake = Some(next_wake.map_or(next_nag, |n| n.min(next_nag)));
                }
            }
        }
    }

    // Prune stale acknowledged entries older than 30 days to keep state file small.
    let keep_after = now_ms - 30 * DAY_MS;
    state.acknowledged.retain(|_, ts| *ts >= keep_after);
    state.snoozed_until.retain(|_, ts| *ts >= keep_after);
    let active_keys: HashSet<&str> = active.iter().map(|a| a.key.as_str()).collect();
    state.nags.retain(|k, _| active_keys.contains(k.as_str()));
    state.last_checked_ms = now_ms;

    active.sort_by_key(|a| a.effective_notify_ms);
    fired.sort_by_key(|a| a.effective_notify_ms);
    (fired, active, next_wake)
}

/// Start the global `ReminderService` (called once from `main::start`).
pub fn init(cx: &mut App) {
    if cx.has_global::<ReminderService>() { return; }
    let signal = Arc::new(WakeSignal::default());
    let state = load_state();
    cx.set_global(ReminderService { state, pending: vec![], signal: signal.clone(), generation: 1 });
    if cfg!(target_family = "wasm") { return; }

    // Background disk watcher for headless/tray residency so CLI/MCP writes trigger recalculation
    // without hammering the UI thread while a Workspace window is already watching the library.
    let disk_sig = signal.clone();
    cx.spawn(async move |cx| {
        let mut watch = crate::disk_watch::Watch::default();
        loop {
            let targets: Vec<crate::disk_watch::Target> = cx.update(|cx| {
                cx.try_global::<crate::shared_store::SharedStore>()
                    .map(|s| s.top_dirs().into_iter().map(|path| crate::disk_watch::Target { path, deep: true }).collect())
                    .unwrap_or_default()
            });
            watch.follow(targets);
            watch.wait((!watch.covers()).then_some(Duration::from_secs(10)), cx.background_executor()).await;
            cx.background_executor().timer(Duration::from_millis(450)).await;
            let headless = cx.update(|cx| {
                let has_ws = cx.windows().iter().any(|w| w.downcast::<crate::app::Workspace>().is_some());
                if !has_ws && let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() {
                    let _ = store.list();
                    crate::sticky_note::on_library_listed(cx);
                }
                !has_ws
            });
            if headless {
                disk_sig.fire();
            }
        }
    }).detach();

    // Main reminder scheduler loop.
    cx.spawn(async move |cx| {
        // Brief initial grace period so first-launch library listing finishes before catch-up fires.
        cx.background_executor().timer(Duration::from_millis(1200)).await;
        loop {
            let next_wait_ms: u64 = cx.update(tick);
            let wait = Duration::from_millis(next_wait_ms.clamp(250, 60_000));
            signal.wait(wait, cx.background_executor()).await;
        }
    }).detach();
}

/// Run one scheduler pass; returns milliseconds until next desired wake.
fn tick(cx: &mut App) -> u64 {
    let now_ms = crate::time::now_ms() as i64;
    let prefs = crate::settings::prefs();
    let dnd = prefs.reminder_dnd || in_quiet_hours(now_ms, &prefs.reminder_dnd_start, &prefs.reminder_dnd_end);
    let items = all_items_live(cx);

    let (fired, active, next_wake) = {
        if !cx.has_global::<ReminderService>() { return 60_000; }
        let svc = cx.global_mut::<ReminderService>();
        let prev_checked = svc.state.last_checked_ms;
        let prev_ack = svc.state.acknowledged.clone();
        let prev_snooze = svc.state.snoozed_until.clone();
        let prev_nags = svc.state.nags.clone();
        let res = evaluate_due(&items, &mut svc.state, now_ms, prefs.reminder_nag_minutes, prefs.reminder_nag_max, dnd);
        svc.pending = res.1.clone();
        let state_changed = svc.state.acknowledged != prev_ack
            || svc.state.snoozed_until != prev_snooze
            || svc.state.nags != prev_nags
            || now_ms.saturating_sub(prev_checked) >= 5 * MINUTE_MS;
        if state_changed {
            save_state(&svc.state);
        }
        res
    };

    if !fired.is_empty() {
        if prefs.reminder_strong && !crate::devtools::scripted() {
            play_alert_sound();
            crate::reminder_alert::show(cx);
        } else {
            play_alert_sound();
            for a in &fired {
                let body = if a.item.text.is_empty() {
                    a.item.reminder.as_ref().map(crate::editor::reminder::notification).unwrap_or_default()
                } else {
                    a.item.text.clone()
                };
                notify_system(&a.item.doc_title, &body);
            }
        }
    } else if active.is_empty() {
        crate::reminder_alert::close_if_empty(cx);
    } else {
        crate::reminder_alert::refresh(cx);
    }

    crate::sticky_note::refresh_labels(cx);
    next_wake.map_or(60_000, |t| (t - now_ms).clamp(250, 60_000) as u64)
}

/// Mutate `doc_id` directly inside an open non-preview `Workspace`'s live `Editor` when
/// available (preserving its `Ctrl+Z` undo stack and `BlockId`s, and flushing atomically),
/// falling back to `Store` when no editable `Workspace` currently has `doc_id` open.
fn mutate_doc<T>(
    doc_id: &str,
    cx: &mut App,
    in_core: impl FnOnce(&mut crate::editor::core::Core) -> anyhow::Result<T>,
    in_store: impl FnOnce(&mut crate::store::Store) -> anyhow::Result<T>,
) -> anyhow::Result<(T, Option<(WindowId, String)>)> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let live_ws = cx.windows().into_iter().filter_map(|h| h.downcast::<crate::app::Workspace>()).find(|ws| {
        ws.update(cx, |w, _, cx| w.can_mutate_live_editor(doc_id, cx)).unwrap_or(false)
    });
    if let Some(ws) = live_ws {
        let mut in_core = Some(in_core);
        let outcome = ws.update(cx, |w, _, cx| {
            let f = in_core.take().expect("called once");
            w.mutate_live_editor(doc_id, f, cx)
        })?;
        let (res, cur_id) = outcome?;
        return Ok((res, Some((ws.window_id(), cur_id))));
    }
    crate::sticky_store::flush_open_workspace(doc_id, cx)?;
    let res = store.with(Some(doc_id), in_store)?;
    Ok((res, None))
}

/// Sync a `Workspace`'s open editor (or version-preview backing core) when another surface
/// wrote `doc_id` to disk.
fn reload_workspace_doc(w: &mut crate::app::Workspace, doc_id: &str, cx: &mut Context<crate::app::Workspace>) {
    if w.current.as_deref().is_some_and(|c| w.store.same_file(c, doc_id))
        && let Ok(doc) = w.store.load(doc_id)
    {
        let core = crate::editor::core::Core::new(doc);
        if let Some(p) = &mut w.preview {
            p.core = core;
        } else {
            if let Some(ed) = &w.editor {
                ed.update(cx, |e, cx| e.receive_document(&core, cx));
            }
            w.unsaved = false;
            w.status = crate::app::SaveStatus::Saved;
        }
    }
}

/// Refresh open `Workspace` entries/editors, sticky notes, and alert windows after a single-doc mutation.
/// Uses an incremental single-document entry update whenever `doc_id` is already listed,
/// falling back to `store.list()` only for newly created documents (e.g. a brand-new inbox).
fn sync_after_mutation(doc_id: &str, live: Option<(WindowId, String)>, cx: &mut App) {
    sync_after_batch_mutations(&[(doc_id.to_string(), live)], cx);
}

/// Refresh open `Workspace` entries/editors, sticky notes, and alert windows after mutating
/// one or more documents, updating each already-listed document incrementally and waking
/// the scheduler once at the end.
fn sync_after_batch_mutations(docs: &[(String, Option<(WindowId, String)>)], cx: &mut App) {
    if docs.is_empty() { return; }
    if let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() {
        let mut need_full_list = false;
        let mut refreshed: Vec<(String, Option<WindowId>, String, Vec<String>, crate::store::Entry)> = Vec::new();
        for (doc_id, live) in docs {
            let (skip_ws, target_id, fresh) = match live {
                Some((wid, cur_id)) => {
                    let fresh = store.listed_entry(cur_id);
                    if let Some(ref f) = fresh {
                        store.sync_listed_twins(cur_id, f);
                    }
                    (Some(*wid), cur_id.clone(), fresh)
                }
                None => {
                    let fresh = store.refresh_listed_entry(doc_id);
                    (None, doc_id.clone(), fresh)
                }
            };
            if let Some(fresh) = fresh {
                let twins = store.twin_ids(&target_id);
                refreshed.push((doc_id.clone(), skip_ws, target_id, twins, fresh));
            } else {
                need_full_list = true;
            }
        }
        if !need_full_list {
            for handle in cx.windows() {
                if let Some(ws) = handle.downcast::<crate::app::Workspace>() {
                    let wid = handle.window_id();
                    let items: Vec<_> = refreshed.iter().filter_map(|(doc_id, skip_ws, target_id, twins, fresh)| {
                        let is_live = *skip_ws == Some(wid);
                        if is_live && twins.is_empty() { return None; }
                        Some((doc_id.clone(), is_live, target_id.clone(), twins.clone(), fresh.clone()))
                    }).collect();
                    if items.is_empty() { continue; }
                    let _ = ws.update(cx, |w, _, cx| {
                        for (doc_id, is_live, target_id, twins, fresh) in &items {
                            w.apply_refreshed_entry(target_id, twins, fresh);
                            if !is_live {
                                reload_workspace_doc(w, doc_id, cx);
                            }
                        }
                        cx.notify();
                    });
                }
            }
        } else {
            let entries = store.list();
            for handle in cx.windows() {
                if let Some(ws) = handle.downcast::<crate::app::Workspace>() {
                    let wid = handle.window_id();
                    let entries = entries.clone();
                    let reload_ids: Vec<String> = docs.iter()
                        .filter(|(_, live)| live.as_ref().map(|(w, _)| *w) != Some(wid))
                        .map(|(doc_id, _)| doc_id.clone())
                        .collect();
                    let _ = ws.update(cx, |w, _, cx| {
                        w.entries.set(entries);
                        w.sort();
                        for doc_id in &reload_ids {
                            reload_workspace_doc(w, doc_id, cx);
                        }
                        cx.notify();
                    });
                }
            }
        }
    }
    poke(cx);
    crate::reminder_alert::refresh(cx);
    for (doc_id, _) in docs {
        crate::sticky_note::refresh_doc(doc_id, cx);
    }
}

/// Group `(doc_id, block_ref)` pairs by canonical physical document, preserving first-seen order
/// and deduplicating identical `block_ref`s per document.
#[allow(dead_code)]
fn group_batch_items(items: &[(String, String)], store: &crate::shared_store::SharedStore) -> Vec<(String, Vec<String>)> {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for (doc_id, block_ref) in items {
        if doc_id.is_empty() || block_ref.is_empty() { continue; }
        if let Some((_, refs)) = groups.iter_mut().find(|(existing, _)| existing == doc_id || store.same_file(existing, doc_id)) {
            if !refs.iter().any(|r| r == block_ref) {
                refs.push(block_ref.clone());
            }
        } else {
            groups.push((doc_id.clone(), vec![block_ref.clone()]));
        }
    }
    groups
}

/// Inspect `doc_id` read-only (preferring a live editable `Workspace` buffer over disk) for batch preflight.
#[allow(dead_code)]
fn inspect_doc_for_batch<T>(
    doc_id: &str,
    store: &crate::shared_store::SharedStore,
    cx: &mut App,
    f: impl FnOnce(&fdl_core::model::Document) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let live_ws = cx.windows().into_iter().filter_map(|h| h.downcast::<crate::app::Workspace>()).find(|ws| {
        ws.update(cx, |w, _, cx| w.can_mutate_live_editor(doc_id, cx)).unwrap_or(false)
    });
    if let Some(ws) = live_ws {
        let mut f = Some(f);
        return ws.update(cx, |w, _, cx| {
            let ed = w.editor.as_ref().ok_or_else(|| anyhow::anyhow!("编辑器未就绪"))?;
            let doc = &ed.read(cx).core.doc;
            f.take().expect("called once")(doc)
        })?;
    }
    let doc = store.with(Some(doc_id), |s| s.load(doc_id))?;
    f(&doc)
}

#[allow(dead_code)]
fn clear_reminder_state_for_refs(doc_id: &str, refs: &[String], snoozed_until: Option<i64>, acknowledge: bool, cx: &mut App) {
    if !cx.has_global::<ReminderService>() || refs.is_empty() { return; }
    let now_ms = crate::time::now_ms() as i64;
    let svc = cx.global_mut::<ReminderService>();
    for block_ref in refs {
        let ikey = item_key(doc_id, block_ref);
        match snoozed_until {
            Some(ts) => { svc.state.snoozed_until.insert(ikey, ts); }
            None => { svc.state.snoozed_until.remove(&ikey); }
        }
        if acknowledge {
            let prefix = format!("{doc_id}|{block_ref}|");
            let matching: Vec<String> = svc.pending.iter().filter(|a| a.key.starts_with(&prefix)).map(|a| a.key.clone()).collect();
            for k in matching {
                svc.state.acknowledged.insert(k.clone(), now_ms);
                svc.state.nags.remove(&k);
            }
            svc.pending.retain(|a| !a.key.starts_with(&prefix));
        }
    }
    save_state(&svc.state);
}

/// Complete (or toggle) a to-do item and write back to its `.md`/`.xml` file.
pub fn toggle_todo(doc_id: &str, block_ref: &str, done: bool, cx: &mut App) -> anyhow::Result<tasks::TodoMutateResult> {
    let (res, live) = mutate_doc(
        doc_id,
        cx,
        |core| tasks::set_todo_done_in_core(core, block_ref, done),
        |s| tasks::store_set_todo_done(s, doc_id, block_ref, done),
    )?;
    if done {
        let now_ms = crate::time::now_ms() as i64;
        if cx.has_global::<ReminderService>() {
            let svc = cx.global_mut::<ReminderService>();
            let ikey = item_key(doc_id, block_ref);
            svc.state.snoozed_until.remove(&ikey);
            let prefix = format!("{doc_id}|{block_ref}|");
            let matching: Vec<String> = svc.pending.iter().filter(|a| a.key.starts_with(&prefix)).map(|a| a.key.clone()).collect();
            for k in matching {
                svc.state.acknowledged.insert(k.clone(), now_ms);
                svc.state.nags.remove(&k);
            }
            svc.pending.retain(|a| !a.key.starts_with(&prefix));
            save_state(&svc.state);
        }
    }
    sync_after_mutation(doc_id, live, cx);
    Ok(res)
}

/// Deliver an action receipt or error to the surface the user can actually see:
/// an open main window's toast stack (supporting Undo), the edge capsule,
/// or a passive system notification fallback when neither surface is visible.
pub fn report_feedback(toast: crate::design::Toast, receipt: String, prefer_capsule: bool, cx: &mut App) {
    let ws = cx.windows().into_iter().find_map(|w| w.downcast::<crate::app::Workspace>());
    if prefer_capsule {
        if crate::sticky_note::show_receipt(receipt.clone(), cx) {
            return;
        }
        if let Some(ws) = ws {
            let active = ws.update(cx, |_, w, _| w.is_window_active()).unwrap_or(false);
            crate::design::toast::show(ws.into(), toast, cx);
            if !active {
                notify_system("PawMD", &receipt);
            }
        } else {
            notify_system("PawMD", &receipt);
        }
        return;
    }
    if let Some(ws) = ws {
        crate::design::toast::show(ws.into(), toast, cx);
    } else if !crate::sticky_note::show_receipt(receipt.clone(), cx) {
        notify_system("PawMD", &receipt);
    }
}

/// Complete (or toggle) a to-do item and show a feedback toast (with Undo) or error.
pub fn toggle_todo_with_feedback(
    doc_id: String,
    block_ref: String,
    done: bool,
    prev_rem: Option<InlineReminder>,
    prefer_capsule: bool,
    cx: &mut App,
) {
    use crate::design::{Toast, ToastTone};
    use crate::settings::tr;
    match toggle_todo(&doc_id, &block_ref, done, cx) {
        Ok(res) => {
            let msg: String = if done {
                if res.advanced_reminder.is_some() {
                    tr("已完成本期，已推进到下一次提醒", "Completed; advanced to next repeat").into()
                } else {
                    tr("已完成待办", "To-do completed").into()
                }
            } else {
                tr("已恢复为未完成", "Marked incomplete").into()
            };
            let undo_doc = doc_id;
            let undo_ref = res.new_ref;
            let advanced = res.advanced_reminder.is_some();
            let toast = Toast::new(ToastTone::Success, msg.clone()).action(tr("撤销", "Undo"), move |_, cx| {
                let d = undo_doc.clone();
                let r = undo_ref.clone();
                cx.defer(move |cx| {
                    let cur = if advanced {
                        set_item_reminder(&d, &r, prev_rem, cx).unwrap_or(r)
                    } else {
                        toggle_todo(&d, &r, !done, cx).map(|res| res.new_ref).unwrap_or(r)
                    };
                    let _ = cur;
                });
            });
            report_feedback(toast, msg, prefer_capsule, cx);
        }
        Err(e) => {
            let desc = crate::settings::diagnostic(&e.to_string());
            report_feedback(
                Toast::new(ToastTone::Error, tr("更新待办失败", "Couldn't update to-do")).description(desc.clone()),
                desc,
                prefer_capsule,
                cx,
            );
        }
    }
}

/// Snooze a reminder (or set its time from the to-do view) with Undo feedback or error.
pub fn snooze_with_feedback(
    doc_id: String,
    block_ref: String,
    target_ms: i64,
    prev_rem: Option<InlineReminder>,
    label: String,
    use_set_reminder: bool,
    prefer_capsule: bool,
    cx: &mut App,
) {
    use crate::design::{Toast, ToastTone};
    use crate::settings::tr;
    let result = if use_set_reminder {
        let rem = tasks::make_reminder(
            target_ms,
            false,
            prev_rem.map(|r| (r.expire - r.notify).max(0)),
            prev_rem.and_then(|r| r.repeat),
        );
        set_item_reminder(&doc_id, &block_ref, Some(rem), cx)
    } else {
        snooze_item(&doc_id, &block_ref, target_ms, cx)
    };
    match result {
        Ok(new_ref) => {
            let undo_doc = doc_id;
            let toast = Toast::new(ToastTone::Success, label.clone()).action(tr("撤销", "Undo"), move |_, cx| {
                let d = undo_doc.clone();
                let r = new_ref.clone();
                cx.defer(move |cx| {
                    let _ = set_item_reminder(&d, &r, prev_rem, cx);
                });
            });
            report_feedback(toast, label, prefer_capsule, cx);
        }
        Err(e) => {
            let desc = crate::settings::diagnostic(&e.to_string());
            report_feedback(
                Toast::new(ToastTone::Error, tr("推迟提醒失败", "Couldn't snooze reminder")).description(desc.clone()),
                desc,
                prefer_capsule,
                cx,
            );
        }
    }
}

/// Clear a reminder on `(doc_id, block_ref)` with Undo feedback or error.
pub fn clear_reminder_with_feedback(
    doc_id: String,
    block_ref: String,
    prev_rem: Option<InlineReminder>,
    cx: &mut App,
) {
    use crate::design::{Toast, ToastTone};
    use crate::settings::tr;
    match clear_item_reminder(&doc_id, &block_ref, prev_rem.map(|r| r.expire), cx) {
        Ok(new_ref) => {
            let msg: String = tr("已清除日期提醒", "Reminder cleared").into();
            let undo_doc = doc_id;
            let toast = Toast::new(ToastTone::Success, msg.clone()).action(tr("撤销", "Undo"), move |_, cx| {
                let d = undo_doc.clone();
                let r = new_ref.clone();
                cx.defer(move |cx| {
                    let _ = set_item_reminder(&d, &r, prev_rem, cx);
                });
            });
            report_feedback(toast, msg, false, cx);
        }
        Err(e) => {
            let desc = crate::settings::diagnostic(&e.to_string());
            report_feedback(
                Toast::new(ToastTone::Error, tr("清除提醒失败", "Couldn't clear reminder")).description(desc.clone()),
                desc,
                false,
                cx,
            );
        }
    }
}

/// Snooze a reminder to `target_ms` (unix ms), writing back to both state and document.
pub fn snooze_item(doc_id: &str, block_ref: &str, target_ms: i64, cx: &mut App) -> anyhow::Result<String> {
    if !cx.has_global::<crate::shared_store::SharedStore>() {
        anyhow::bail!("文档库尚未打开");
    }
    let (new_ref, live) = match mutate_doc(
        doc_id,
        cx,
        |core| tasks::snooze_block_reminder_in_core(core, block_ref, target_ms).map(|(r, _)| r),
        |s| tasks::store_snooze_reminder(s, doc_id, block_ref, target_ms).map(|(r, _)| r),
    ) {
        Ok((r, live)) => (r, live),
        Err(_) => (block_ref.to_string(), None),
    };
    let now_ms = crate::time::now_ms() as i64;
    if cx.has_global::<ReminderService>() {
        let svc = cx.global_mut::<ReminderService>();
        let ikey = item_key(doc_id, block_ref);
        svc.state.snoozed_until.insert(ikey, target_ms);
        let prefix = format!("{doc_id}|{block_ref}|");
        let matching: Vec<String> = svc.pending.iter().filter(|a| a.key.starts_with(&prefix)).map(|a| a.key.clone()).collect();
        for k in matching {
            svc.state.acknowledged.insert(k.clone(), now_ms);
            svc.state.nags.remove(&k);
        }
        svc.pending.retain(|a| !a.key.starts_with(&prefix));
        save_state(&svc.state);
    }
    sync_after_mutation(doc_id, live, cx);
    Ok(new_ref)
}

/// Set or replace a reminder on `(doc_id, block_ref)`.
pub fn set_item_reminder(doc_id: &str, block_ref: &str, reminder: Option<InlineReminder>, cx: &mut App) -> anyhow::Result<String> {
    let (new_ref, live) = mutate_doc(
        doc_id,
        cx,
        |core| tasks::set_block_reminder_in_core(core, block_ref, reminder),
        |s| tasks::store_set_reminder(s, doc_id, block_ref, reminder),
    )?;
    if cx.has_global::<ReminderService>() {
        let svc = cx.global_mut::<ReminderService>();
        svc.state.snoozed_until.remove(&item_key(doc_id, block_ref));
        save_state(&svc.state);
    }
    sync_after_mutation(doc_id, live, cx);
    Ok(new_ref)
}

/// Remove a specific reminder (matched by `target_expire`, or the first one) on `(doc_id, block_ref)`.
pub fn clear_item_reminder(doc_id: &str, block_ref: &str, target_expire: Option<i64>, cx: &mut App) -> anyhow::Result<String> {
    let (new_ref, live) = mutate_doc(
        doc_id,
        cx,
        |core| tasks::clear_block_reminder_in_core(core, block_ref, target_expire),
        |s| tasks::store_clear_reminder(s, doc_id, block_ref, target_expire),
    )?;
    if cx.has_global::<ReminderService>() {
        let svc = cx.global_mut::<ReminderService>();
        let ikey = item_key(doc_id, block_ref);
        svc.state.snoozed_until.remove(&ikey);
        let prefix = format!("{doc_id}|{block_ref}|");
        let matching: Vec<String> = svc.pending.iter().filter(|a| a.key.starts_with(&prefix)).map(|a| a.key.clone()).collect();
        for k in matching { svc.state.nags.remove(&k); }
        svc.pending.retain(|a| !a.key.starts_with(&prefix));
        save_state(&svc.state);
    }
    sync_after_mutation(doc_id, live, cx);
    Ok(new_ref)
}

/// Acknowledge / dismiss one alert occurrence without modifying the document.
pub fn dismiss_alert(key: &str, cx: &mut App) {
    let now_ms = crate::time::now_ms() as i64;
    if cx.has_global::<ReminderService>() {
        let svc = cx.global_mut::<ReminderService>();
        svc.state.acknowledged.insert(key.to_string(), now_ms);
        svc.state.nags.remove(key);
        svc.pending.retain(|a| a.key != key);
        save_state(&svc.state);
        svc.generation = svc.generation.wrapping_add(1);
    }
    crate::reminder_alert::close_if_empty(cx);
    crate::reminder_alert::refresh(cx);
}

/// Dismiss all currently pending alerts.
pub fn dismiss_all_alerts(cx: &mut App) {
    let now_ms = crate::time::now_ms() as i64;
    if cx.has_global::<ReminderService>() {
        let svc = cx.global_mut::<ReminderService>();
        for a in svc.pending.drain(..) {
            svc.state.acknowledged.insert(a.key.clone(), now_ms);
            svc.state.nags.remove(&a.key);
        }
        save_state(&svc.state);
        svc.generation = svc.generation.wrapping_add(1);
    }
    crate::reminder_alert::close_if_empty(cx);
}

/// Snooze all currently pending alerts to `target_ms`.
pub fn snooze_all_alerts(target_ms: i64, cx: &mut App) {
    let list = pending_alerts(cx);
    if list.is_empty() {
        crate::reminder_alert::close_if_empty(cx);
        return;
    }
    let now_ms = crate::time::now_ms() as i64;
    let mins = ((target_ms - now_ms + 30_000) / MINUTE_MS).max(1);
    let count = list.len();
    for a in list {
        let _ = snooze_item(&a.item.doc_id, &a.item.block_ref, target_ms, cx);
    }
    crate::reminder_alert::close_if_empty(cx);
    let msg = if count == 1 {
        crate::localized_format!("提醒已推迟 {mins} 分钟", "Reminder snoozed for {mins}m")
    } else {
        crate::localized_format!("已推迟 {count} 条提醒 {mins} 分钟", "Snoozed {count} reminders for {mins}m")
    };
    report_feedback(crate::design::Toast::new(crate::design::ToastTone::Info, msg.clone()), msg, false, cx);
}

/// Resolve or create the inbox Markdown document used for quick-adding to-dos,
/// optionally scoped to an explicit `target_doc` or top-level library `target_top`.
pub fn ensure_inbox_doc_for(target_top: Option<&str>, target_doc: Option<&str>, cx: &mut App) -> anyhow::Result<String> {
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let entries = store.listed_rows();
    if let Some(doc_id) = target_doc.filter(|s| !s.is_empty()) {
        if entries.iter().any(|e| e.id == doc_id && e.meta.folder.is_none() && e.meta.kind.is_doc()
            && target_top.is_none_or(|t| e.top == t))
        {
            return Ok(doc_id.to_string());
        }
        anyhow::bail!("指定的写入文档已不存在，请重新选择写入目标");
    }
    if let Some(top) = target_top.filter(|s| !s.is_empty()) {
        let inbox_title = crate::settings::tr("待办收件箱", "Inbox");
        if let Some(found) = entries.iter().find(|e| e.top == top && e.meta.folder.is_none()
            && (e.title == "待办收件箱" || e.title.eq_ignore_ascii_case("inbox")))
        {
            return Ok(found.id.clone());
        }
        let doc = fdl_core::model::Document { title: fdl_core::model::RichText::plain(inbox_title), ..Default::default() };
        let parent = crate::shared_store::top_row(top);
        let id = store.create_markdown_in(&doc, "", Some(&parent))?;
        return Ok(id);
    }
    ensure_inbox_doc(cx)
}

/// Quick-add a to-do for an optional category and target document/library.
/// Extracts natural time BEFORE ensuring `#category` so trailing time expressions keep working.
pub fn quick_add_category_todo(
    category: Option<&tasks::TaskCategory>,
    target_doc: Option<&str>,
    target_top: Option<&str>,
    raw_text: &str,
    parse_time: bool,
    cx: &mut App,
) -> anyhow::Result<(String, String)> {
    let raw_text = raw_text.trim();
    if raw_text.is_empty() { anyhow::bail!("请输入待办内容"); }
    let now_ms = crate::time::now_ms() as i64;
    let (clean, rem) = if parse_time {
        tasks::extract_natural_reminder(raw_text, now_ms)
    } else {
        (raw_text.to_string(), None)
    };
    let final_text = match category {
        Some(cat) => tasks::ensure_category_tag(&clean, cat),
        None => clean,
    };
    let doc_id = ensure_inbox_doc_for(target_top, target_doc, cx)?;
    let new_ref = append_todo(&doc_id, &final_text, rem, cx)?;
    Ok((doc_id, new_ref))
}

/// Append a child subtask under `(doc_id, parent_ref)`, parsing natural time tokens.
pub fn append_subtask(doc_id: &str, parent_ref: &str, raw_text: &str, cx: &mut App) -> anyhow::Result<String> {
    let raw_text = raw_text.trim();
    if raw_text.is_empty() { anyhow::bail!("请输入子任务内容"); }
    let now_ms = crate::time::now_ms() as i64;
    let (clean, rem) = tasks::extract_natural_reminder(raw_text, now_ms);
    let (new_ref, live) = mutate_doc(
        doc_id,
        cx,
        |core| tasks::append_subtask_in_core(core, parent_ref, &clean, rem),
        |s| tasks::store_append_subtask(s, doc_id, parent_ref, &clean, rem),
    )?;
    sync_after_mutation(doc_id, live, cx);
    Ok(new_ref)
}

/// Update inline `#tag`s on `(doc_id, block_ref)` and migrate reminder state keys to the new fingerprint.
pub fn set_todo_tags(doc_id: &str, block_ref: &str, add: &[String], remove: &[String], cx: &mut App) -> anyhow::Result<String> {
    let (new_ref, live) = mutate_doc(
        doc_id,
        cx,
        |core| tasks::set_todo_tags_in_core(core, block_ref, add, remove),
        |s| tasks::store_set_todo_tags(s, doc_id, block_ref, add, remove),
    )?;
    if new_ref != block_ref && cx.has_global::<ReminderService>() {
        let svc = cx.global_mut::<ReminderService>();
        let old_item = item_key(doc_id, block_ref);
        let new_item = item_key(doc_id, &new_ref);
        if let Some(v) = svc.state.snoozed_until.remove(&old_item) {
            svc.state.snoozed_until.insert(new_item, v);
        }
        let old_prefix = format!("{doc_id}|{block_ref}|");
        let new_prefix = format!("{doc_id}|{new_ref}|");
        let ack_move: Vec<(String, i64)> = svc.state.acknowledged.iter()
            .filter(|(k, _)| k.starts_with(&old_prefix))
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        for (k, v) in ack_move {
            svc.state.acknowledged.remove(&k);
            svc.state.acknowledged.insert(k.replacen(&old_prefix, &new_prefix, 1), v);
        }
        let nag_move: Vec<(String, (u32, i64))> = svc.state.nags.iter()
            .filter(|(k, _)| k.starts_with(&old_prefix))
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        for (k, v) in nag_move {
            svc.state.nags.remove(&k);
            svc.state.nags.insert(k.replacen(&old_prefix, &new_prefix, 1), v);
        }
        save_state(&svc.state);
    }
    sync_after_mutation(doc_id, live, cx);
    Ok(new_ref)
}

/// Delete a to-do block with its structural origin so Undo restores subtasks to their original parent.
pub fn delete_todo_with_origin(doc_id: &str, block_ref: &str, cx: &mut App) -> anyhow::Result<tasks::DeletedBlock> {
    let (removed, live) = mutate_doc(
        doc_id,
        cx,
        |core| tasks::delete_block_with_origin_in_core(core, block_ref),
        |s| tasks::store_delete_block_with_origin(s, doc_id, block_ref),
    )?;
    let now_ms = crate::time::now_ms() as i64;
    if cx.has_global::<ReminderService>() {
        let svc = cx.global_mut::<ReminderService>();
        let ikey = item_key(doc_id, block_ref);
        svc.state.snoozed_until.remove(&ikey);
        let prefix = format!("{doc_id}|{block_ref}|");
        let matching: Vec<String> = svc.pending.iter().filter(|a| a.key.starts_with(&prefix)).map(|a| a.key.clone()).collect();
        for k in matching {
            svc.state.acknowledged.insert(k.clone(), now_ms);
            svc.state.nags.remove(&k);
        }
        svc.pending.retain(|a| !a.key.starts_with(&prefix));
        save_state(&svc.state);
    }
    sync_after_mutation(doc_id, live, cx);
    Ok(removed)
}

/// Restore a previously deleted `DeletedBlock` back to its original parent and sibling slot.
pub fn restore_deleted_todo(doc_id: &str, deleted: tasks::DeletedBlock, cx: &mut App) -> anyhow::Result<String> {
    let deleted_copy = deleted.clone();
    let (new_ref, live) = mutate_doc(
        doc_id,
        cx,
        move |core| tasks::restore_deleted_block_in_core(core, deleted),
        move |s| tasks::store_restore_deleted_block(s, doc_id, deleted_copy),
    )?;
    sync_after_mutation(doc_id, live, cx);
    Ok(new_ref)
}

/// Atomically toggle multiple to-dos across documents.
/// Pre-validates every `(doc_id, block_ref)` across all target documents before mutating any file.
/// Returns per-document `(doc_id, vec![(new_ref, prev_done, prev_reminder)])` for lossless Undo.
#[allow(dead_code)]
pub fn batch_toggle_todos(
    items: &[(String, String)],
    done: bool,
    cx: &mut App,
) -> anyhow::Result<Vec<(String, Vec<(String, bool, Option<InlineReminder>)>)>> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let groups = group_batch_items(items, &store);
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    let mut preflight: Vec<(String, Vec<String>, Vec<(bool, Option<InlineReminder>)>)> = Vec::with_capacity(groups.len());
    for (doc_id, refs) in groups {
        let prev = inspect_doc_for_batch(&doc_id, &store, cx, |doc| {
            let mut out = Vec::with_capacity(refs.len());
            for r in &refs {
                let info = tasks::inspect_batch_block(doc, r)?;
                anyhow::ensure!(info.is_todo, "块 {r} 不是待办任务");
                out.push((info.done, info.first_reminder));
            }
            Ok(out)
        })?;
        preflight.push((doc_id, refs, prev));
    }

    let mut undo_by_doc = Vec::with_capacity(preflight.len());
    let mut synced = Vec::with_capacity(preflight.len());
    for (doc_id, refs, prev) in preflight {
        let (results, live) = mutate_doc(
            &doc_id,
            cx,
            |core| tasks::set_todos_done_in_core(core, &refs, done),
            |s| tasks::store_set_todos_done(s, &doc_id, &refs, done),
        )?;
        if done {
            clear_reminder_state_for_refs(&doc_id, &refs, None, true, cx);
        }
        let entries: Vec<(String, bool, Option<InlineReminder>)> = results
            .into_iter()
            .zip(prev)
            .map(|(res, (prev_done, prev_rem))| (res.new_ref, prev_done, prev_rem))
            .collect();
        undo_by_doc.push((doc_id.clone(), entries));
        synced.push((doc_id, live));
    }
    sync_after_batch_mutations(&synced, cx);
    Ok(undo_by_doc)
}

/// Restore per-document `(block_ref, prev_done, prev_reminder)` states produced by `batch_toggle_todos`.
#[allow(dead_code)]
pub fn batch_restore_todos_state(
    states_by_doc: Vec<(String, Vec<(String, bool, Option<InlineReminder>)>)>,
    cx: &mut App,
) -> anyhow::Result<()> {
    let mut synced = Vec::with_capacity(states_by_doc.len());
    for (doc_id, states) in states_by_doc {
        if states.is_empty() { continue; }
        let (_, live) = mutate_doc(
            &doc_id,
            cx,
            |core| tasks::restore_todos_state_in_core(core, &states),
            |s| tasks::store_restore_todos_state(s, &doc_id, &states),
        )?;
        synced.push((doc_id, live));
    }
    sync_after_batch_mutations(&synced, cx);
    Ok(())
}

/// Toggle multiple to-dos across documents and present a Toast with one-click Undo.
#[allow(dead_code)]
pub fn batch_toggle_todos_with_feedback(
    items: Vec<(String, String)>,
    done: bool,
    prefer_capsule: bool,
    cx: &mut App,
) {
    use crate::design::{Toast, ToastTone};
    use crate::settings::tr;
    if items.is_empty() { return; }
    match batch_toggle_todos(&items, done, cx) {
        Ok(undo_by_doc) => {
            let count: usize = undo_by_doc.iter().map(|(_, v)| v.len()).sum();
            if count == 0 { return; }
            let msg = if done {
                crate::localized_format!("已完成 {count} 条待办", "Completed {count} to-dos")
            } else {
                crate::localized_format!("已恢复 {count} 条待办为未完成", "Marked {count} to-dos incomplete")
            };
            let toast = Toast::new(ToastTone::Success, msg.clone()).action(tr("撤销", "Undo"), move |_, cx| {
                let payload = undo_by_doc.clone();
                cx.defer(move |cx| {
                    let _ = batch_restore_todos_state(payload, cx);
                });
            });
            report_feedback(toast, msg, prefer_capsule, cx);
        }
        Err(e) => {
            let desc = crate::settings::diagnostic(&e.to_string());
            report_feedback(
                Toast::new(ToastTone::Error, tr("批量更新待办失败", "Couldn't update selected to-dos")).description(desc.clone()),
                desc,
                prefer_capsule,
                cx,
            );
        }
    }
}

/// Atomically snooze or reschedule reminders on multiple blocks across documents.
/// When `use_set_reminder == true`, untimed to-dos receive a new reminder at `target_ms`.
/// Pre-validates every `(doc_id, block_ref)` before mutating any document.
/// Returns per-document `(doc_id, vec![(new_ref, prev_reminder)])` for lossless Undo.
#[allow(dead_code)]
pub fn batch_snooze_todos(
    items: &[(String, String)],
    target_ms: i64,
    use_set_reminder: bool,
    cx: &mut App,
) -> anyhow::Result<Vec<(String, Vec<(String, Option<InlineReminder>)>)>> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let groups = group_batch_items(items, &store);
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    let mut preflight: Vec<(String, Vec<String>, Vec<Option<InlineReminder>>)> = Vec::with_capacity(groups.len());
    for (doc_id, refs) in groups {
        let prev = inspect_doc_for_batch(&doc_id, &store, cx, |doc| {
            let mut out = Vec::with_capacity(refs.len());
            for r in &refs {
                let info = tasks::inspect_batch_block(doc, r)?;
                anyhow::ensure!(!info.is_code, "代码块不支持日期提醒");
                if !use_set_reminder {
                    anyhow::ensure!(info.first_reminder.is_some(), "块 {r} 没有日期提醒");
                }
                out.push(info.first_reminder);
            }
            Ok(out)
        })?;
        preflight.push((doc_id, refs, prev));
    }

    let mut undo_by_doc = Vec::with_capacity(preflight.len());
    let mut synced = Vec::with_capacity(preflight.len());
    for (doc_id, refs, prev) in preflight {
        let (new_refs, live) = mutate_doc(
            &doc_id,
            cx,
            |core| tasks::snooze_blocks_reminder_in_core(core, &refs, target_ms, use_set_reminder),
            |s| tasks::store_snooze_blocks_reminder(s, &doc_id, &refs, target_ms, use_set_reminder),
        )?;
        if use_set_reminder {
            clear_reminder_state_for_refs(&doc_id, &refs, None, false, cx);
        } else {
            clear_reminder_state_for_refs(&doc_id, &refs, Some(target_ms), true, cx);
        }
        let entries: Vec<(String, Option<InlineReminder>)> = new_refs.into_iter().zip(prev).collect();
        undo_by_doc.push((doc_id.clone(), entries));
        synced.push((doc_id, live));
    }
    sync_after_batch_mutations(&synced, cx);
    Ok(undo_by_doc)
}

/// Restore per-document inline reminders produced by `batch_snooze_todos`.
#[allow(dead_code)]
pub fn batch_set_blocks_reminder(
    updates_by_doc: Vec<(String, Vec<(String, Option<InlineReminder>)>)>,
    cx: &mut App,
) -> anyhow::Result<()> {
    let mut synced = Vec::with_capacity(updates_by_doc.len());
    for (doc_id, updates) in updates_by_doc {
        if updates.is_empty() { continue; }
        let refs: Vec<String> = updates.iter().map(|(r, _)| r.clone()).collect();
        let (_, live) = mutate_doc(
            &doc_id,
            cx,
            |core| tasks::set_blocks_reminder_in_core(core, &updates),
            |s| tasks::store_set_blocks_reminder(s, &doc_id, &updates),
        )?;
        clear_reminder_state_for_refs(&doc_id, &refs, None, false, cx);
        synced.push((doc_id, live));
    }
    sync_after_batch_mutations(&synced, cx);
    Ok(())
}

/// Snooze or reschedule multiple to-dos across documents and present a Toast with one-click Undo.
#[allow(dead_code)]
pub fn batch_snooze_todos_with_feedback(
    items: Vec<(String, String)>,
    target_ms: i64,
    label: String,
    use_set_reminder: bool,
    prefer_capsule: bool,
    cx: &mut App,
) {
    use crate::design::{Toast, ToastTone};
    use crate::settings::tr;
    if items.is_empty() { return; }
    match batch_snooze_todos(&items, target_ms, use_set_reminder, cx) {
        Ok(undo_by_doc) => {
            if undo_by_doc.is_empty() { return; }
            let toast = Toast::new(ToastTone::Success, label.clone()).action(tr("撤销", "Undo"), move |_, cx| {
                let payload = undo_by_doc.clone();
                cx.defer(move |cx| {
                    let _ = batch_set_blocks_reminder(payload, cx);
                });
            });
            report_feedback(toast, label, prefer_capsule, cx);
        }
        Err(e) => {
            let desc = crate::settings::diagnostic(&e.to_string());
            report_feedback(
                Toast::new(ToastTone::Error, tr("批量推迟提醒失败", "Couldn't reschedule selected to-dos")).description(desc.clone()),
                desc,
                prefer_capsule,
                cx,
            );
        }
    }
}

/// Atomically delete multiple to-dos across documents while preserving unselected child subtasks ("删父保子").
/// Pre-validates every `(doc_id, block_ref)` across all target documents before mutating any file.
/// Returns per-document `(doc_id, Vec<DeletedBlock>)` for lossless cross-document Undo.
#[allow(dead_code)]
pub fn batch_delete_todos(
    items: &[(String, String)],
    cx: &mut App,
) -> anyhow::Result<Vec<(String, Vec<tasks::DeletedBlock>)>> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let groups = group_batch_items(items, &store);
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    for (doc_id, refs) in &groups {
        inspect_doc_for_batch(doc_id, &store, cx, |doc| {
            for r in refs {
                let _ = tasks::inspect_batch_block(doc, r)?;
            }
            Ok(())
        })?;
    }

    let mut deleted_by_doc = Vec::with_capacity(groups.len());
    let mut synced = Vec::with_capacity(groups.len());
    for (doc_id, refs) in groups {
        let (deleted, live) = mutate_doc(
            &doc_id,
            cx,
            |core| tasks::delete_blocks_with_origin_in_core(core, &refs),
            |s| tasks::store_delete_blocks_with_origin(s, &doc_id, &refs),
        )?;
        clear_reminder_state_for_refs(&doc_id, &refs, None, true, cx);
        deleted_by_doc.push((doc_id.clone(), deleted));
        synced.push((doc_id, live));
    }
    sync_after_batch_mutations(&synced, cx);
    Ok(deleted_by_doc)
}

/// Restore a cross-document batch of `DeletedBlock`s produced by `batch_delete_todos`.
#[allow(dead_code)]
pub fn batch_restore_deleted_todos(
    deleted_by_doc: Vec<(String, Vec<tasks::DeletedBlock>)>,
    cx: &mut App,
) -> anyhow::Result<()> {
    let mut synced = Vec::with_capacity(deleted_by_doc.len());
    for (doc_id, deleted) in deleted_by_doc {
        if deleted.is_empty() { continue; }
        let deleted_copy = deleted.clone();
        let (_, live) = mutate_doc(
            &doc_id,
            cx,
            |core| tasks::restore_deleted_blocks_in_core(core, deleted),
            |s| tasks::store_restore_deleted_blocks(s, &doc_id, deleted_copy),
        )?;
        synced.push((doc_id, live));
    }
    sync_after_batch_mutations(&synced, cx);
    Ok(())
}

/// Delete multiple to-dos across documents (preserving unselected subtasks) and show a Toast with Undo.
#[allow(dead_code)]
pub fn batch_delete_todos_with_feedback(
    items: Vec<(String, String)>,
    prefer_capsule: bool,
    cx: &mut App,
) {
    use crate::design::{Toast, ToastTone};
    use crate::settings::tr;
    if items.is_empty() { return; }
    match batch_delete_todos(&items, cx) {
        Ok(deleted_by_doc) => {
            let count: usize = deleted_by_doc.iter().map(|(_, v)| v.len()).sum();
            if count == 0 { return; }
            let kept_subtasks = deleted_by_doc.iter().flat_map(|(_, v)| v.iter()).any(|d| !d.promoted_pins.is_empty());
            let msg = if kept_subtasks {
                crate::localized_format!("已删除 {count} 条待办（已保留子任务）", "Deleted {count} to-dos (subtasks kept)")
            } else {
                crate::localized_format!("已删除 {count} 条待办", "Deleted {count} to-dos")
            };
            let toast = Toast::new(ToastTone::Success, msg.clone()).action(tr("撤销", "Undo"), move |_, cx| {
                let payload = deleted_by_doc.clone();
                cx.defer(move |cx| {
                    let _ = batch_restore_deleted_todos(payload, cx);
                });
            });
            report_feedback(toast, msg, prefer_capsule, cx);
        }
        Err(e) => {
            let desc = crate::settings::diagnostic(&e.to_string());
            report_feedback(
                Toast::new(ToastTone::Error, tr("批量删除待办失败", "Couldn't delete selected to-dos")).description(desc.clone()),
                desc,
                prefer_capsule,
                cx,
            );
        }
    }
}

/// Resolve or create the inbox Markdown document used for quick-adding to-dos.
pub fn ensure_inbox_doc(cx: &mut App) -> anyhow::Result<String> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let pref_id = crate::settings::prefs().sticky_inbox_doc;
    let entries = store.listed_rows();
    if !pref_id.is_empty() && entries.iter().any(|e| e.id == pref_id && e.meta.folder.is_none()) {
        return Ok(pref_id);
    }
    let inbox_title = crate::settings::tr("待办收件箱", "Inbox");
    if let Some(found) = entries.iter().find(|e| e.meta.folder.is_none() && (e.title == "待办收件箱" || e.title.eq_ignore_ascii_case("inbox"))) {
        return Ok(found.id.clone());
    }
    let doc = fdl_core::model::Document { title: fdl_core::model::RichText::plain(inbox_title), ..Default::default() };
    let id = store.with(None, |s| s.create_markdown(&doc, ""))?;
    let mut p = crate::settings::prefs();
    p.sticky_inbox_doc = id.clone();
    let _ = crate::settings::save(&p);
    Ok(id)
}

/// Quick-add a to-do (with optional natural time like `18:30 开会` or `明天 9:00`) to the inbox doc.
pub fn quick_add_todo(raw_text: &str, cx: &mut App) -> anyhow::Result<(String, String)> {
    quick_add_todo_opts(raw_text, true, cx)
}

/// Quick-add a to-do with explicit control over whether natural time tokens are parsed.
pub fn quick_add_todo_opts(raw_text: &str, parse_time: bool, cx: &mut App) -> anyhow::Result<(String, String)> {
    let raw_text = raw_text.trim();
    if raw_text.is_empty() { anyhow::bail!("请输入待办内容"); }
    let now_ms = crate::time::now_ms() as i64;
    let (clean, rem) = if parse_time {
        tasks::extract_natural_reminder(raw_text, now_ms)
    } else {
        (raw_text.to_string(), None)
    };
    let doc_id = ensure_inbox_doc(cx)?;
    let new_ref = append_todo(&doc_id, &clean, rem, cx)?;
    Ok((doc_id, new_ref))
}

pub fn append_todo_to_doc(doc_id: &str, text: &str, cx: &mut App) -> anyhow::Result<String> {
    let (text, reminder) = tasks::extract_natural_reminder(text, crate::time::now_ms() as i64);
    append_todo(doc_id, &text, reminder, cx)
}

fn append_todo(doc_id: &str, text: &str, reminder: Option<InlineReminder>, cx: &mut App) -> anyhow::Result<String> {
    let (new_ref, live) = mutate_doc(
        doc_id,
        cx,
        |core| Ok(tasks::append_todo_in_core(core, text, reminder)),
        |s| tasks::store_append_todo(s, doc_id, text, reminder),
    )?;
    sync_after_mutation(doc_id, live, cx);
    Ok(new_ref)
}

/// Open/activate the main PawMD window and jump straight to `(doc_id, block_ref)`.
pub fn jump_to_item(doc_id: String, block_ref: String, cx: &mut App) {
    let target = cx.windows().into_iter().find_map(|w| w.downcast::<crate::app::Workspace>());
    let url = fdl_core::app_url::Target::Doc { top: None, doc: doc_id, block: (!block_ref.is_empty()).then_some(block_ref) }.to_url();
    if let Some(ws) = target {
        let _ = ws.update(cx, |w, window, cx| {
            if !crate::devtools::scripted() { window.activate_window(); }
            w.open_link(&url, window, cx);
        });
        if !crate::devtools::scripted() { cx.activate(true); }
    } else {
        crate::open_main_window(false, None, cx);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            cx.update(|cx| {
                if let Some(ws) = cx.windows().into_iter().find_map(|w| w.downcast::<crate::app::Workspace>()) {
                    let _ = ws.update(cx, |w, window, cx| {
                        if !crate::devtools::scripted() { window.activate_window(); }
                        w.open_link(&url, window, cx);
                    });
                }
            });
        }).detach();
    }
}

/// Tomorrow at 09:00 local time (unix ms), for quick Snooze buttons.
pub fn tomorrow_morning_ms(now_ms: i64) -> i64 {
    tasks::local_day_start(now_ms) + DAY_MS + 9 * tasks::HOUR_MS
}

#[cfg(test)]
mod tests {
    use super::{MINUTE_MS, ReminderState, evaluate_due, in_quiet_hours};
    use crate::time::local_to_unix;
    use fdl_core::model::{InlineReminder, TodoReminderItem};

    fn ts(y: i64, m: u32, d: u32, h: u32, mi: u32) -> i64 {
        local_to_unix(y, m, d, h, mi) * 1000
    }

    fn item(doc: &str, r: &str, notify: i64, done: bool) -> TodoReminderItem {
        TodoReminderItem {
            top: "t".into(),
            doc_id: doc.into(),
            doc_title: "测试".into(),
            block_ref: r.into(),
            text: "提交报告".into(),
            is_todo: true,
            done,
            reminder: Some(InlineReminder { expire: notify, notify, should_notify: true, whole_day: false, repeat: None }),
            context: Default::default(),
        }
    }

    #[test]
    fn quiet_hours_handles_overnight_and_daytime() {
        assert!(in_quiet_hours(ts(2026, 12, 6, 23, 30), "22:00", "08:00"));
        assert!(in_quiet_hours(ts(2026, 12, 6, 7, 15), "22:00", "08:00"));
        assert!(!in_quiet_hours(ts(2026, 12, 6, 12, 0), "22:00", "08:00"));
        assert!(in_quiet_hours(ts(2026, 12, 6, 13, 30), "13:00", "14:00"));
        assert!(!in_quiet_hours(ts(2026, 12, 6, 14, 0), "13:00", "14:00"));
    }

    #[test]
    fn catchup_nag_and_acknowledge_work() {
        let t0 = ts(2026, 12, 6, 10, 0);
        let items = vec![
            item("d1", "#1~aaaa", t0 - 10 * MINUTE_MS, false), // missed while closed
            item("d2", "#2~bbbb", t0 - 5 * MINUTE_MS, true),   // already done -> skipped
        ];
        let mut state = ReminderState::default();
        // Startup catch-up fires d1 immediately.
        let (fired, active, next) = evaluate_due(&items, &mut state, t0, 5, 3, false);
        assert_eq!(fired.len(), 1);
        assert_eq!(active.len(), 1);
        assert_eq!(fired[0].nag_count, 1);
        assert_eq!(next, Some(t0 + 5 * MINUTE_MS));

        // 2 minutes later: no nag yet.
        let (fired2, _, _) = evaluate_due(&items, &mut state, t0 + 2 * MINUTE_MS, 5, 3, false);
        assert!(fired2.is_empty());

        // 5 minutes later: Nag #2 fires!
        let (fired3, _, _) = evaluate_due(&items, &mut state, t0 + 5 * MINUTE_MS, 5, 3, false);
        assert_eq!(fired3.len(), 1);
        assert_eq!(fired3[0].nag_count, 2);

        // Acknowledge stops further nags.
        state.acknowledged.insert(fired3[0].key.clone(), t0 + 6 * MINUTE_MS);
        let (fired4, active4, _) = evaluate_due(&items, &mut state, t0 + 15 * MINUTE_MS, 5, 3, false);
        assert!(fired4.is_empty());
        assert!(active4.is_empty());
    }
}

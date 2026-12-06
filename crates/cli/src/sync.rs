//! `paw sync …`: PawMD's cloud sync from the command line (cloud-sync.md
//! §8). The CLI and the app on one computer are one device: the same session
//! in the keychain, the same links and sync state (`remote::cloud::local`),
//! and a lock per folder so they never sync it at the same time.

use std::path::Path;

use fdl_core::remote::Error;
use fdl_core::remote::cloud::api::{FileVersion, Library};
use fdl_core::remote::cloud::local::{self, Api, Home, Link, Run};
use fdl_core::remote::cloud::{api, signin};
use fdl_core::remote::cloud::status::{AccountState, CloudStatus, FolderSync, Phase, Reason, SyncState};
use fdl_core::top_folders::{TopFolderEntry, TopFolders};
use serde_json::{Value, json};

use crate::Args;
use crate::fail::{Fail, R, fail};

const PLATFORM: &str = "cli";

fn err(e: Error) -> Fail {
    match e {
        Error::Auth(m) if m == api::CLOSED_BETA => fail("closed_beta", m).hint("sign in with another Google account, or ask to join the beta"),
        Error::Auth(m) => fail("signed_out", format!("not signed in: {m}")).hint("`paw sync login` signs in"),
        Error::Offline(m) => fail("offline", format!("can't reach PawMD's cloud: {m}")).hint("check the network; edits stay here and go up on the next sync"),
        Error::Quota(m) => fail("quota", format!("the cloud space is full: {m}")).hint("free some space at the account page (app.pawmd.md/account)"),
        Error::Upgrade => fail("upgrade", "this version of PawMD is too old for the cloud").hint("update PawMD"),
        Error::NotFound(m) => fail("not_found", m),
        Error::RateLimited { .. } => fail("rate_limited", "too many requests just now").hint("try again in a minute"),
        e => fail("sync", e.to_string()),
    }
}

fn http(home: &Home) -> std::sync::Arc<dyn fdl_core::remote::Http + Send + Sync> { local::http_for(&home.base, None) }

fn api(home: &Home) -> Api { home.api(http(home), PLATFORM) }

/// The session's run, or "sign in".
fn run(home: &Home) -> R<Run<'_>> {
    let c = home.load();
    let (Some(token), Some(user)) = (home.token(), c.user) else { return Err(fail("signed_out", "not signed in to PawMD's cloud").hint("`paw sync login` signs in")) };
    if c.expired { return Err(fail("signed_out", format!("the sign-in of {} ran out", user.email)).hint("`paw sync login` signs in again")) }
    Ok(Run { home, http: http(home), token, user: user.id, device: home.device().map_err(err)?, app: local::app_header(PLATFORM) })
}

/// A failed call that says the session is gone marks it, as the app does.
fn noting(home: &Home, e: Error) -> Fail {
    if matches!(e, Error::Auth(_)) { let _ = home.update(|c| c.expired = true); }
    err(e)
}

fn name_of(p: &Path) -> String { p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string()) }

/// The top-level folder `spec` names: its name, path or key.
fn top(spec: &str) -> R<TopFolderEntry> {
    let (entries, _) = TopFolders::entries();
    let path = std::path::absolute(spec).ok().filter(|p| p.exists()).map(|p| p.canonicalize().unwrap_or(p));
    let mut hits: Vec<&TopFolderEntry> = entries.iter().filter(|e| e.key == spec || path.as_ref().is_some_and(|p| e.path.canonicalize().is_ok_and(|q| q == *p))).collect();
    if hits.is_empty() { hits = entries.iter().filter(|e| name_of(&e.path).to_lowercase() == spec.trim_end_matches(['/', '\\']).to_lowercase()).collect(); }
    match hits.as_slice() {
        [e] => Ok((*e).clone()),
        [] => Err(fail("not_found", format!("no top-level folder {spec:?}")).hint("`paw folders` lists them")),
        _ => Err(fail("ambiguous", format!("several folders are called {spec:?}")).hint("pass its path or key instead")),
    }
}

/// Opens `url` in the system browser; the address is printed too, for when that can't happen.
fn open_browser(url: &str) {
    eprintln!("Opening the browser to sign in. If it doesn't open, go to:\n{url}");
    #[cfg(target_os = "macos")]
    let c = std::process::Command::new("/usr/bin/open").arg(url).status();
    #[cfg(target_os = "windows")]
    let c = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).status();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let c = std::process::Command::new("xdg-open").arg(url).status();
    let _ = c;
}

fn state_line(s: &SyncState) -> String {
    match s {
        SyncState::Off => "off".into(),
        SyncState::Synced { at } => format!("synced {}", ago(*at)),
        SyncState::Syncing { phase, done, total, .. } => format!("{} {done}/{total}", match phase { Phase::Checking => "checking", Phase::Uploading | Phase::FirstUpload => "uploading", Phase::Downloading | Phase::FirstDownload => "downloading" }),
        SyncState::Offline => "offline (edits stay here)".into(),
        SyncState::Paused { done, total } => format!("paused at {done}/{total}"),
        SyncState::Attention(r) => format!("needs you: {}", reason(r)),
    }
}

fn reason(r: &Reason) -> String {
    match r {
        Reason::QuotaFull => "the cloud space is full; new edits stay on this computer".into(),
        Reason::TooLarge { files } => format!("{} file(s) over 1 GB not uploaded: {}", files.len(), files.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>().join(", ")),
        Reason::BadNames { files } => format!("{} file(s) with names this system can't use not downloaded: {}", files.len(), files.join(", ")),
        Reason::SignIn => "sign in again (`paw sync login`)".into(),
        Reason::Upgrade => "update PawMD".into(),
        Reason::FirstChoice => "both this folder and the cloud have files: `paw sync now FOLDER --merge` puts them together, or `paw sync clone` downloads into a new folder".into(),
        Reason::LibraryGone => "its cloud copy was removed (restorable for 30 days at app.pawmd.md/account)".into(),
        Reason::OtherSync => "this folder also syncs with GitHub".into(),
        Reason::LocalOnly => "this folder is only on this device".into(),
        Reason::Local { message } | Reason::Other { message } => message.clone(),
    }
}

fn ago(ms: u64) -> String {
    let s = fdl_core::remote::cloud::now().saturating_sub(ms) / 1000;
    match s { 0..60 => "just now".into(), 60..3600 => format!("{} min ago", s / 60), 3600..86400 => format!("{} h ago", s / 3600), _ => format!("{} days ago", s / 86400) }
}

fn size(b: u64) -> String { if b >= 1 << 30 { format!("{:.1} GB", b as f64 / (1u64 << 30) as f64) } else { format!("{:.1} MB", b as f64 / (1u64 << 20) as f64) } }

/// One sync of a linked folder, its progress on stderr; the status it leaves is kept for the app and `status`.
fn sync_one(run: &Run, link: &Link, out: &mut String) -> R<SyncState> {
    let last = std::cell::Cell::new(0u64);
    let progress = |p: Phase, done: u64, total: u64, _: Option<(u64, u64)>| if total > 0 && done != last.get() { last.set(done); eprintln!("{} {done}/{total}", if p == Phase::FirstDownload { "downloading" } else { "uploading" }) };
    let r = local::sync_folder(run, link, &|| false, &progress);
    let prev = run.home.last_state(&link.key).unwrap_or_default();
    let state = local::folder_state(&prev, &r);
    run.home.set_last_state(&link.key, &state);
    match r {
        Ok((_, o)) => {
            let name = name_of(&link.path);
            let mut parts = vec![];
            if !o.uploaded.is_empty() { parts.push(format!("{} up", o.uploaded.len())) }
            if !o.downloaded.is_empty() { parts.push(format!("{} down", o.downloaded.len())) }
            if !o.merged.is_empty() { parts.push(format!("{} merged", o.merged.len())) }
            if !o.conflicts.is_empty() { parts.push(format!("{} conflict(s) kept for you to pick in PawMD", o.conflicts.len())) }
            *out += &format!("{name}\t{}{}\n", state_line(&state), if parts.is_empty() { String::new() } else { format!(" ({})", parts.join(", ")) });
            Ok(state)
        }
        Err(e) => Err(noting(run.home, e)),
    }
}

/// `paw sync SUBCOMMAND …`.
pub fn sync(a: &Args, out: &mut String) -> R<()> {
    let home = Home::new();
    let json_out = a.has("json");
    let sub = a.pos.first().map(String::as_str).unwrap_or("status");
    let arg = |i: usize, what: &str| a.pos.get(i).map(String::as_str).ok_or_else(|| fail("usage", format!("missing {what}")).hint("`paw help sync` shows how to call it"));
    match sub {
        "login" => {
            let id_token = match signin::test_id_token() {
                Some(t) => t,
                None if a.has("device") => signin::device_flow(&*http(&home), &|url, code| eprintln!("On a phone or another computer, go to {url} and enter {code}")).map_err(err)?,
                None => {
                    let p = signin::begin().map_err(|e| err(e).hint("set PAWMD_GOOGLE_DESKTOP_CLIENT_ID and PAWMD_GOOGLE_DESKTOP_SECRET, or use a build that has them"))?;
                    open_browser(&p.url);
                    p.wait(&*http(&home), &format!("{}/signed-in", local::web_base(&home.base)), &|| false).map_err(err)?
                }
            };
            let u = local::sign_in(&home, http(&home), &id_token, PLATFORM).map_err(err)?;
            *out += &if json_out { format!("{}\n", json!({ "signed_in": u })) } else { format!("signed in as {}\n", u.email) };
            Ok(())
        }
        "logout" => {
            if a.has("everywhere") { api(&home).revoke(None).map_err(err)?; }
            local::sign_out(&home, http(&home), PLATFORM).map_err(err)?;
            *out += &if json_out { "{\"signed_out\":true}\n".into() } else { "signed out; the folders stay as they are on this computer\n".to_string() };
            Ok(())
        }
        "status" => {
            let s = status(&home);
            if json_out { *out += &format!("{}\n", serde_json::to_string(&s).unwrap()); return Ok(()) }
            *out += &match &s.account {
                AccountState::SignedOut | AccountState::SigningIn => "not signed in (`paw sync login`)\n".to_string(),
                AccountState::SignedIn { email, .. } => format!("signed in as {email}{}\n", s.usage.map(|u| format!(", {} of {} used", size(u.current + u.history), size(u.quota))).unwrap_or_default()),
                AccountState::Expired { email } => format!("the sign-in of {email} ran out (`paw sync login`)\n"),
            };
            for f in &s.folders {
                let c = if f.conflicts > 0 { format!(", {} conflict(s)", f.conflicts) } else { String::new() };
                *out += &format!("{}\t{}{c}\n", f.name, state_line(&f.state));
            }
            for l in &s.elsewhere { *out += &format!("{}\tin the cloud only (`paw sync clone {} DEST`)\n", l.name, l.id); }
            Ok(())
        }
        "on" => {
            let t = top(arg(1, "a folder")?)?;
            let run = run(&home)?;
            let api = api(&home);
            let link = local::turn_on(&home, &api, &t.key, &t.path, &name_of(&t.path), a.get("join")).map_err(|e| noting(&home, e))?;
            if !json_out { *out += &format!("{} syncs with the cloud now\n", name_of(&t.path)); }
            let state = sync_one(&run, &link, out)?;
            if json_out { *out += &format!("{}\n", json!({ "folder": t.key, "library": link.library, "state": state })); }
            Ok(())
        }
        "off" => {
            let t = top(arg(1, "a folder")?)?;
            let l = local::turn_off(&home, &t.key).map_err(err)?;
            home.set_last_state(&t.key, &SyncState::Off);
            *out += &if json_out { format!("{}\n", json!({ "folder": t.key, "was": l.map(|l| l.library) })) } else { format!("{} no longer syncs; its files stay here\n", name_of(&t.path)) };
            Ok(())
        }
        "now" => {
            let run = run(&home)?;
            let keys: Vec<String> = match a.pos.get(1) {
                Some(spec) => {
                    let t = top(spec)?;
                    if home.load().link(&t.key).is_none() {
                        // Synced before (signed out since): `on` connects it to that cloud folder again, not a new one.
                        let before = fdl_core::remote::engine::State::load(&home.state_dir(&t.key)).is_ok_and(|s| !s.repo.is_empty());
                        let what = if before { "connects it to its cloud folder again" } else { "turns it on" };
                        return Err(fail("not_synced", format!("{} doesn't sync", name_of(&t.path))).hint(format!("`paw sync on {spec}` {what}")))
                    }
                    if a.has("merge") { home.update(|c| if let Some(l) = c.link_mut(&t.key) { l.merge = true }).map_err(err)?; }
                    vec![t.key]
                }
                None => home.load().folders.iter().map(|l| l.key.clone()).collect(),
            };
            if keys.is_empty() { *out += "no folder syncs yet (`paw sync on FOLDER`)\n"; return Ok(()) }
            let all = a.pos.get(1).is_none();
            let mut states = serde_json::Map::new();
            let mut text = String::new();
            for k in keys {
                let Some(link) = home.load().link(&k).cloned() else { continue };
                let st = match sync_one(&run, &link, &mut text) {
                    Ok(st) => st,
                    // All of them: one that can't sync (its cloud copy removed, a file in the way)
                    // says why on its line, and the others still go. Signed out, none can.
                    Err(f) if all && f.code != "signed_out" => {
                        let st = home.last_state(&k).unwrap_or_default();
                        text += &format!("{}\t{}\n", name_of(&link.path), if matches!(st, SyncState::Attention(_)) { state_line(&st) } else { f.message.clone() });
                        st
                    }
                    Err(f) => return Err(f),
                };
                states.insert(k, json!(st));
            }
            *out += &if json_out { format!("{}\n", Value::Object(states)) } else { text };
            Ok(())
        }
        "list-remote" | "ls" => {
            run(&home)?;
            let libs = api(&home).libraries().map_err(|e| noting(&home, e))?;
            let c = home.load();
            if json_out { *out += &format!("{}\n", json!({ "libraries": libs })); return Ok(()) }
            if libs.is_empty() { *out += "nothing in the cloud yet\n"; }
            for l in libs {
                let here = c.folders.iter().find(|x| x.library == l.id).map(|x| format!("\there: {}", x.path.display())).unwrap_or_default();
                *out += &format!("{}\t{}\t{} files, {}\t{}{here}\n", l.name, l.id, l.files, size(l.bytes), ago(l.updated));
            }
            Ok(())
        }
        "clone" => {
            let run = run(&home)?;
            let lib = library(&home, arg(1, "a library (`paw sync list-remote`)")?)?;
            let dest = std::path::absolute(arg(2, "where to put it")?).map_err(|e| fail("bad_args", e.to_string()))?;
            let (entries, fixed) = TopFolders::entries();
            if fixed { return Err(fail("fixed", "this run's folder list is fixed (PAWMD_HOME is set)").hint("set PAWMD_FOLDERS too, or unset PAWMD_HOME")) }
            let key = clone(&run, &lib, &dest, entries).map_err(|e| noting(&home, e))?;
            *out += &if json_out { format!("{}\n", json!({ "library": lib.id, "path": dest, "key": key })) } else { format!("{} downloaded to {} and added to PawMD's folders; it syncs from now on\n", lib.name, dest.display()) };
            Ok(())
        }
        "devices" => {
            run(&home)?;
            if a.pos.get(1).map(String::as_str) == Some("sign-out") {
                let id = arg(2, "a device's id (from `paw sync devices`)")?;
                let ds = api(&home).sessions().map_err(|e| noting(&home, e))?;
                let d = ds.iter().find(|d| d.id.starts_with(id) && !id.is_empty()).ok_or_else(|| fail("not_found", format!("no device {id:?}")).hint("`paw sync devices` lists them"))?;
                if d.current { return Err(fail("usage", "that is this computer").hint("`paw sync logout` signs it out")) }
                api(&home).revoke(Some(&d.id)).map_err(|e| noting(&home, e))?;
                *out += &if json_out { format!("{}\n", json!({ "signed_out": d.id })) } else { format!("signed out {}; its folders stay on it\n", d.device_name) };
                return Ok(());
            }
            let ds = api(&home).sessions().map_err(|e| noting(&home, e))?;
            if json_out { *out += &format!("{}\n", json!({ "devices": ds })); return Ok(()) }
            for d in &ds {
                *out += &format!("{}\t{}\t{}\t{}{}\n", &d.id[..8.min(d.id.len())], d.kind, d.device_name, fmt_time(d.last_seen), if d.current { "\t(this computer)" } else { "" });
            }
            Ok(())
        }
        "history" => {
            let run = run(&home)?;
            let (link, rel) = doc(&home, arg(1, "a document")?)?;
            let vs = api(&home).history(&link.library, &rel).map_err(|e| noting(&home, e))?;
            let _ = run;
            if json_out { *out += &format!("{}\n", json!({ "path": rel, "versions": vs })); return Ok(()) }
            if vs.is_empty() { *out += "no versions in the cloud yet\n"; }
            for (i, v) in vs.iter().enumerate() {
                *out += &format!("{}\t{}\t{}\t{}\t{}\n", i + 1, &v.commit[..12], fmt_time(v.time), v.device_name, v.sha.as_ref().map_or("removed".to_string(), |_| size_b(v.size)));
            }
            Ok(())
        }
        "restore" => {
            let run = run(&home)?;
            let (link, rel) = doc(&home, arg(1, "a document")?)?;
            let which = arg(2, "a version (from `paw sync history DOC`)")?;
            let vs = api(&home).history(&link.library, &rel).map_err(|e| noting(&home, e))?;
            let v: &FileVersion = match which.parse::<usize>() {
                Ok(n) if n >= 1 && n <= vs.len() && which.len() < 6 => &vs[n - 1],
                _ => vs.iter().find(|v| v.commit.starts_with(which)).ok_or_else(|| fail("not_found", format!("no version {which:?} of {rel}")).hint("`paw sync history DOC` lists them"))?,
            };
            if v.sha.is_none() { return Err(fail("bad_args", "that version is the file's removal").hint("pick an earlier one")) }
            let bytes = local::version(&run, &link.library, &v.commit, &rel).map_err(|e| noting(&home, e))?;
            fdl_core::remote::engine::Folder::write(&fdl_core::remote::engine::Dir(link.path.clone()), &rel, &bytes).map_err(err)?;
            let mut text = String::new();
            sync_one(&run, &link, &mut text)?;
            *out += &if json_out { format!("{}\n", json!({ "path": rel, "restored": v.commit })) } else { format!("{rel} is back as it was {} (from {}); the change went up as a new version\n", fmt_time(v.time), v.device_name) };
            Ok(())
        }
        "export" => {
            let run = run(&home)?;
            let dest = std::path::absolute(arg(1, "where to put it")?).map_err(|e| fail("bad_args", e.to_string()))?;
            local::empty_dest(&dest).map_err(err)?;
            let libs = api(&home).libraries().map_err(|e| noting(&home, e))?;
            let mut done = vec![];
            for l in &libs {
                let mut name = l.name.replace(['/', '\\', ':'], "_");
                let mut n = 2;
                while dest.join(&name).exists() { name = format!("{} ({n})", l.name); n += 1 }
                let files = local::download_to(&run, &l.id, None, &dest.join(&name)).map_err(|e| noting(&home, e))?;
                if !json_out { *out += &format!("{}\t{files} files\n", dest.join(&name).display()); }
                done.push(json!({ "library": l.id, "path": dest.join(&name), "files": files }));
            }
            if json_out { *out += &format!("{}\n", json!({ "exported": done })); }
            Ok(())
        }
        x => Err(fail("usage", format!("unknown sync command {x:?}")).hint("`paw help sync` lists them")),
    }
}


/// A time (ms since 1970) where the person is: `civil` puts it in the local zone itself.
fn fmt_time(ms: u64) -> String {
    let (y, mo, d, h, mi) = fdl_core::time::civil(ms / 1000);
    format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

fn size_b(b: u64) -> String { if b < 1024 { format!("{b} B") } else if b < 1 << 20 { format!("{:.1} KB", b as f64 / 1024.) } else { size(b) } }

fn library(home: &Home, spec: &str) -> R<Library> {
    let libs = api(home).libraries().map_err(|e| noting(home, e))?;
    let hits: Vec<Library> = libs.into_iter().filter(|l| l.id == spec || l.name == spec).collect();
    match hits.len() {
        1 => Ok(hits.into_iter().next().unwrap()),
        0 => Err(fail("not_found", format!("no library {spec:?} in the cloud")).hint("`paw sync list-remote` lists them")),
        _ => Err(fail("ambiguous", format!("several libraries are called {spec:?}")).hint("pass its id (`paw sync list-remote`)")),
    }
}

/// A document as the linked folder it is in and its path there: `Folder/a/b.md`, or a path on disk.
fn doc(home: &Home, spec: &str) -> R<(Link, String)> {
    let c = home.load();
    let on_disk = std::path::absolute(spec).ok().filter(|p| p.is_file()).map(|p| p.canonicalize().unwrap_or(p));
    for l in &c.folders {
        let root = l.path.canonicalize().unwrap_or(l.path.clone());
        let rel = match &on_disk {
            Some(p) => p.strip_prefix(&root).ok().map(|r| r.to_string_lossy().replace('\\', "/")),
            None => spec.split_once('/').filter(|(f, _)| name_of(&l.path).eq_ignore_ascii_case(f) || *f == l.key).map(|(_, r)| r.to_string()),
        };
        let Some(rel) = rel else { continue };
        // Extension optional, as elsewhere in the CLI.
        let rel = if l.path.join(&rel).is_file() || on_disk.is_some() { rel } else { ["xml", "md", "excalidraw", "sqlite"].iter().map(|e| format!("{rel}.{e}")).find(|r| l.path.join(r).is_file()).unwrap_or(rel) };
        return Ok((l.clone(), rel));
    }
    Err(fail("not_found", format!("{spec:?} isn't in a synced folder")).hint("write it as FOLDER/path/to/doc.xml, or give its path on disk"))
}

/// Downloads `lib` into `dest` (new or empty), then adds it to the folders PawMD lists and links it: synced
/// first under a stand-in key, so the folder's `.pawmd/` is the library's own when PawMD opens it.
fn clone(run: &Run, lib: &Library, dest: &Path, entries: Vec<TopFolderEntry>) -> Result<String, Error> {
    local::empty_dest(dest)?;
    let temp = format!("clone-{}", uuid::Uuid::new_v4().simple());
    let link = Link { key: temp.clone(), path: dest.to_path_buf(), library: lib.id.clone(), merge: false, paused: false };
    let first = local::sync_folder(run, &link, &|| false, &|_, d, t, _| if t > 0 { eprintln!("downloading {d}/{t}") });
    if let Err(e) = first { let _ = std::fs::remove_dir_all(run.home.state_dir(&temp)); return Err(e) }
    let mut tops = TopFolders::open_with(entries, false, crate::session::open_top);
    let key = tops.add(dest).map_err(|e| Error::Local(e.to_string()))?;
    let state = run.home.state_dir(&key);
    if let Some(p) = state.parent() { let _ = std::fs::create_dir_all(p); }
    std::fs::rename(run.home.state_dir(&temp), &state).map_err(|e| Error::Local(e.to_string()))?;
    let link = Link { key: key.clone(), ..link };
    run.home.update(|c| { c.folders.retain(|x| x.key != key); c.folders.push(link) })?;
    run.home.set_last_state(&key, &SyncState::Synced { at: fdl_core::remote::cloud::now() });
    Ok(key)
}

/// The status as `paw sync status --json` and the app show it.
pub fn status(home: &Home) -> CloudStatus {
    let c = home.load();
    let account = match (&c.user, home.token()) {
        (Some(u), Some(_)) if !c.expired => AccountState::SignedIn { email: u.email.clone(), name: u.name.clone(), picture: u.picture.clone() },
        (Some(u), _) => AccountState::Expired { email: u.email.clone() },
        _ => AccountState::SignedOut,
    };
    let signed_in = matches!(account, AccountState::SignedIn { .. });
    let api = api(home);
    let usage = signed_in.then(|| api.me().ok().map(|m| m.usage)).flatten();
    let libs = if signed_in { api.libraries().unwrap_or_default() } else { vec![] };
    let (entries, _) = TopFolders::entries();
    let folders = entries.iter().map(|e| {
        let link = c.link(&e.key);
        let state = match link {
            None if home.other_sync(&e.key) => SyncState::Attention(Reason::OtherSync),
            None => SyncState::Off,
            Some(_) => home.last_state(&e.key).unwrap_or(SyncState::Syncing { phase: Phase::Checking, done: 0, total: 0, bytes: None }),
        };
        FolderSync { key: e.key.clone(), name: name_of(&e.path), library: link.map(|l| l.library.clone()), state, conflicts: home.conflicts(&e.key) }
    }).collect();
    let elsewhere = libs.into_iter().filter(|l| !c.folders.iter().any(|x| x.library == l.id)).collect();
    CloudStatus { account, usage, folders, elsewhere, ..Default::default() }
}

#[cfg(test)]
mod tests {
    /// Local time, once: 07:46 here prints as 07:46, not shifted by the zone a second time.
    #[test]
    fn times_print_in_the_local_zone_once() {
        let t = fdl_core::time::local_to_unix(2026, 12, 5, 7, 46) as u64;
        assert_eq!(super::fmt_time(t * 1000 + 59_999), "2026-12-05 07:46");
    }
}

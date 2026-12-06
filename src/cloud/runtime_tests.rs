//! A folder's threads against [`FakeCloud`]: the watcher, the settling, pulls, offline and back.

use super::*;
use fdl_core::remote::cloud::FakeCloud;

fn temp(what: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("quiet-cloud-rt-{what}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&p).unwrap();
    p.canonicalize().unwrap()
}

/// Events until `want` says yes (Flush answered on the way), at most `secs`.
fn until(rx: &Receiver<Event>, secs: u64, want: impl Fn(&str, &SyncState) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while let Ok(e) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
        match e {
            Event::Flush(ack) => { let _ = ack.send(()); }
            Event::Folder(k, s) if want(&k, &s) => return true,
            _ => {}
        }
    }
    false
}

fn synced(k: &str, s: &SyncState) -> bool { k == "k" && matches!(s, SyncState::Synced { .. }) }

#[test]
fn a_folder_syncs_at_start_after_edits_and_when_asked() {
    let cloud = Arc::new(FakeCloud::new());
    let home = Home::at(&temp("home"), "https://api.fake.test");
    local::sign_in(&home, cloud.clone(), "fake:a@example.com", "macos").unwrap();
    let root = temp("folder");
    std::fs::write(root.join("a.md"), "one").unwrap();
    let api = home.api(cloud.clone(), "macos");
    let link = local::turn_on(&home, &api, "k", &root, "Notes", None).unwrap();
    let (tx, rx) = channel();
    let ctx = Ctx { home: home.clone(), http: cloud.clone(), token: home.token().unwrap(), user: home.load().user.unwrap().id, device: Device { id: "d".into(), name: "Mac".into() }, events: tx };
    let w = Worker::start(ctx, link.clone());
    assert!(until(&rx, 20, synced), "synced at start");
    // Another computer on the same account.
    let other = Home::at(&temp("other"), "https://api.fake.test");
    local::sign_in(&other, cloud.clone(), "fake:a@example.com", "macos").unwrap();
    let elsewhere = temp("elsewhere");
    let run = Run { home: &other, http: cloud.clone(), token: other.token().unwrap(), user: other.load().user.unwrap().id, device: Device { id: "e".into(), name: "PC".into() }, app: "t".into() };
    let theirs = Link { path: elsewhere.clone(), ..link.clone() };
    local::sync_folder(&run, &theirs, &|| false, &|_, _, _, _| {}).unwrap();
    assert_eq!(std::fs::read_to_string(elsewhere.join("a.md")).unwrap(), "one");
    // An edit here: the watcher wakes the thread, which waits for the files to settle.
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(root.join("b.md"), "two").unwrap();
    assert!(until(&rx, 30, synced), "synced after the edit");
    local::sync_folder(&run, &theirs, &|| false, &|_, _, _, _| {}).unwrap();
    assert_eq!(std::fs::read_to_string(elsewhere.join("b.md")).unwrap(), "two");
    // An edit elsewhere comes down when asked (the live feed, a window coming forward).
    std::fs::write(elsewhere.join("c.md"), "three").unwrap();
    local::sync_folder(&run, &theirs, &|| false, &|_, _, _, _| {}).unwrap();
    let _ = w.tx.send(Cmd::Pull);
    assert!(until(&rx, 20, synced));
    assert_eq!(std::fs::read_to_string(root.join("c.md")).unwrap(), "three");
    // Offline: says so, and catches up when back.
    cloud.set_offline(true);
    let _ = w.tx.send(Cmd::Now);
    assert!(until(&rx, 20, |_, s| *s == SyncState::Offline));
    cloud.set_offline(false);
    assert!(until(&rx, 30, synced), "back after the retry");
    // A lapsed sign-in stops the folder until the person signs in.
    cloud.fail_next("unauthorized");
    let _ = w.tx.send(Cmd::Now);
    assert!(until(&rx, 20, |_, s| *s == SyncState::Attention(fdl_core::remote::cloud::status::Reason::SignIn)));
    drop(w);
}

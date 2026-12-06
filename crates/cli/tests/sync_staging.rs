//! `paw sync` end to end against staging: two computers (each its own
//! temporary folders, cloud home and test account session) sign in, upload,
//! clone, edit both ways, look at a document's history, restore a version and
//! export. Ignored by default; run with
//!
//! ```sh
//! PAWMD_CLOUD_API=https://staging.api.pawmd.md \
//! PAWMD_CLOUD_TEST_SECRET="$(cat ~/.config/quiet/staging-test-secret)" \
//!   cargo test --release -p paw_cli --test sync_staging -- --ignored
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

struct Pc { home: PathBuf, cloud: PathBuf, folders: Option<PathBuf>, email: String }

impl Pc {
    fn paw(&self, args: &[&str]) -> (bool, String, String) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_paw"));
        c.env("PAWMD_NO_TELEMETRY", "1").env("PAWMD_HOME", &self.home).env("PAWMD_CLOUD_HOME", &self.cloud).env("PAWMD_CLOUD_TEST_EMAIL", &self.email).env_remove("PAWMD_FOLDERS");
        if let Some(f) = &self.folders { c.env("PAWMD_FOLDERS", f); }
        let o = c.args(args).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    }
    fn ok(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.paw(args);
        assert!(ok, "paw {args:?} failed:\n{out}\n{err}");
        out
    }
    fn json(&self, args: &[&str]) -> Value { let mut a = args.to_vec(); a.push("--json"); serde_json::from_str(&self.ok(&a)).unwrap() }
}

fn temp(what: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("quiet-sync-e2e-{what}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn read(p: &Path) -> String { std::fs::read_to_string(p).unwrap() }

#[test]
#[ignore]
fn two_computers_through_the_cli() {
    assert!(std::env::var("PAWMD_CLOUD_API").is_ok_and(|a| a.contains("staging")), "set PAWMD_CLOUD_API to staging");
    assert!(std::env::var("PAWMD_CLOUD_TEST_SECRET").is_ok(), "set PAWMD_CLOUD_TEST_SECRET");
    let email = format!("cli-{}@test.pawmd.md", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let a_root = temp("a");
    let notes = a_root.join("Notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(notes.join("周报.md"), "# 周报\n\nv1\n").unwrap();
    let a = Pc { home: notes.clone(), cloud: a_root.join("cloud"), folders: None, email: email.clone() };
    let b_root = temp("b");
    std::fs::create_dir_all(b_root.join("home")).unwrap();
    let b = Pc { home: b_root.join("home"), cloud: b_root.join("cloud"), folders: Some(b_root.join("folders.json")), email };

    assert!(a.ok(&["sync", "status"]).contains("not signed in"));
    assert!(a.ok(&["sync", "login"]).contains("signed in as"));
    a.ok(&["sync", "on", "Notes"]);
    let s = a.json(&["sync", "status"]);
    assert_eq!(s["account"]["state"], "signed_in");
    assert_eq!(s["folders"][0]["state"]["state"], "synced", "{s}");
    let lib = s["folders"][0]["library"].as_str().unwrap().to_string();

    b.ok(&["sync", "login"]);
    let remote = b.json(&["sync", "list-remote"]);
    assert!(remote["libraries"].as_array().unwrap().iter().any(|l| l["id"] == lib.as_str()));
    let b_notes = b_root.join("Notes");
    b.ok(&["sync", "clone", &lib, b_notes.to_str().unwrap()]);
    assert_eq!(read(&b_notes.join("周报.md")), "# 周报\n\nv1\n");
    let folders = read(&b_root.join("folders.json"));
    assert!(folders.contains("Notes"), "{folders}");

    // B edits, A takes it; A edits, B takes it.
    std::fs::write(b_notes.join("周报.md"), "# 周报\n\nv2\n").unwrap();
    std::fs::write(b_notes.join("新.md"), "new\n").unwrap();
    b.ok(&["sync", "now"]);
    a.ok(&["sync", "now", "Notes"]);
    assert_eq!(read(&notes.join("周报.md")), "# 周报\n\nv2\n");
    assert_eq!(read(&notes.join("新.md")), "new\n");

    // Two versions in the history (the index catches up just after a commit).
    let mut versions = 0;
    for _ in 0..20 {
        versions = a.json(&["sync", "history", "Notes/周报.md"])["versions"].as_array().unwrap().len();
        if versions >= 2 { break }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    assert!(versions >= 2, "history has {versions}");
    a.ok(&["sync", "restore", "Notes/周报.md", "2"]);
    assert_eq!(read(&notes.join("周报.md")), "# 周报\n\nv1\n");
    b.ok(&["sync", "now"]);
    assert_eq!(read(&b_notes.join("周报.md")), "# 周报\n\nv1\n");

    let export = a_root.join("export");
    a.ok(&["sync", "export", export.to_str().unwrap()]);
    assert_eq!(read(&export.join("Notes").join("新.md")), "new\n");

    a.ok(&["sync", "off", "Notes"]);
    assert!(notes.join("新.md").exists());
    a.ok(&["sync", "logout"]);
    b.ok(&["sync", "logout"]);
    assert!(a.ok(&["sync", "status"]).contains("not signed in"));
    let (ok, _, err) = b.paw(&["sync", "now"]);
    assert!(!ok && err.contains("signed_out"), "{err}");
    for d in [a_root, b_root] { let _ = std::fs::remove_dir_all(d); }
}

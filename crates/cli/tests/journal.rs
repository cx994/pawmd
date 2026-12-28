//! Integration tests for `paw log` / `paw journal`, `paw run` `lib.log(...)`,
//! split-journal ambiguity protection, and `--dry-run`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use fdl_core::model::{Document, RichText};
use fdl_core::store::Store;
use serde_json::Value;

static N: AtomicU32 = AtomicU32::new(0);

fn temp_library(tag: &str) -> PathBuf {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("quiet-cli-journal-{tag}-{}-{}-{t}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    Store::open_at(dir.clone()).unwrap();
    dir
}

fn paw(lib: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_paw"))
        .env("PAWMD_NO_TELEMETRY", "1")
        .env("PAWMD_OPEN_LOG", lib.with_extension("open.log"))
        .arg("--library")
        .arg(lib)
        .args(args)
        .output()
        .unwrap()
}

fn ok(lib: &Path, args: &[&str]) -> String {
    let o = paw(lib, args);
    assert!(o.status.success(), "paw {args:?} failed:\nstdout: {}\nstderr: {}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

fn json(lib: &Path, args: &[&str]) -> Value {
    let mut a = vec!["--json"];
    a.extend_from_slice(args);
    serde_json::from_str(&ok(lib, &a)).unwrap()
}

fn fails(lib: &Path, args: &[&str]) -> (String, i32) {
    let mut a = vec!["--json"];
    a.extend_from_slice(args);
    let o = paw(lib, &a);
    assert!(!o.status.success(), "paw {args:?} should fail:\nstdout: {}", String::from_utf8_lossy(&o.stdout));
    let e: Value = serde_json::from_slice(&o.stderr).unwrap_or_else(|_| panic!("not JSON: {}", String::from_utf8_lossy(&o.stderr)));
    (e["error"]["code"].as_str().unwrap_or_default().to_string(), o.status.code().unwrap_or(-1))
}

#[test]
fn log_creates_monthly_journal_and_orders_dates_descending() {
    let lib = temp_library("order");

    // 1. First entry creates Journal/2026-12.md with ## 2026-12-27
    let r1 = json(&lib, &["log", "First entry", "--date", "2026-12-27"]);
    assert_eq!(r1["path"], "Journal/2026-12.md");
    assert_eq!(r1["date"], "2026-12-27");
    assert_eq!(r1["month"], "2026-12");
    assert_eq!(r1["created_doc"], true);
    assert_eq!(r1["created_section"], true);
    assert_eq!(r1["appended"], 1);
    assert!(lib.join("Journal/2026-12.md").is_file());

    // 2. Newer entry prepends ## 2026-12-28 above ## 2026-12-27
    let r2 = json(&lib, &["log", "Newer entry", "--date", "2026-12-28"]);
    assert_eq!(r2["created_doc"], false);
    assert_eq!(r2["created_section"], true);
    assert_eq!(r2["appended"], 1);

    // 3. Backfill entry places ## 2026-12-26 below ## 2026-12-27
    let r3 = json(&lib, &["journal", "Backfill", "--date", "2026-12-26"]);
    assert_eq!(r3["created_doc"], false);
    assert_eq!(r3["created_section"], true);

    let md = ok(&lib, &["read", "Journal/2026-12.md"]);
    let p28 = md.find("## 2026-12-28").unwrap();
    let p27 = md.find("## 2026-12-27").unwrap();
    let p26 = md.find("## 2026-12-26").unwrap();
    assert!(p28 < p27 && p27 < p26, "expected descending order:\n{md}");
    assert!(md.contains("First entry") && md.contains("Newer entry") && md.contains("Backfill"), "{md}");

    // 4. Text + --md together is rejected with usage error
    let (code, status) = fails(&lib, &["log", "pos", "--md", "opt"]);
    assert_eq!((code.as_str(), status), ("usage", 2));

    // 5. Invalid calendar date rejected
    let (code, status) = fails(&lib, &["log", "oops", "--date", "2026-02-30"]);
    assert_eq!((code.as_str(), status), ("bad_args", 2));

    let _ = std::fs::remove_dir_all(&lib);
}

#[test]
fn run_lib_log_stages_multiple_entries_into_single_monthly_doc() {
    let lib = temp_library("run-batch");

    let out = ok(&lib, &["run", "-e", r#"
        const a = lib.log("A", { date: "2026-12-28" });
        const b = lib.log("B", { date: "2026-12-28" });
        console.log(JSON.stringify({ a, b }));
    "#]);
    assert!(out.contains("\"created_doc\":true") && out.contains("\"created_doc\":false"), "{out}");

    // Only one monthly file was created and contains both entries under one ## 2026-12-28 heading.
    assert!(lib.join("Journal/2026-12.md").is_file());
    let md = ok(&lib, &["read", "Journal/2026-12.md"]);
    assert_eq!(md.matches("## 2026-12-28").count(), 1, "{md}");
    let pa = md.find('A').unwrap();
    let pb = md.find('B').unwrap();
    assert!(pa < pb, "{md}");

    let _ = std::fs::remove_dir_all(&lib);
}

#[test]
fn duplicate_monthly_journals_fail_closed_and_dry_run_writes_nothing() {
    let lib = temp_library("ambig");

    // Dry-run on empty library mutates nothing on disk.
    let dry = json(&lib, &["log", "Dry note", "--date", "2026-12-28", "--dry-run"]);
    assert_eq!(dry["committed"], false);
    assert!(!lib.join("Journal").exists(), "dry-run must not create folder or file");

    // Create two conflicting active monthly journals for 2026-12 without ## 2026-12-28.
    let mut store = Store::open_at(lib.clone()).unwrap();
    let f = store.create_folder("Journal", None).unwrap();
    let b1 = fdl_core::paste::markdown_to_blocks("## 2026-12-27\n\nDevice A\n", fdl_core::paste::Off { file: true, ..Default::default() });
    let b2 = fdl_core::paste::markdown_to_blocks("## 2026-12-26\n\nDevice B\n", fdl_core::paste::Off { file: true, ..Default::default() });
    store.create_markdown_in(&Document { title: RichText::plain("2026-12"), blocks: b1, ..Default::default() }, "", Some(&f)).unwrap();
    store.create_markdown_in(&Document { title: RichText::plain("2026-12 conflict"), blocks: b2, ..Default::default() }, "", Some(&f)).unwrap();

    // Without unique ## 2026-12-28 anchor -> exit 3 (ambiguous).
    let (code, status) = fails(&lib, &["log", "Should fail", "--date", "2026-12-28"]);
    assert_eq!((code.as_str(), status), ("ambiguous", 3));

    // With unique ## 2026-12-27 anchor -> resolves unambiguously to Device A's file.
    let ok27 = json(&lib, &["log", "Appended to 27", "--date", "2026-12-27"]);
    assert_eq!(ok27["date"], "2026-12-27");
    assert_eq!(ok27["appended"], 1);
    let read27 = ok(&lib, &["read", "Journal/2026-12.md"]);
    assert!(read27.contains("Appended to 27"), "{read27}");

    let _ = std::fs::remove_dir_all(&lib);
}

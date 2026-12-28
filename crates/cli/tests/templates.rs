//! Integration tests for `paw templates`, `paw template insert|save|delete`,
//! credential leak interception, `--dry-run`, and `paw run` template script API.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use fdl_core::store::Store;
use serde_json::Value;

static N: AtomicU32 = AtomicU32::new(0);

fn temp_library(tag: &str) -> PathBuf {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("quiet-cli-templates-{tag}-{}-{}-{t}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    Store::open_at(dir.clone()).unwrap();
    dir
}

fn paw(lib: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_paw"))
        .env("PAWMD_NO_TELEMETRY", "1")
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

fn fails(lib: &Path, args: &[&str]) -> (String, String, i32) {
    let mut a = vec!["--json"];
    a.extend_from_slice(args);
    let o = paw(lib, &a);
    assert!(!o.status.success(), "paw {args:?} should fail:\nstdout: {}", String::from_utf8_lossy(&o.stdout));
    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
    let e: Value = serde_json::from_str(&stderr).unwrap_or_else(|_| panic!("not JSON: {stderr}"));
    (
        e["error"]["code"].as_str().unwrap_or_default().to_string(),
        e["error"]["message"].as_str().unwrap_or_default().to_string(),
        o.status.code().unwrap_or(-1),
    )
}

#[test]
fn templates_list_shows_four_builtins_and_blocks_secret_leaks() {
    let lib = temp_library("guard");

    let listed = json(&lib, &["templates"]);
    let builtins = listed["builtin"].as_array().unwrap();
    assert_eq!(builtins.len(), 4);
    let ids: Vec<&str> = builtins.iter().map(|b| b["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["builtin-paper", "builtin-experiment", "builtin-meeting", "builtin-retro"]);
    assert!(listed["custom"].as_array().unwrap().is_empty());

    // Dynamically build a fake sk-proj secret so scanners aren't tripped by literals.
    let fake_key = format!("sk-proj-{}", "aB3dE5".repeat(6));
    let leak_md = format!("## Config\n- key: {fake_key}");
    let (code, msg, status) = fails(&lib, &["template", "save", "Leaked", "--md", &leak_md]);
    assert_eq!(code, "bad_args");
    assert_eq!(status, 2);
    assert!(!msg.contains(&fake_key), "error message must not echo raw secret: {msg}");
    assert!(!lib.join(".pawmd/templates.json").exists(), "blocked save must not write templates.json");

    // Built-in templates cannot be deleted.
    let (code, _, status) = fails(&lib, &["template", "delete", "builtin-paper"]);
    assert_eq!((code.as_str(), status), ("bad_args", 2));

    let _ = std::fs::remove_dir_all(&lib);
}

#[test]
fn templates_save_insert_delete_dry_run_and_script_api() {
    let lib = temp_library("e2e");

    // Create a note with existing text.
    let _ = json(&lib, &["new", "Weekly", "--md", "Intro paragraph"]);

    // Dry-run save writes nothing.
    let dry_save = json(&lib, &["template", "save", "Checkin", "--md", "## Checkin ({{date}})\n- [ ] Review {{month}}", "--dry-run"]);
    assert_eq!(dry_save["committed"], false);
    assert!(!lib.join(".pawmd/templates.json").exists());

    // Real save persists custom template.
    let saved = json(&lib, &["template", "save", "Checkin", "--md", "## Checkin ({{date}})\n- [ ] Review {{month}}"]);
    assert_eq!(saved["name"], "Checkin");
    assert_eq!(saved["replaced"], false);
    assert!(lib.join(".pawmd/templates.json").is_file());

    // Duplicate without --replace fails.
    let (code, _, _) = fails(&lib, &["template", "save", "Checkin", "--md", "## v2"]);
    assert_eq!(code, "exists");

    // Dry-run insert does not modify note.
    let dry_ins = json(&lib, &["template", "insert", "Weekly", "Checkin", "--date", "2026-12-28", "--dry-run"]);
    assert_eq!(dry_ins["committed"], false);
    let before_md = ok(&lib, &["read", "Weekly"]);
    assert!(!before_md.contains("Checkin (2026-12-28)"));

    // Real insert preserves existing content and expands date variables.
    let ins = json(&lib, &["template", "insert", "Weekly", "Checkin", "--date", "2026-12-28"]);
    assert_eq!(ins["name"], "Checkin");
    assert_eq!(ins["inserted"].as_array().unwrap().len(), 2);

    // Also insert a built-in template at --start.
    let ins_builtin = json(&lib, &["template", "insert", "Weekly", "Experiment Log", "--start", "--date", "2026-12-28"]);
    assert_eq!(ins_builtin["template"], "builtin-experiment");

    let after_md = ok(&lib, &["read", "Weekly"]);
    assert!(after_md.contains("Experiment Log (2026-12-28)"), "{after_md}");
    assert!(after_md.contains("Intro paragraph"), "{after_md}");
    assert!(after_md.contains("Checkin (2026-12-28)"), "{after_md}");
    assert!(after_md.contains("Review 2026-12"), "{after_md}");
    assert!(after_md.find("Experiment Log").unwrap() < after_md.find("Intro paragraph").unwrap());
    assert!(after_md.find("Intro paragraph").unwrap() < after_md.find("Checkin (2026-12-28)").unwrap());

    // Delete custom template.
    let del = json(&lib, &["template", "delete", "Checkin"]);
    assert_eq!(del["name"], "Checkin");
    let listed = json(&lib, &["template", "list"]);
    assert!(listed["custom"].as_array().unwrap().is_empty());

    // Script API (`paw run`): saveTemplate -> insertTemplate -> deleteTemplate.
    let run_out = ok(&lib, &["run", "-e", r###"
        const saved = lib.saveTemplate("Standup", "## Standup {{date}}\n- Yesterday\n- Today");
        const d = lib.doc("Weekly");
        const refs = d.insertTemplate("Standup", { date: "2026-12-29" });
        const all = lib.templates();
        lib.deleteTemplate(saved.id);
        console.log(JSON.stringify({ refs: refs.length, customCount: all.custom.length }));
    "###]);
    assert!(run_out.contains("\"refs\":3") && run_out.contains("\"customCount\":1"), "{run_out}");
    let final_md = ok(&lib, &["read", "Weekly"]);
    assert!(final_md.contains("Standup 2026-12-29"), "{final_md}");

    let _ = std::fs::remove_dir_all(&lib);
}

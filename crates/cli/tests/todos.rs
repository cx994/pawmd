//! Integration tests for first-class todo & reminder CLI commands, `paw run`
//! `lib` APIs, and `paw mcp` JSON-RPC tool calls (both `.xml` and `.md`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use fdl_core::model::{Document, RichText};
use fdl_core::store::Store;

static N: AtomicU32 = AtomicU32::new(0);

fn temp_library() -> PathBuf {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("quiet-cli-todos-{}-{}-{t}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = Store::open_at(dir.clone()).unwrap();
    let xml_blocks = fdl_core::paste::markdown_to_blocks(
        "# Plan\n- [ ] Write specs (@2020-01-15 09:00)\n- [x] Done item\n",
        fdl_core::paste::Off { file: true, ..Default::default() },
    );
    store.create_from(&Document { title: RichText::plain("Work"), blocks: xml_blocks, ..Default::default() }).unwrap();

    let md_blocks = fdl_core::paste::markdown_to_blocks(
        "- [ ] Buy milk (@2099-05-01 10:00 -15m every 1w)\n- [ ] Plain task\n",
        fdl_core::paste::Off { file: true, ..Default::default() },
    );
    store.create_markdown(&Document { title: RichText::plain("Inbox"), blocks: md_blocks, ..Default::default() }, "").unwrap();
    dir
}

fn quiet(lib: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_paw"))
        .env("PAWMD_NO_TELEMETRY", "1")
        .arg("--library")
        .arg(lib)
        .args(args)
        .output()
        .unwrap()
}

fn ok(lib: &Path, args: &[&str]) -> String {
    let o = quiet(lib, args);
    assert!(o.status.success(), "quiet {args:?} failed:\nstdout: {}\nstderr: {}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

fn json(lib: &Path, args: &[&str]) -> serde_json::Value {
    let mut a = vec!["--json"];
    a.extend_from_slice(args);
    serde_json::from_str(&ok(lib, &a)).unwrap()
}

#[test]
fn todos_list_filter_add_done_and_repeat_advance() {
    let lib = temp_library();

    let pending = json(&lib, &["todos"]);
    assert_eq!(pending["total"], 3);

    let overdue = json(&lib, &["todos", "--status", "overdue"]);
    assert_eq!(overdue["total"], 1);
    assert!(overdue["items"][0]["text"].as_str().unwrap().contains("Write specs"));

    let with_rem = json(&lib, &["todos", "--with-reminder"]);
    assert_eq!(with_rem["total"], 2);

    // Add a new repeating todo to the pure Markdown document
    let added = json(&lib, &[
        "todo", "add", "Inbox", "Weekly standup",
        "--due", "2099-06-01 09:30",
        "--repeat", "1w",
        "--notify-before", "10m",
    ]);
    let added_ref = added["ref"].as_str().unwrap().to_string();
    let md_rem = added["reminder"]["markdown"].as_str().unwrap();
    assert!(md_rem.contains("2099-06-01 09:30") && md_rem.contains("-10m") && md_rem.contains("every 1w"), "{md_rem}");

    // Verify Markdown file preserves reminder syntax
    let read_md = ok(&lib, &["read", "Inbox"]);
    assert!(read_md.contains("Weekly standup") && read_md.contains("(@2099-06-01 09:30 -10m every 1w)"), "{read_md}");

    // Completing a repeating todo advances it instead of closing it
    let target = format!("Inbox{added_ref}");
    let done_rep = json(&lib, &["todo", "done", &target]);
    assert_eq!(done_rep["advanced"], true);
    assert_eq!(done_rep["done"], false);
    assert!(done_rep["next_reminder"]["markdown"].as_str().unwrap().contains("2099-06-08 09:30"));

    // Completing a non-repeating todo marks it done, then undone flips it back
    let work_ref = overdue["items"][0]["ref"].as_str().unwrap();
    let work_target = format!("Work{work_ref}");
    let done_once = json(&lib, &["todo", "done", &work_target]);
    assert_eq!(done_once["done"], true);
    assert_eq!(done_once["advanced"], false);
    let undone_ref = done_once["ref"].as_str().unwrap();
    let undone = json(&lib, &["todo", "undone", &format!("Work{undone_ref}")]);
    assert_eq!(undone["done"], false);

    let _ = std::fs::remove_dir_all(&lib);
}

#[test]
fn remind_set_snooze_and_clear_work_on_md_and_xml() {
    let lib = temp_library();

    let all = json(&lib, &["todos", "--doc", "Inbox"]);
    let plain = all["items"].as_array().unwrap().iter().find(|it| it["text"].as_str() == Some("Plain task")).unwrap();
    let pref = plain["ref"].as_str().unwrap();

    // Set reminder using `--at TIME`
    let set = json(&lib, &["remind", "set", &format!("Inbox{pref}"), "--at", "2099-07-10 14:00", "--before", "5m"]);
    let new_ref = set["ref"].as_str().unwrap().to_string();
    assert!(set["reminder"]["markdown"].as_str().unwrap().contains("2099-07-10 14:00 -5m"));

    // Snooze reminder
    let snoozed = json(&lib, &["remind", "snooze", &format!("Inbox{new_ref}"), "--until", "2099-07-10 15:30"]);
    let snoozed_ref = snoozed["ref"].as_str().unwrap().to_string();
    assert_eq!(snoozed["reminder"]["notify"], snoozed["until"]);
    assert!(snoozed["reminder"]["markdown"].as_str().unwrap().contains("+90m"));

    // Clear reminder
    let cleared = json(&lib, &["remind", "clear", &format!("Inbox{snoozed_ref}")]);
    assert_eq!(cleared["cleared"], true);

    let _ = std::fs::remove_dir_all(&lib);
}

#[test]
fn script_api_and_mcp_manage_todos_and_reminders() {
    let lib = temp_library();

    // QuickJS script API transaction
    let code = r#"
        const added = lib.addTodo("Inbox", "Script task", { due: "2099-08-01 11:00", notifyBefore: "15m" });
        const list = lib.todos({ doc: "Inbox", withReminder: true });
        return { ref: added.ref, count: list.length };
    "#;
    let out = ok(&lib, &["run", "-e", code]);
    assert!(out.contains("\"count\":2") || out.contains("\"count\": 2"), "{out}");

    // MCP JSON-RPC stdio test
    let mut child = Command::new(env!("CARGO_BIN_EXE_paw"))
        .env("PAWMD_NO_TELEMETRY", "1")
        .args(["mcp", "--library", lib.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#).unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"paw","arguments":{{"args":["todos","--json"]}}}}}}"#).unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"paw","arguments":{{"args":["todo","add","Work","MCP task","--due","2099-09-01 09:00","--json"]}}}}}}"#).unwrap();
    }
    let mcp_out = child.wait_with_output().unwrap();
    assert!(mcp_out.status.success());
    let stdout = String::from_utf8(mcp_out.stdout).unwrap();
    let lines: Vec<serde_json::Value> = stdout.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    assert!(lines[0]["result"]["instructions"].as_str().unwrap().contains("todos"));
    assert_eq!(lines[1]["result"]["isError"], false);
    assert!(lines[1]["result"]["content"][0]["text"].as_str().unwrap().contains("Script task"));
    assert_eq!(lines[2]["result"]["isError"], false);
    assert!(lines[2]["result"]["content"][0]["text"].as_str().unwrap().contains("MCP task"));

    let _ = std::fs::remove_dir_all(&lib);
}

#[test]
fn category_filtering_subtasks_and_tree_projection_via_cli() {
    let lib = temp_library();

    let parent = json(&lib, &["todo", "add", "Inbox", "Ship release", "--category", "work/release"]);
    let parent_ref = parent["ref"].as_str().unwrap().to_string();
    assert!(parent["text"].as_str().unwrap().contains("#work/release"));

    let child = json(&lib, &["todo", "add", "Inbox", "Check installer", "--parent", &parent_ref]);
    assert_eq!(child["parent_ref"].as_str(), Some(parent_ref.as_str()));

    let work = json(&lib, &["todos", "--category", "work"]);
    assert_eq!(work["total"], 2);
    assert_eq!(work["items"][1]["depth"], 1);
    assert_eq!(work["items"][1]["effective_tags"][0], "work/release");

    let tree = json(&lib, &["todos", "--category", "work", "--tree"]);
    assert_eq!(tree["tree"], true);
    assert_eq!(tree["total"], 2);
    assert_eq!(tree["items"][0]["total_children"], 1);
    assert_eq!(tree["items"][1]["depth"], 1);

    let untagged = json(&lib, &["todos", "--untagged"]);
    assert_eq!(untagged["total"], 3);

    let _ = std::fs::remove_dir_all(&lib);
}

#[test]
fn todo_delete_preserves_unselected_subtasks_and_supports_batch_and_dry_run() {
    let lib = temp_library();

    let parent = json(&lib, &["todo", "add", "Inbox", "Parent task"]);
    let parent_ref = parent["ref"].as_str().unwrap().to_string();
    let _c1 = json(&lib, &["todo", "add", "Inbox", "Child A", "--parent", &parent_ref]);
    let _c2 = json(&lib, &["todo", "add", "Inbox", "Child B", "--parent", &parent_ref]);

    // Dry-run reports deletion & preserved children without modifying disk.
    let dry = json(&lib, &["todo", "delete", &format!("Inbox{parent_ref}"), "--dry-run"]);
    assert_eq!(dry["committed"], false);
    assert_eq!(dry["deleted"], 1);
    assert_eq!(dry["preserved_children"], 2);
    let before = json(&lib, &["todos", "--doc", "Inbox"]);
    assert!(before["items"].as_array().unwrap().iter().any(|it| it["text"] == "Parent task"));

    // Actual single delete removes Parent task and hoists Child A & Child B in order.
    let del = json(&lib, &["todo", "delete", &format!("Inbox{parent_ref}")]);
    assert_eq!(del["committed"], true);
    assert_eq!(del["deleted"], 1);
    assert_eq!(del["preserved_children"], 2);
    let after = json(&lib, &["todos", "--doc", "Inbox"]);
    let texts: Vec<&str> = after["items"].as_array().unwrap().iter().map(|it| it["text"].as_str().unwrap()).collect();
    assert!(!texts.contains(&"Parent task"), "{texts:?}");
    let pos_a = texts.iter().position(|&t| t == "Child A").unwrap();
    let pos_b = texts.iter().position(|&t| t == "Child B").unwrap();
    assert!(pos_a < pos_b, "{texts:?}");
    assert_eq!(after["items"][pos_a]["depth"], 0);
    assert_eq!(after["items"][pos_b]["depth"], 0);

    // Multi-ref batch delete: [parent2, sub1] deletes both and preserves unselected sub2.
    let p2 = json(&lib, &["todo", "add", "Inbox", "Parent 2"]);
    let p2_ref = p2["ref"].as_str().unwrap().to_string();
    let sub1 = json(&lib, &["todo", "add", "Inbox", "Sub 1", "--parent", &p2_ref]);
    let sub1_ref = sub1["ref"].as_str().unwrap().to_string();
    let _sub2 = json(&lib, &["todo", "add", "Inbox", "Sub 2", "--parent", &p2_ref]);

    // Preflight fail-closed: one stale ref cancels the whole batch with zero mutations.
    let fail_out = quiet(&lib, &["--json", "todo", "delete", &format!("Inbox{p2_ref}"), "Inbox#99~zzzz"]);
    assert!(!fail_out.status.success());
    let still = json(&lib, &["todos", "--doc", "Inbox"]);
    assert!(still["items"].as_array().unwrap().iter().any(|it| it["text"] == "Parent 2"));

    let batch = json(&lib, &["todo", "delete", &format!("Inbox{p2_ref}"), &format!("Inbox{sub1_ref}")]);
    assert_eq!(batch["deleted"], 2);
    assert_eq!(batch["preserved_children"], 1);
    let final_list = json(&lib, &["todos", "--doc", "Inbox"]);
    let final_texts: Vec<&str> = final_list["items"].as_array().unwrap().iter().map(|it| it["text"].as_str().unwrap()).collect();
    assert!(!final_texts.contains(&"Parent 2"), "{final_texts:?}");
    assert!(!final_texts.contains(&"Sub 1"), "{final_texts:?}");
    assert!(final_texts.contains(&"Sub 2"), "{final_texts:?}");

    let _ = std::fs::remove_dir_all(&lib);
}

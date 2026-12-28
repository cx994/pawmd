//! Integration tests for `paw attachments`, `paw attachment [read]`,
//! `--pages`, `--sheet`, `--max-chars`, ambiguity handling, path-traversal
//! protection, and `paw run` script API.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use fdl_core::model::{Block, BlockKind, Document, FileBlock, FileView, RichText};
use fdl_core::store::Store;
use serde_json::Value;

static N: AtomicU32 = AtomicU32::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "quiet-cli-attachments-{tag}-{}-{}-{t}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut dir) = (Vec::new(), Vec::new());
    for &(name, data) in entries {
        let crc = crc32(data);
        let local = out.len() as u32;
        let head = |sig: u32, central: bool| {
            let mut h = sig.to_le_bytes().to_vec();
            if central { h.extend(20u16.to_le_bytes()); }
            h.extend(20u16.to_le_bytes());
            h.extend((1u16 << 11).to_le_bytes());
            h.extend(0u16.to_le_bytes()); // Store
            h.extend([0u8; 4]);
            h.extend(crc.to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.extend((name.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes());
            if central {
                h.extend([0u8; 10]);
                h.extend(local.to_le_bytes());
            }
            h.extend(name.as_bytes());
            h
        };
        out.extend(head(0x0403_4b50, false));
        out.extend_from_slice(data);
        dir.extend(head(0x0201_4b50, true));
    }
    let cd_off = out.len() as u32;
    out.extend(&dir);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0u8; 4]);
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(cd_off.to_le_bytes());
    out.extend([0u8; 2]);
    out
}

fn sample_xlsx() -> Vec<u8> {
    let wb = br#"<?xml version="1.0"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Metrics" sheetId="1" r:id="rId1"/>
    <sheet name="Notes" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#;
    let rels = br#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Target="worksheets/sheet2.xml"/>
</Relationships>"#;
    let s1 = br#"<?xml version="1.0"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Metric</t></is></c><c r="B1" t="inlineStr"><is><t>Value</t></is></c></row>
    <row r="2"><c r="A2" t="inlineStr"><is><t>Acc</t></is></c><c r="B2" t="inlineStr"><is><t>94.2%</t></is></c></row>
  </sheetData>
</worksheet>"#;
    let s2 = br#"<?xml version="1.0"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Remark</t></is></c></row>
    <row r="2"><c r="A2" t="inlineStr"><is><t>All checks passed</t></is></c></row>
  </sheetData>
</worksheet>"#;
    build_stored_zip(&[
        ("xl/workbook.xml", wb),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/worksheets/sheet1.xml", s1),
        ("xl/worksheets/sheet2.xml", s2),
    ])
}

fn sample_pdf() -> Vec<u8> {
    let p1 = b"BT /F1 12 Tf (First Page Summary) Tj ET";
    let p2 = b"BT /F1 12 Tf (Second Page Appendix) Tj ET";
    format!(
        "%PDF-1.4\n\
1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
2 0 obj\n<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>\nendobj\n\
3 0 obj\n<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>\nendobj\n\
4 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n\
5 0 obj\n<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>\nendobj\n\
6 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n\
%%EOF\n",
        p1.len(),
        String::from_utf8_lossy(p1),
        p2.len(),
        String::from_utf8_lossy(p2)
    )
    .into_bytes()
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
    assert!(
        o.status.success(),
        "paw {args:?} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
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
    assert!(
        !o.status.success(),
        "paw {args:?} should fail:\nstdout: {}",
        String::from_utf8_lossy(&o.stdout)
    );
    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
    let e: Value = serde_json::from_str(&stderr).unwrap_or_else(|_| panic!("not JSON: {stderr}"));
    (
        e["error"]["code"].as_str().unwrap_or_default().to_string(),
        e["error"]["message"].as_str().unwrap_or_default().to_string(),
        o.status.code().unwrap_or(-1),
    )
}

#[test]
fn attachments_list_read_filters_ambiguity_traversal_and_js_api() {
    let base = temp_dir("suite");
    let lib = base.join("vault");
    let outside = base.join("outside.txt");
    std::fs::write(&outside, "TOP_SECRET_OUTSIDE_VAULT").unwrap();

    let mut store = Store::open_at(lib.clone()).unwrap();
    let assets_u1 = lib.join(".assets/files/u1");
    let assets_u2 = lib.join(".assets/files/u2");
    std::fs::create_dir_all(&assets_u1).unwrap();
    std::fs::create_dir_all(&assets_u2).unwrap();
    std::fs::write(assets_u1.join("results.xlsx"), sample_xlsx()).unwrap();
    std::fs::write(assets_u2.join("paper.pdf"), sample_pdf()).unwrap();
    std::fs::write(lib.join("metrics.csv"), "Model,Score\nAlpha,0.91\nBeta,0.95\n").unwrap();

    let single_doc = Document {
        title: RichText::plain("SingleDoc"),
        blocks: vec![
            Block::text("Attached spreadsheet:"),
            Block::new(
                BlockKind::File(FileBlock {
                    src_kind: "path".into(),
                    src: ".assets/files/u1/results.xlsx".into(),
                    name: "results.xlsx".into(),
                    view: FileView::Preview,
                }),
                RichText::default(),
            ),
        ],
        ..Document::default()
    };
    store.create_from(&single_doc).unwrap();

    let multi_doc = Document {
        title: RichText::plain("MultiDoc"),
        blocks: vec![
            Block::text("Multiple attachments:"),
            Block::new(
                BlockKind::File(FileBlock {
                    src_kind: "path".into(),
                    src: ".assets/files/u1/results.xlsx".into(),
                    name: "results.xlsx".into(),
                    view: FileView::Preview,
                }),
                RichText::default(),
            ),
            Block::new(
                BlockKind::File(FileBlock {
                    src_kind: "path".into(),
                    src: ".assets/files/u2/paper.pdf".into(),
                    name: "paper.pdf".into(),
                    view: FileView::Preview,
                }),
                RichText::default(),
            ),
        ],
        ..Document::default()
    };
    store.create_from(&multi_doc).unwrap();

    // 1. `paw attachments MultiDoc` lists both attachments.
    let listed = json(&lib, &["attachments", "MultiDoc"]);
    let items = listed["attachments"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["name"], "results.xlsx");
    assert_eq!(items[0]["kind"], "xlsx");
    assert_eq!(items[0]["exists"], true);
    assert_eq!(items[1]["name"], "paper.pdf");
    assert_eq!(items[1]["kind"], "pdf");
    let xlsx_ref = items[0]["ref"].as_str().unwrap().to_string();
    let pdf_ref = items[1]["ref"].as_str().unwrap().to_string();

    // 2. `paw attachment SingleDoc` auto-selects the single attachment.
    let auto = json(&lib, &["attachment", "SingleDoc"]);
    assert_eq!(auto["kind"], "xlsx");
    assert_eq!(auto["total_units"], 2);
    assert!(auto["text"].as_str().unwrap().contains("| Acc | 94.2% |"));

    // 3. `paw attachment MultiDoc` without #REF returns ambiguous (exit 3).
    let (code, _, exit) = fails(&lib, &["attachment", "MultiDoc"]);
    assert_eq!((code.as_str(), exit), ("ambiguous", 3));

    // 4. `paw attachment MultiDoc#REF --sheet Notes` & two-positional `paw attachment MultiDoc #REF`.
    let spec_xlsx = format!("MultiDoc{xlsx_ref}");
    let sheet_only = json(&lib, &["attachment", &spec_xlsx, "--sheet", "Notes"]);
    assert!(sheet_only["text"].as_str().unwrap().contains("All checks passed"));
    assert!(!sheet_only["text"].as_str().unwrap().contains("94.2%"));

    let two_pos = json(&lib, &["attachment", "read", "MultiDoc", &pdf_ref, "--pages", "2-2"]);
    assert_eq!(two_pos["kind"], "pdf");
    assert_eq!(two_pos["total_units"], 2);
    assert!(two_pos["text"].as_str().unwrap().contains("Second Page Appendix"));
    assert!(!two_pos["text"].as_str().unwrap().contains("First Page Summary"));

    // 5. Direct library-relative file path with `--max-chars`.
    let csv_res = json(&lib, &["attachment", "metrics.csv", "--max-chars", "24"]);
    assert_eq!(csv_res["kind"], "csv");
    assert_eq!(csv_res["truncated"], true);
    assert!(csv_res["text"].as_str().unwrap().chars().count() <= 24);

    // 6. Path traversal & outside absolute path are strictly rejected.
    let (code, _, _) = fails(&lib, &["attachment", "../outside.txt"]);
    assert_eq!(code, "forbidden");
    let (code, _, _) = fails(&lib, &["attachment", outside.to_str().unwrap()]);
    assert_eq!(code, "forbidden");

    // 7. `paw run` JavaScript script API.
    let js_out = ok(
        &lib,
        &[
            "run",
            "-e",
            "const d = lib.doc('MultiDoc'); const list = d.attachments(); const pdf = d.readAttachment(list.attachments[1].ref, { pages: '1-1' }); const csv = lib.readAttachment('metrics.csv'); return { count: list.total, pdf: pdf.text, csv: csv.kind };",
        ],
    );
    let parsed: Value = serde_json::from_str(&js_out).unwrap();
    assert_eq!(parsed["count"], 2);
    assert!(parsed["pdf"].as_str().unwrap().contains("First Page Summary"));
    assert_eq!(parsed["csv"], "csv");

    // 8. Human-readable text output works for both commands.
    let txt_list = ok(&lib, &["attachments", "MultiDoc"]);
    assert!(txt_list.contains("2 attachment(s)"));
    let txt_read = ok(&lib, &["attachment", &spec_xlsx, "--sheet", "Metrics"]);
    assert!(txt_read.contains("results.xlsx  [xlsx]"));
    assert!(txt_read.contains("94.2%"));

    let _ = std::fs::remove_dir_all(&base);
}

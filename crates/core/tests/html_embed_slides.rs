use fdl_core::docxml;
use fdl_core::editor::core::Core;
use fdl_core::html_embed::{PrepareError, PrepareOptions, extract_candidates, prepare_html, shell_html};
use fdl_core::markdown;
use fdl_core::model::{Block, BlockKind, Document, HtmlEmbed, RichText};
use fdl_core::slides::{SlideDeck, slide_index_for_block};
use fdl_core::store::Store;

#[test]
fn docxml_and_markdown_roundtrip_html_embed_and_slide_break() {
    let mut doc = Document::default();
    doc.title = RichText::plain("HTML Report & Slides");
    let mut fig = HtmlEmbed::new(".assets/files/u1/report.html", "report.html");
    fig.selector = Some("#fig-1c".into());
    fig.label = Some("Figure 1c".into());
    fig.height = Some(460.);

    let mut tbl = HtmlEmbed::new(".assets/files/u1/report.html", "report.html");
    tbl.selector = Some("#sec-metrics-table".into());
    tbl.label = Some("Full Benchmark Table".into());

    let whole = HtmlEmbed::new(".assets/files/u2/overview.html", "overview.html");

    doc.blocks = vec![
        Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("Intro")),
        Block::new(BlockKind::Divider, RichText::default()),
        Block::new(BlockKind::HtmlEmbed(fig.clone()), RichText::default()),
        Block::new(BlockKind::SlideBreak, RichText::default()),
        Block::new(BlockKind::HtmlEmbed(tbl.clone()), RichText::default()),
        Block::new(BlockKind::SlideBreak, RichText::default()),
        Block::new(BlockKind::HtmlEmbed(whole.clone()), RichText::default()),
        Block::new(
            BlockKind::Code { lang: "html".into(), caption: None, wrap: false, show_code: false, max_rows: None },
            RichText::plain("<!-- paw:slide -->\n<!-- paw:html selector=\"#x\" -->\n[x.html](x.html)"),
        ),
    ];

    // 1. DocxXML round-trip
    let xml = docxml::serialize(&doc);
    let back_xml = docxml::parse(&xml).unwrap();
    assert_eq!(back_xml.blocks.len(), doc.blocks.len());
    assert_eq!(back_xml.blocks[1].kind, BlockKind::Divider);
    assert_eq!(back_xml.blocks[2].kind, BlockKind::HtmlEmbed(fig.clone()));
    assert_eq!(back_xml.blocks[3].kind, BlockKind::SlideBreak);
    assert_eq!(back_xml.blocks[4].kind, BlockKind::HtmlEmbed(tbl.clone()));
    assert_eq!(back_xml.blocks[5].kind, BlockKind::SlideBreak);
    assert_eq!(back_xml.blocks[6].kind, BlockKind::HtmlEmbed(whole.clone()));
    assert!(matches!(back_xml.blocks[7].kind, BlockKind::Code { ref lang, .. } if lang.eq_ignore_ascii_case("html")));

    // 2. Markdown round-trip (with YAML front matter preserved & untouched)
    let front = "---\ntitle: Demo\n---\n\n";
    let md = markdown::write_file(&doc, front, None);
    assert!(md.contains("<!-- paw:slide -->"));
    assert!(md.contains("---\n"));
    assert!(md.contains("<!-- paw:html selector=\"#fig-1c\" label=\"Figure 1c\" height=\"460\" -->\n[report.html](.assets/files/u1/report.html)"));
    assert!(md.contains("<!-- paw:html -->\n[overview.html](.assets/files/u2/overview.html)"));

    let back_md = markdown::parse_file(&md, "HTML Report & Slides", None);
    assert_eq!(back_md.blocks.len(), doc.blocks.len());
    assert_eq!(back_md.blocks[1].kind, BlockKind::Divider);
    assert_eq!(back_md.blocks[2].kind, BlockKind::HtmlEmbed(fig));
    assert_eq!(back_md.blocks[3].kind, BlockKind::SlideBreak);
    assert_eq!(back_md.blocks[4].kind, BlockKind::HtmlEmbed(tbl));
    assert_eq!(back_md.blocks[5].kind, BlockKind::SlideBreak);
    assert_eq!(back_md.blocks[6].kind, BlockKind::HtmlEmbed(whole));
    // Code block containing `<!-- paw:slide -->` and `<!-- paw:html -->` stayed a plain HTML code block!
    assert!(matches!(back_md.blocks[7].kind, BlockKind::Code { ref lang, .. } if lang.eq_ignore_ascii_case("html")));
    assert!(back_md.blocks[7].text.text.contains("<!-- paw:slide -->"));

    // 3. Regular link without marker is NOT turned into HtmlEmbed
    let plain_md = "[report.html](.assets/files/u1/report.html)\n\n---\n\n> <!-- paw:slide -->\n";
    let plain_doc = markdown::parse_file(plain_md, "Plain", None);
    assert!(matches!(plain_doc.blocks[0].kind, BlockKind::Text));
    assert!(matches!(plain_doc.blocks[1].kind, BlockKind::Divider));
    assert!(matches!(plain_doc.blocks[2].kind, BlockKind::Quote));
    assert!(plain_doc.blocks[2].children.iter().all(|c| !matches!(c.kind, BlockKind::SlideBreak)));

    // 4. Slide deck grouping ignores `---` and code blocks, splits only on `SlideBreak`
    let deck = SlideDeck::from_document(&back_md);
    assert_eq!(deck.len(), 3);
    assert_eq!(slide_index_for_block(&back_md, back_md.blocks[2].id), 0);
    assert_eq!(slide_index_for_block(&back_md, back_md.blocks[4].id), 1);
    assert_eq!(slide_index_for_block(&back_md, back_md.blocks[6].id), 2);
}

#[test]
fn store_lifecycle_preserves_html_embed_assets_across_save_duplicate_move_and_cleanup() {
    let dir = std::env::temp_dir().join(format!("pawmd-html-embed-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open_library(dir.clone()).unwrap();

    // Put a referenced HTML report and an orphan HTML file into library `.assets/files/`.
    let live_dir = dir.join(".assets").join("files").join("live-1");
    let orphan_dir = dir.join(".assets").join("files").join("orphan-1");
    std::fs::create_dir_all(&live_dir).unwrap();
    std::fs::create_dir_all(&orphan_dir).unwrap();
    let live_file = live_dir.join("bench.html");
    let orphan_file = orphan_dir.join("unused.html");
    std::fs::write(&live_file, "<!DOCTYPE html><html><body><figure id=\"fig-1\">chart</figure></body></html>").unwrap();
    std::fs::write(&orphan_file, "<!DOCTYPE html><html><body>orphan</body></html>").unwrap();

    // Create a Markdown note with two embeds referencing the SAME HTML attachment with different selectors.
    let mut doc = Document::default();
    doc.title = RichText::plain("Report Notes");
    let mut e1 = HtmlEmbed::new(live_file.to_string_lossy().to_string(), "bench.html");
    e1.selector = Some("#fig-1".into());
    let e2 = HtmlEmbed::new(live_file.to_string_lossy().to_string(), "bench.html");
    doc.blocks = vec![
        Block::new(BlockKind::HtmlEmbed(e1), RichText::default()),
        Block::new(BlockKind::SlideBreak, RichText::default()),
        Block::new(BlockKind::HtmlEmbed(e2), RichText::default()),
    ];
    let id = store.create_markdown(&doc, "").unwrap();

    // Reopen and verify asset_sources & selectors survive.
    let reopened = store.load(&id).unwrap();
    let srcs = reopened.asset_sources();
    assert_eq!(srcs.len(), 2);
    assert!(srcs.iter().all(|s| s.ends_with("bench.html")));
    assert!(matches!(&reopened.blocks[0].kind, BlockKind::HtmlEmbed(h) if h.selector.as_deref() == Some("#fig-1")));
    assert!(matches!(&reopened.blocks[1].kind, BlockKind::SlideBreak));
    assert!(matches!(&reopened.blocks[2].kind, BlockKind::HtmlEmbed(h) if h.selector.is_none()));

    // Duplicate and verify the copy keeps its HTML attachment link.
    let copy_id = store.duplicate(&id, "Report Notes Copy").unwrap();
    let copy_doc = store.load(&copy_id).unwrap();
    assert_eq!(copy_doc.asset_sources().len(), 2);

    // Move into a subfolder and verify relative path rewriting preserves attachment resolution!
    let folder_id = store.create_folder("Sub", None).unwrap();
    store.set_parent(&id, Some(&folder_id)).unwrap();
    let moved = store.load(&id).unwrap();
    assert_eq!(moved.asset_sources().len(), 2);
    for src in moved.asset_sources() {
        assert!(std::path::Path::new(&src).is_file(), "moved embed source should resolve to existing file: {src}");
    }

    // Unused asset cleanup MUST preserve `live_file` and identify `orphan_file` as unused.
    let unused = Store::unused_assets_at(dir.clone(), vec![], vec![]).unwrap();
    let names: Vec<String> = unused.into_iter().map(|(n, _)| n).collect();
    assert!(names.iter().any(|n| n.ends_with("unused.html")), "orphan HTML should be reported unused: {names:?}");
    assert!(!names.iter().any(|n| n.ends_with("bench.html")), "referenced HTML embed must NOT be reported unused: {names:?}");
    let removed = Store::remove_unused_assets(&dir, &names);
    assert!(removed >= 1);
    assert!(live_file.is_file(), "referenced HTML embed attachment must NOT be swept");
    assert!(!orphan_file.is_file(), "orphan HTML should be removed");

    // Editor Core undo/redo & asset_refs()
    let mut core = Core::new(moved);
    let first_id = core.doc.blocks[0].id;
    let BlockKind::HtmlEmbed(mut updated) = core.doc.blocks[0].kind.clone() else { panic!() };
    updated.selector = Some("#fig-2".into());
    assert!(core.set_html_embed(first_id, updated));
    assert!(matches!(&core.doc.blocks[0].kind, BlockKind::HtmlEmbed(h) if h.selector.as_deref() == Some("#fig-2")));
    assert!(core.asset_refs().iter().any(|s| s.ends_with("bench.html")));
    core.undo();
    assert!(matches!(&core.doc.blocks[0].kind, BlockKind::HtmlEmbed(h) if h.selector.as_deref() == Some("#fig-1")));
    core.redo();
    assert!(matches!(&core.doc.blocks[0].kind, BlockKind::HtmlEmbed(h) if h.selector.as_deref() == Some("#fig-2")));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn html_isolation_keeps_tooltip_and_rejects_missing_selector() {
    let html = r#"<!DOCTYPE html><html><head><style>
      :root { --accent: #336df4; }
      .wrap .plate svg rect { fill: var(--accent); }
      #extTip { position: fixed; pointer-events: none; opacity: 0; }
    </style></head><body>
      <div class="wrap">
        <section id="sec-other"><p>Unrelated section</p></section>
        <div class="plate">
          <figure id="fig-chart"><svg><rect class="hit" width="10" height="10"/></svg></figure>
        </div>
        <section id="sec-tbl"><table><tbody><tr><td>A</td></tr><tr><td>B</td></tr></tbody></table></section>
        <div id="extTip" role="status" aria-live="polite"></div>
      </div>
      <script>document.getElementById('extTip').textContent = 'ok';</script>
    </body></html>"#;

    let isolated = prepare_html(html, &PrepareOptions { selector: Some("#fig-chart"), allow_scripts: false, presentation_fit: true }).unwrap();
    assert!(isolated.has_scripts);
    assert!(isolated.html.contains("data-paw-embed-target=\"1\""));
    assert!(isolated.html.contains("data-paw-embed-ancestor=\"1\""));
    assert!(isolated.html.contains("data-paw-embed-overlay=\"1\""));
    assert!(!isolated.html.contains("document.getElementById('extTip')"), "scripts must be stripped when unauthorized");
    assert!(isolated.html.contains("script-src 'none'"));

    let authorized = prepare_html(html, &PrepareOptions { selector: Some("#fig-chart"), allow_scripts: true, presentation_fit: false }).unwrap();
    assert!(authorized.html.contains("document.getElementById('extTip')"));
    assert!(authorized.html.contains("connect-src 'none'"));
    assert!(authorized.html.contains("frame-src 'none'"));

    // Missing selector MUST error and NEVER fall back to whole page.
    let err = prepare_html(html, &PrepareOptions { selector: Some("#sec-other #fig-chart"), allow_scripts: false, presentation_fit: false }).unwrap_err();
    assert!(matches!(err, PrepareError::SelectorNotFound(_)));

    // Shell sandbox never combines allow-scripts with allow-same-origin.
    assert!(!shell_html("https://pawmd-embed.invalid/content/1", true).contains("allow-same-origin"));
    assert!(extract_candidates(html).iter().any(|c| c.selector == "#fig-chart"));
    // Visual figure gets figure-fit markers while table section stays scrollable.
    assert!(isolated.html.contains("data-paw-embed-fit=\"figure\""));
    assert!(isolated.html.contains("data-paw-embed-graphic=\"1\""));
    let tbl_iso = prepare_html(html, &PrepareOptions { selector: Some("#sec-tbl"), allow_scripts: false, presentation_fit: true }).unwrap();
    let tbl_body = tbl_iso.html.split("<body").nth(1).unwrap_or("");
    assert!(!tbl_body.contains("data-paw-embed-fit=\"figure\""), "table section must not get figure-fit attribute");
    assert!(tbl_iso.html.contains("overflow: auto !important;"));

    // Multi-selector isolation merges multiple regions into one document with one frame.
    let multi = prepare_html(html, &PrepareOptions { selector: Some("#fig-chart, #sec-tbl"), allow_scripts: false, presentation_fit: false }).unwrap();
    assert!(multi.html.contains("data-paw-embed-multi=\"1\""));
    assert_eq!(multi.html.matches("data-paw-embed-target=\"1\"").count(), 2);
    assert!(multi.html.contains("data-paw-embed-overlay=\"1\""));
    assert!(multi.matched_summary.as_deref() == Some("figure#fig-chart (+1 more)"));

    // Nested ancestor+descendant pair collapses to the outer target so its siblings stay visible.
    let nested = prepare_html(html, &PrepareOptions { selector: Some("#sec-tbl, #sec-tbl table"), allow_scripts: false, presentation_fit: false }).unwrap();
    assert_eq!(nested.html.matches("data-paw-embed-target=\"1\"").count(), 1);
    assert!(!nested.html.contains("data-paw-embed-multi=\"1\""));

    // Partial missing selector in comma list MUST fail closed.
    let partial_err = prepare_html(html, &PrepareOptions { selector: Some("#fig-chart, #does-not-exist"), allow_scripts: false, presentation_fit: false }).unwrap_err();
    assert_eq!(partial_err, PrepareError::SelectorNotFound("#does-not-exist".into()));

    // Selector splitter respects commas inside attribute values.
    assert_eq!(
        fdl_core::html_embed::split_selector_list(r#"[data-k="a,b"], #fig-chart , #sec-tbl"#),
        vec![r#"[data-k="a,b"]"#.to_string(), "#fig-chart".to_string(), "#sec-tbl".to_string()]
    );
}

#[test]
fn html_embed_path_security_boundary_blocks_external_traversal_devices_and_reparse_points() {
    use fdl_core::store::{html_embed_path_in, sanitize_html_filename};

    let base = std::env::temp_dir().join(format!("pawmd-embed-sec-{}", uuid::Uuid::new_v4()));
    let lib = base.join("lib");
    let outside_txt = base.join("outside.txt");
    let outside_html = base.join("outside.html");
    let valid_dir = lib.join(".assets").join("files").join("u1");
    let thumbs_dir = lib.join(".assets").join("thumbs").join("html-embed");
    std::fs::create_dir_all(&valid_dir).unwrap();
    std::fs::create_dir_all(&thumbs_dir).unwrap();
    std::fs::write(&outside_txt, "SECRET OUTSIDE").unwrap();
    std::fs::write(&outside_html, "<html><body>SECRET</body></html>").unwrap();

    let valid_html = valid_dir.join("report.html");
    let valid_htm = valid_dir.join("chart.HTM");
    let root_asset_html = lib.join(".assets").join("copied.html");
    let non_html_asset = valid_dir.join("notes.txt");
    let thumb_html = thumbs_dir.join("fake.html");
    let hidden_html = valid_dir.join(".hidden.html");
    std::fs::write(&valid_html, "<html><body>ok</body></html>").unwrap();
    std::fs::write(&valid_htm, "<html><body>ok</body></html>").unwrap();
    std::fs::write(&root_asset_html, "<html><body>ok</body></html>").unwrap();
    std::fs::write(&non_html_asset, "plain text").unwrap();
    std::fs::write(&thumb_html, "<html><body>thumb</body></html>").unwrap();
    std::fs::write(&hidden_html, "<html><body>hidden</body></html>").unwrap();

    // Managed attachments inside `.assets` with `.html`/`.htm` succeed.
    assert!(html_embed_path_in(&lib, ".assets/files/u1/report.html").is_some());
    assert!(html_embed_path_in(&lib, &valid_html.to_string_lossy()).is_some());
    assert!(html_embed_path_in(&lib, ".assets/files/u1/chart.HTM").is_some());
    assert!(html_embed_path_in(&lib, ".assets/copied.html").is_some());

    // External files, traversal, non-HTML, thumbs, hidden, URI schemes, UNC, and device paths MUST be rejected.
    let bad_inputs = [
        outside_txt.to_string_lossy().to_string(),
        outside_html.to_string_lossy().to_string(),
        "../outside.html".to_string(),
        ".assets/../../outside.html".to_string(),
        ".assets/files/u1/../../../outside.html".to_string(),
        ".assets/files/u1/notes.txt".to_string(),
        non_html_asset.to_string_lossy().to_string(),
        ".assets/thumbs/html-embed/fake.html".to_string(),
        ".assets/files/u1/.hidden.html".to_string(),
        "file:///C:/outside.html".to_string(),
        "https://example.com/a.html".to_string(),
        r"\\server\share\report.html".to_string(),
        "//server/share/report.html".to_string(),
        r"\\?\C:\outside.html".to_string(),
        r"\\.\C:\outside.html".to_string(),
        "C:report.html".to_string(),
        ".assets/files/u1/report.html:ads".to_string(),
        ".assets/files/u1/NUL.html".to_string(),
        ".assets/files/u1/CON.htm".to_string(),
        "report.html".to_string(),
    ];
    for bad in &bad_inputs {
        assert!(html_embed_path_in(&lib, bad).is_none(), "MUST reject untrusted path: {bad}");
    }

    // Markdown export refuses to copy external or non-HTML embeds while exporting valid ones.
    let mut doc = Document::default();
    doc.blocks = vec![
        Block::new(BlockKind::HtmlEmbed(HtmlEmbed::new(outside_html.to_string_lossy().to_string(), "outside.html")), RichText::default()),
        Block::new(BlockKind::HtmlEmbed(HtmlEmbed::new(valid_html.to_string_lossy().to_string(), "report.html")), RichText::default()),
    ];
    let exp = markdown::export(&doc, &markdown::Options { assets: Some("out.assets"), library_dir: Some(&lib), ..Default::default() });
    assert_eq!(exp.missing, 1, "external embed must be rejected during export");
    assert_eq!(exp.files.len(), 1, "only valid library HTML attachment should be exported");
    assert!(exp.files[0].0.ends_with("report.html"));

    // Reparse point / symlink escape inside `.assets/files/` MUST be rejected.
    #[cfg(windows)]
    {
        let junction_dir = lib.join(".assets").join("files").join("escape_link");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction_dir)
            .arg(&base)
            .status();
        if status.is_ok_and(|s| s.success()) {
            assert!(
                html_embed_path_in(&lib, ".assets/files/escape_link/outside.html").is_none(),
                "Windows directory junction inside .assets MUST be rejected"
            );
            let _ = std::fs::remove_dir(&junction_dir);
        }
    }
    #[cfg(unix)]
    {
        let link_file = valid_dir.join("sym.html");
        if std::os::unix::fs::symlink(&outside_html, &link_file).is_ok() {
            assert!(html_embed_path_in(&lib, ".assets/files/u1/sym.html").is_none());
        }
    }

    // Filename sanitization rejects reserved names and enforces `.html`/`.htm`.
    assert!(sanitize_html_filename("CON").starts_with("embed_"));
    assert_eq!(sanitize_html_filename("../evil/chart"), "chart.html");

    // Linked source-directory HTML (`file://`) resolves via `html_embed_display_path_in`
    // while `html_embed_path_in` (managed boundary for portable/export) still rejects it.
    let outside_url = markdown::to_file_url(&outside_html).unwrap();
    assert!(html_embed_path_in(&lib, &outside_url).is_none());
    match fdl_core::store::html_embed_display_path_in(&lib, &outside_url) {
        Some(fdl_core::store::HtmlEmbedSource::Linked(p)) => {
            assert_eq!(p.canonicalize().unwrap(), outside_html.canonicalize().unwrap());
        }
        other => panic!("expected Linked external HTML source, got {other:?}"),
    }
    match fdl_core::store::html_embed_display_path_in(&lib, ".assets/files/u1/report.html") {
        Some(fdl_core::store::HtmlEmbedSource::Managed(_)) => {}
        other => panic!("expected Managed HTML source, got {other:?}"),
    }
    let bad_linked = [
        outside_html.to_string_lossy().to_string(),
        markdown::to_file_url(&outside_txt).unwrap(),
        format!("{outside_url}?x=1"),
        "file://server/share/report.html".to_string(),
        "file:////server/share/report.html".to_string(),
        "file:///C:/a/../outside.html".to_string(),
        "https://example.com/report.html".to_string(),
    ];
    for bad in &bad_linked {
        assert!(
            fdl_core::store::html_embed_display_path_in(&lib, bad).is_none(),
            "MUST reject invalid linked HTML src: {bad}"
        );
    }
    // Linked HTML in Markdown (including spaces and `#` in filename) keeps its `file://` URL across write/parse round-trip.
    let tricky_html = base.join("exp #1 report.html");
    std::fs::write(&tricky_html, "<html><body>ok</body></html>").unwrap();
    let tricky_url = markdown::to_file_url(&tricky_html).unwrap();
    let linked_doc = Document {
        blocks: vec![
            Block::new(
                BlockKind::HtmlEmbed(HtmlEmbed::new(outside_url.clone(), "outside.html")),
                RichText::default(),
            ),
            Block::new(
                BlockKind::HtmlEmbed(HtmlEmbed::new(tricky_url.clone(), "exp #1 report.html")),
                RichText::default(),
            ),
        ],
        ..Default::default()
    };
    let md_out = markdown::write_file_with(
        &linked_doc,
        "",
        &markdown::Options { dir: Some(&lib), library_dir: Some(&lib), ..Default::default() },
    )
    .text;
    assert!(md_out.contains(&outside_url) && md_out.contains(&tricky_url), "{md_out}");
    let reparsed = markdown::parse_file(&md_out, "t", None);
    assert!(matches!(&reparsed.blocks[0].kind, BlockKind::HtmlEmbed(h) if h.src == outside_url));
    assert!(matches!(&reparsed.blocks[1].kind, BlockKind::HtmlEmbed(h) if h.src == tricky_url));
    assert!(fdl_core::store::html_embed_display_path_in(&lib, &tricky_url).is_some());
    assert_eq!(sanitize_html_filename("report.htm"), "report.htm");

    // Header title does not duplicate selector.
    let mut h = HtmlEmbed::new(".assets/files/u1/report.html", "report.html");
    h.selector = Some("#fig-1c".into());
    assert_eq!(h.header_title(), "report.html");
    assert_eq!(h.display_label(), "report.html (#fig-1c)");

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn deeply_nested_and_oversized_html_fail_safely_without_stack_overflow() {
    use fdl_core::html_embed::{MAX_HTML_BYTES, inspect_html, prepare_picker_html};

    let deep_closed = format!("{}<p>x</p>{}", "<div>".repeat(4000), "</div>".repeat(4000));
    assert!(matches!(
        prepare_html(&deep_closed, &PrepareOptions { selector: None, allow_scripts: false, presentation_fit: false }),
        Err(PrepareError::NestingTooDeep(_))
    ));
    assert!(matches!(inspect_html(&deep_closed, Some("#x")), Err(PrepareError::NestingTooDeep(_))));
    assert!(matches!(prepare_picker_html(&deep_closed), Err(PrepareError::NestingTooDeep(_))));
    assert!(extract_candidates(&deep_closed).is_empty());

    let deep_unclosed = "<div>".repeat(5000);
    assert!(matches!(inspect_html(&deep_unclosed, None), Err(PrepareError::NestingTooDeep(_))));

    let huge = "a".repeat(MAX_HTML_BYTES + 16);
    assert!(matches!(
        prepare_html(&huge, &PrepareOptions::default()),
        Err(PrepareError::SourceTooLarge(_))
    ));
}

#[test]
fn slide_break_stays_top_level_across_insert_paste_drag_indent_and_markdown_roundtrip() {
    use fdl_core::editor::core::{DropPlace, Pos, Selection};

    let mut doc = Document::default();
    let quote_child = Block::text("Quoted line");
    let q_child_id = quote_child.id;
    let quote = Block::new(BlockKind::Quote, RichText::default()).with_children(vec![quote_child]);
    let list_child = Block::text("Nested bullet");
    let l_child_id = list_child.id;
    let list = Block::new(BlockKind::Bullet, RichText::plain("Parent bullet")).with_children(vec![list_child]);
    let para = Block::text("Top para");
    let para_id = para.id;
    doc.blocks = vec![quote, list, para];

    let mut core = Core::new(doc);

    // 1. Insert SlideBreak while caret is inside Quote -> lands at top level (never lost in Markdown!).
    core.sel = Selection::caret(Pos::new(q_child_id, 0));
    let sb1 = core.insert_block(Block::new(BlockKind::SlideBreak, RichText::default()));
    assert!(core.doc.blocks.iter().any(|b| b.id == sb1), "SlideBreak inserted in Quote must be top-level");

    // 2. Paste SlideBreak while caret is inside nested Bullet -> hoisted to top level.
    core.sel = Selection::caret(Pos::new(l_child_id, 0));
    core.paste_blocks(vec![Block::new(BlockKind::SlideBreak, RichText::default())]);
    let sb_count = core.doc.blocks.iter().filter(|b| matches!(b.kind, BlockKind::SlideBreak)).count();
    assert_eq!(sb_count, 2, "Pasted SlideBreak in nested list must be hoisted to top level");

    // 3. Cannot indent SlideBreak or drop it as FirstChild into Quote/List.
    core.sel = Selection::caret(Pos::new(sb1, 0));
    assert!(!core.can_indent(sb1));
    core.indent();
    assert!(core.doc.blocks.iter().any(|b| b.id == sb1), "SlideBreak must not indent");
    assert!(!core.move_blocks(&[sb1], l_child_id, DropPlace::FirstChild), "SlideBreak must not drop as FirstChild");

    // 4. Dragging SlideBreak onto a nested block retargets to top level instead of nesting.
    core.move_block(sb1, q_child_id, true);
    assert!(core.doc.blocks.iter().any(|b| b.id == sb1), "Dragged SlideBreak must remain top-level");

    // 5. Wrapping a selection containing SlideBreak into Quote keeps SlideBreak top-level.
    core.turn_into(&[para_id, sb1], BlockKind::Quote);
    assert!(core.doc.blocks.iter().any(|b| b.id == sb1), "Quote wrap must not nest SlideBreak");

    // 6. Markdown round-trip preserves every SlideBreak (zero silent drops!).
    let md = markdown::write_file(&core.doc, "", None);
    assert_eq!(md.matches("<!-- paw:slide -->").count(), 2, "Markdown must preserve both slide breaks:\n{md}");
    let back = markdown::parse_file(&md, "Test", None);
    assert_eq!(back.blocks.iter().filter(|b| matches!(b.kind, BlockKind::SlideBreak)).count(), 2);
}

#[test]
fn html_embed_width_height_and_multi_region_round_trip() {
    let mut r1 = HtmlEmbed::new(".assets/files/u1/report.html", "report.html");
    r1.selector = Some("#fig-1".into());
    r1.label = Some("Loss".into());
    r1.width = Some(520.);
    r1.height = Some(340.);

    let mut r2 = HtmlEmbed::new(".assets/files/u1/report.html", "report.html");
    r2.selector = Some("#table-2".into());
    r2.label = Some("Ablation".into());
    r2.width = Some(460.);
    r2.height = Some(300.);

    let doc = Document {
        title: RichText::plain("Multi-region"),
        icon: None,
        cover: None,
        blocks: vec![
            Block::new(BlockKind::HtmlEmbed(r1.clone()), RichText::default()),
            Block::new(BlockKind::HtmlEmbed(r2.clone()), RichText::default()),
        ],
    };

    let xml = docxml::serialize(&doc);
    let from_xml = docxml::parse(&xml).unwrap();
    assert_eq!(from_xml.blocks.len(), 2);
    assert_eq!(from_xml.blocks[0].kind, BlockKind::HtmlEmbed(r1.clone()));
    assert_eq!(from_xml.blocks[1].kind, BlockKind::HtmlEmbed(r2.clone()));

    let md = markdown::write_file(&doc, "", None);
    assert!(md.contains("width=\"520\" height=\"340\""), "{md}");
    assert!(md.contains("width=\"460\" height=\"300\""), "{md}");
    let from_md = markdown::parse_file(&md, "Multi-region", None);
    assert_eq!(from_md.blocks.len(), 2);
    assert_eq!(from_md.blocks[0].kind, BlockKind::HtmlEmbed(r1));
    assert_eq!(from_md.blocks[1].kind, BlockKind::HtmlEmbed(r2));
}

/// Optional local-only verification against an external HTML file supplied via `PAWMD_HTML_SAMPLE`.
#[test]
#[ignore]
fn verify_external_html_from_env() {
    let path = std::env::var("PAWMD_HTML_SAMPLE").expect("set PAWMD_HTML_SAMPLE");
    let raw = std::fs::read_to_string(&path).expect("read sample HTML");
    let cands = extract_candidates(&raw);
    assert!(!cands.is_empty(), "should extract semantic candidates");
    if let Ok(list) = std::env::var("PAWMD_HTML_EXPECT_MATCH") {
        for sel in list.split('|').filter(|s| !s.is_empty()) {
            let p0 = prepare_html(&raw, &PrepareOptions { selector: Some(sel), allow_scripts: false, presentation_fit: true })
                .unwrap_or_else(|e| panic!("selector {sel} failed: {e}"));
            assert!(p0.html.contains("data-paw-embed-target=\"1\""), "missing target marker for {sel}");
            assert!(p0.html.contains("script-src 'none'"), "no-script CSP missing for {sel}");
            let p1 = prepare_html(&raw, &PrepareOptions { selector: Some(sel), allow_scripts: true, presentation_fit: true })
                .unwrap_or_else(|e| panic!("selector {sel} with scripts failed: {e}"));
            assert!(p1.html.contains("connect-src 'none'"), "no-network CSP missing for {sel}");
            if let Ok(overlay_id) = std::env::var("PAWMD_HTML_EXPECT_OVERLAY") {
                assert!(
                    p0.html.contains(&format!("id=\"{overlay_id}\"")) && p0.html.contains("data-paw-embed-overlay=\"1\""),
                    "expected overlay {overlay_id} to be preserved for {sel}"
                );
            }
            if let Ok(hit_class) = std::env::var("PAWMD_HTML_EXPECT_HIT_COUNT")
                && let Some((cls, want_s)) = hit_class.split_once(':')
                && sel == std::env::var("PAWMD_HTML_HIT_SEL").unwrap_or_default()
            {
                let want: usize = want_s.parse().unwrap();
                let count = p0.html.matches(cls).count();
                assert!(count >= want, "expected at least {want} occurrences of {cls} for {sel}, got {count}");
            }
        }
    }
    if let Ok(miss) = std::env::var("PAWMD_HTML_EXPECT_MISS") {
        for sel in miss.split('|').filter(|s| !s.is_empty()) {
            let err = prepare_html(&raw, &PrepareOptions { selector: Some(sel), allow_scripts: false, presentation_fit: false }).unwrap_err();
            assert!(matches!(err, PrepareError::SelectorNotFound(_)), "expected SelectorNotFound for {sel}, got {err:?}");
        }
    }
}

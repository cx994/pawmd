use base64::{Engine as _, engine::general_purpose::STANDARD};
use fdl_core::{docxml, html_embed, portable::{self, Export}, store::{Store, html_embed_path_in, image_path_in}};
use fdl_core::model::{BlockKind, Document};
use std::{fs, path::PathBuf};

struct Library(PathBuf);
impl Library {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("pawmd-package-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join(".assets")).unwrap();
        Self(dir)
    }
}
impl Drop for Library {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn png() -> Vec<u8> {
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap()
}

const HTML: &str = r#"<figure id="a">first</figure><div id="b">second</div><script>alert('untrusted')</script>"#;

fn note(lib: &Library) -> Document {
    fs::write(lib.0.join(".assets/report.html"), HTML).unwrap();
    fs::write(lib.0.join(".assets/picture.png"), png()).unwrap();
    docxml::parse(r##"<title cover=".assets/picture.png">A &amp; B</title>
<p>&lt;/script&gt;&lt;script&gt;danger()&lt;/script&gt;</p>
<blockquote><img src=".assets/picture.png"/></blockquote>
<html-embed path=".assets/report.html" name="report.html" selector="#a" label="区域 A"/>
<slide-break/>
<html-embed path=".assets/report.html" name="report.html" selector="#b"/>
<html-embed path=".assets/report.html" name="report.html" selector="#a"/>"##).unwrap()
}

#[test]
fn offline_view_and_editable_copy_keep_selections_images_and_snapshots() {
    let from = Library::new();
    let to = Library::new();
    let package = to.0.join("demo.pawmd.html");
    let mut export = Export::collect(note(&from), &from.0).unwrap();
    assert_eq!(export.captures.len(), 2);
    for _ in 0..2 { export.add_preview(png()).unwrap(); }
    export.save(&package).unwrap();
    drop(from);
    let page = fs::read_to_string(&package).unwrap();
    assert_eq!(page.matches(&STANDARD.encode(HTML)).count(), 1);
    assert_eq!(page.matches("data:image/png;base64,").count(), 3);
    assert_eq!(page.matches("<figure><img data-media=").count(), 3);
    assert!(!page.contains("<script>danger()") && !page.contains("alert('untrusted')"));
    assert!(!page.contains(".assets/"));
    let mut store = Store::open_at(to.0.clone()).unwrap();
    let id = portable::import(&mut store, &package, None).unwrap();
    let doc = store.load(&id).unwrap();
    assert_eq!(doc.title.text, "A & B");
    let cover = image_path_in(&to.0, &doc.cover.as_ref().unwrap().src).unwrap();
    assert_eq!(fs::read(cover).unwrap(), png());
    assert!(matches!(doc.blocks[3].kind, BlockKind::SlideBreak));
    let BlockKind::HtmlEmbed(h) = &doc.blocks[2].kind else { panic!() };
    let path = html_embed_path_in(&to.0, &h.src).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), HTML);
    let fingerprint = html_embed::sha256_hex(HTML.as_bytes());
    let snapshot = |sel| portable::existing_snapshot(&path, &fingerprint, Some(sel));
    assert_ne!(snapshot("#a").unwrap(), snapshot("#b").unwrap());
    assert!(snapshot("#other").is_none());
    assert!(portable::existing_snapshot(&path, "different", Some("#a")).is_none());
    assert_eq!(Export::collect(doc, &to.0).unwrap().captures.len(), 2);
    let other = portable::import(&mut store, &package, None).unwrap();
    assert_ne!(id, other);
    assert_ne!(store.load(&other).unwrap().asset_sources(), store.load(&id).unwrap().asset_sources());
}

#[test]
fn reject_bad_references_and_incomplete_packages_before_writing() {
    let from = Library::new();
    let to = Library::new();
    let mut doc = note(&from);
    let package = from.0.join("test.pawmd.html");
    let mut export = Export::collect(doc.clone(), &from.0).unwrap();
    assert!(export.add_preview(b"fake image".to_vec()).is_err());
    assert!(export.save(&package).is_err());
    assert!(!package.exists());
    let mut export = Export::collect(doc.clone(), &from.0).unwrap();
    for _ in 0..2 { export.add_preview(png()).unwrap(); }
    export.save(&package).unwrap();
    let page = fs::read_to_string(&package).unwrap();
    let mut store = Store::open_at(to.0.clone()).unwrap();
    for invalid in [page.replace("html/0", "../escape.html"), page.replace("image/0", "file:///C:/x.png"),
        page.replace("pawmd-v1", "pawmd-v9"), page.replace("data:image/png", "data:text/html"), page[..page.len()-1].to_string()] {
        fs::write(&package, invalid).unwrap();
        assert!(portable::import(&mut store, &package, None).is_err());
    }
    assert!(store.list().is_empty());
    assert!(!to.0.join(".assets/files").exists());
    if let BlockKind::HtmlEmbed(h) = &mut doc.blocks[2].kind { h.selector = Some("#missing".into()); }
    assert!(Export::collect(doc.clone(), &from.0).is_err());
    doc.map_sources(|_| Some("../escape.html".into()));
    assert!(Export::collect(doc, &from.0).is_err());
}

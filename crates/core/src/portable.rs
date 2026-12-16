//! A .pawmd.html is an offline reader and an editable DocxXML payload in one file.
//! The reader only displays images. Imports never evaluate or parse the viewer as note content.
use crate::model::{BlockKind, Document};
use crate::store::{self, Store, is_reparse_or_symlink, read_bounded};
use crate::vfs::{self, PathExt as _};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MIB: usize = 1024 * 1024;
const MAX_PACKAGE: usize = 128 * MIB;
const MAX_DATA: usize = 80 * MIB;
const MAX_XML: usize = 8 * MIB;
const MAX_IMAGE: usize = 32 * MIB;
const MAX_VIEWS: usize = 128;
const START: &str = "<!doctype html>\n<!-- PawMD portable 1 -->\n";
const DATA: &str = "<script type=\"application/json\" id=\"pawmd-v1\">";
const END: &str = "</script>\n</body></html>\n";

pub fn is_package(path: &Path) -> bool {
    path.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.to_ascii_lowercase().ends_with(".pawmd.html"))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    xml: String,
    html: Vec<String>,
    // Indexed in first occurrence order: cover and images, then unique (HTML, selector) pairs.
    media: Vec<String>,
}

#[derive(Default)]
struct References {
    images: Vec<String>,
    html: Vec<String>,
    views: Vec<(String, String)>,
}

fn selector(s: Option<&str>) -> &str { s.unwrap_or_default().trim() }

fn references(doc: &Document) -> Result<References> {
    let mut r = References::default();
    if let Some(c) = &doc.cover { r.images.push(c.src.clone()); }
    let mut unsupported = doc.title.runs.iter().any(|r| r.marks.inline.as_ref().and_then(crate::model::Inline::file).is_some());
    doc.for_each_block(|b| {
        match &b.kind {
            BlockKind::Image { src, .. } if !r.images.contains(src) && r.images.len() <= 1024 => r.images.push(src.clone()),
            BlockKind::HtmlEmbed(h) if r.views.len() <= MAX_VIEWS => {
                if !r.html.contains(&h.src) { r.html.push(h.src.clone()); }
                let view = (h.src.clone(), selector(h.selector.as_deref()).to_string());
                if !r.views.contains(&view) { r.views.push(view); }
            }
            BlockKind::File(_) | BlockKind::DataTable(_) => unsupported = true,
            _ => {}
        }
        if b.text.runs.iter().any(|r| r.marks.inline.as_ref().and_then(crate::model::Inline::file).is_some()) { unsupported = true; }
    });
    ensure!(!unsupported, "文档包暂不支持文件附件或外部数据库");
    ensure!(r.images.len() <= 1024 && r.views.len() <= MAX_VIEWS, "文档图片或 HTML 选区过多");
    Ok(r)
}

pub struct Capture {
    pub path: PathBuf,
    pub bytes: Arc<[u8]>,
    pub fingerprint: String,
    pub selector: Option<String>,
}

pub struct Export {
    doc: Document,
    refs: References,
    pub captures: Vec<Capture>,
    html: Vec<Arc<[u8]>>,
    images: Vec<Vec<u8>>,
    size: usize,
}

fn image_type(bytes: &[u8]) -> Result<&'static str> {
    if let Some(m) = crate::data_images::image_mime(bytes) { return Ok(m); }
    let mut reader = quick_xml::Reader::from_reader(bytes);
    loop {
        use quick_xml::events::Event;
        match reader.read_event()? {
            Event::Decl(_) | Event::Comment(_) => continue,
            Event::Text(t) if t.as_ref().iter().all(u8::is_ascii_whitespace) => continue,
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"svg" => return Ok("image/svg+xml"),
            _ => bail!("不支持的图片格式"),
        }
    }
}

fn image_data(bytes: &[u8]) -> Result<String> {
    Ok(format!("data:{};base64,{}", image_type(bytes)?, STANDARD.encode(bytes)))
}

fn checked_png(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() >= 45 && bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") &&
        bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82"), "静态预览不是完整 PNG");
    for n in [16, 20] {
        ensure!((1..=4096).contains(&u32::from_be_bytes(bytes[n..n + 4].try_into()?)), "静态预览尺寸无效");
    }
    Ok(())
}

fn read_image(root: &Path, src: &str) -> Result<Vec<u8>> {
    if let Some(data) = src.strip_prefix("data:image/") {
        let (_, body) = data.split_once(";base64,").context("图片编码无效")?;
        ensure!(body.len() <= MAX_IMAGE * 4 / 3 + 4, "图片过大");
        return Ok(STANDARD.decode(body)?);
    }
    ensure!(!src.starts_with("//") && !src.starts_with("\\\\") && (!src.contains("://") || src.starts_with("file:///") && !src.starts_with("file:////")), "不打包远程图片");
    let path = store::export_path_in(root, src).context("图片缺失或位于笔记库外，请先将图片导入笔记库")?;
    read_bounded(&path, MAX_IMAGE as u64)
}

impl Export {
    /// Freeze the note and every source before asynchronous rendering starts.
    pub fn collect(mut doc: Document, root: &Path) -> Result<Self> {
        let refs = references(&doc)?;
        let mut paths = HashMap::new();
        let mut images = vec![];
        let mut size = 0;
        for (i, src) in refs.images.iter().enumerate() {
            let bytes = read_image(root, src)?;
            image_type(&bytes)?;
            size += bytes.len();
            ensure!(size <= MAX_DATA, "文档附件超过 80 MiB");
            images.push(bytes);
            paths.insert(src.clone(), format!("image/{i}"));
        }
        let mut html: Vec<Arc<[u8]>> = vec![];
        let mut sources = HashMap::new();
        for (i, src) in refs.html.iter().enumerate() {
            let path = store::html_embed_path_in(root, src).context("HTML 附件缺失或不在当前笔记库")?;
            let bytes = read_bounded(&path, store::HTML_EMBED_MAX_BYTES)?;
            size += bytes.len();
            ensure!(size <= MAX_DATA, "文档附件超过 80 MiB");
            let raw = std::str::from_utf8(&bytes).context("HTML 需要 UTF-8 编码")?;
            ensure!(!raw.trim().is_empty(), "空的 HTML 附件");
            sources.insert(src.clone(), (path, crate::html_embed::sha256_hex(&bytes), i));
            html.push(bytes.into());
            ensure!(paths.insert(src.clone(), format!("html/{i}")).is_none(), "HTML 与图片路径冲突");
        }
        let mut captures = Vec::new();
        for (src, sel) in &refs.views {
            let (path, fingerprint, index) = &sources[src];
            let bytes = html[*index].clone();
            let selector = (!sel.is_empty()).then(|| sel.clone());
            crate::html_embed::check_selector(std::str::from_utf8(&bytes)?, selector.as_deref())
                .map_err(|_| anyhow::anyhow!("HTML 选区无效或未找到 {sel}"))?;
            captures.push(Capture { path: path.clone(), bytes, fingerprint: fingerprint.clone(), selector });
        }
        doc.map_sources(|s| paths.get(s).cloned());
        let refs = references(&doc)?;
        Ok(Self { doc, refs, html, images, captures, size })
    }

    pub fn add_preview(&mut self, png: Vec<u8>) -> Result<()> {
        checked_png(&png)?;
        self.size += png.len();
        ensure!(self.size <= MAX_DATA, "含静态预览的附件超过 80 MiB");
        self.images.push(png);
        Ok(())
    }

    pub fn save(self, path: &Path) -> Result<()> {
        let refs = &self.refs;
        ensure!(self.images.len() == refs.images.len() + refs.views.len(), "缺少静态预览");
        let xml = crate::docxml::serialize(&self.doc);
        check_xml(&xml)?;
        let payload = Payload {
            xml, html: self.html.iter().map(|b| STANDARD.encode(b)).collect(),
            media: self.images.iter().map(|bytes| image_data(bytes)).collect::<Result<_>>()?,
        };
        let body = crate::clip_html::portable_blocks(&self.doc.blocks, &|b| match &b.kind {
            BlockKind::HtmlEmbed(h) => refs.images.len() + refs.views.iter().position(|(src, sel)|
                src == &h.src && sel == selector(h.selector.as_deref())).unwrap(),
            BlockKind::Image { src, .. } => refs.images.iter().position(|s| s == src).unwrap(),
            _ => unreachable!(),
        });
        let title = crate::docxml::esc_attr(&crate::model::display_title(&self.doc.title.text));
        let cover = if self.doc.cover.is_some() { "<img class=\"cover\" data-media=\"0\" alt=\"\">" } else { "" };
        // Only the fixed image loader can run. No attachment or note text becomes executable markup.
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let head = include_str!("portable_view.html").replace("@nonce@", &nonce).replace("@title@", &title);
        let json = serde_json::to_string(&payload)?.replace('<', "\\u003c");
        let page = format!("{START}{head}<main>{cover}<h1>{title}</h1>{body}</main>\n{DATA}{json}{END}");
        ensure!(page.len() <= MAX_PACKAGE, "文档包超过 128 MiB");
        store::write_atomic(path, page.as_bytes())
    }
}

// Imported snapshots are scoped to their attachment directory and immutable content + selector.
// They never become live renderer cache entries or grant script permission.
fn snapshot(path: &Path, fingerprint: &str, sel: Option<&str>) -> PathBuf {
    let key = crate::html_embed::sha256_hex(format!("{fingerprint}\n{}", selector(sel)).as_bytes());
    path.with_extension(format!("{key}.png"))
}

pub fn existing_snapshot(path: &Path, fingerprint: &str, sel: Option<&str>) -> Option<PathBuf> {
    let p = snapshot(path, fingerprint, sel);
    (p.fs_is_file() && !is_reparse_or_symlink(&p)).then_some(p)
}

fn check_xml(xml: &str) -> Result<()> {
    ensure!(xml.len() <= MAX_XML && xml.starts_with("<title"), "文档正文无效或超过 8 MiB");
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut depth = 0usize;
    loop {
        use quick_xml::events::Event;
        match reader.read_event()? {
            Event::Start(_) => { depth += 1; ensure!(depth <= 96, "文档嵌套层级过深"); }
            Event::End(_) => depth = depth.checked_sub(1).context("文档结构无效")?,
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(depth == 0, "文档结构不完整");
    Ok(())
}

fn unpack(page: &str) -> Result<(Document, Vec<(String, Vec<u8>)>, HashMap<String, String>)> {
    ensure!(page.starts_with(START), "非 PawMD 文档包或版本不支持");
    let json = page.strip_suffix(END).and_then(|p| p.rsplit_once(DATA)).context("文档包不完整")?.1;
    let payload: Payload = serde_json::from_str(json)?;
    check_xml(&payload.xml)?;
    let doc = crate::docxml::parse(&payload.xml)?;
    let refs = references(&doc)?;
    ensure!(refs.html.len() == payload.html.len() && refs.images.len() + refs.views.len() == payload.media.len(), "文档包附件不完整");
    let mut files = vec![];
    let mut names = HashMap::new();
    let mut fingerprints = HashMap::new();
    let mut size = 0;
    for (i, (src, data)) in refs.html.iter().zip(&payload.html).enumerate() {
        ensure!(*src == format!("html/{i}") && data.len() <= (store::HTML_EMBED_MAX_BYTES as usize).div_ceil(3) * 4, "HTML 引用无效");
        let bytes = STANDARD.decode(data)?;
        ensure!(bytes.len() <= store::HTML_EMBED_MAX_BYTES as usize && !std::str::from_utf8(&bytes)?.trim().is_empty(), "HTML 无效");
        size += bytes.len();
        ensure!(size <= MAX_DATA, "文档附件过大");
        let name = format!("page-{i}.html");
        names.insert(src.clone(), name.clone());
        fingerprints.insert(src.clone(), crate::html_embed::sha256_hex(&bytes));
        files.push((name, bytes));
    }
    for (i, data) in payload.media.iter().enumerate() {
        let (prefix, body) = data.split_once(";base64,").context("无效的图片")?;
        ensure!(body.len() <= MAX_IMAGE.div_ceil(3) * 4, "图片过大");
        let bytes = STANDARD.decode(body)?;
        size += bytes.len();
        ensure!(bytes.len() <= MAX_IMAGE && size <= MAX_DATA, "文档附件过大");
        let mime = image_type(&bytes)?;
        ensure!(prefix == format!("data:{mime}"), "图片格式无效");
        let name = if let Some(src) = refs.images.get(i) {
            ensure!(*src == format!("image/{i}"), "图片引用无效");
            let ext = match mime { "image/svg+xml" => "svg", "image/jpeg" => "jpg", _ => &mime[6..] };
            let name = format!("image-{i}.{ext}");
            names.insert(src.clone(), name.clone());
            name
        } else {
            checked_png(&bytes)?;
            let (src, sel) = &refs.views[i - refs.images.len()];
            snapshot(Path::new(&names[src]), &fingerprints[src], Some(sel)).to_string_lossy().into_owned()
        };
        files.push((name, bytes));
    }
    Ok((doc, files, names))
}

/// Always import a new document. Only generated names are ever used on disk.
pub fn import(store: &mut Store, path: &Path, parent: Option<&str>) -> Result<String> {
    let bytes = read_bounded(path, MAX_PACKAGE as u64)?;
    let (mut doc, files, names) = unpack(std::str::from_utf8(&bytes)?)?;
    if files.is_empty() { return store.create_from_in(&doc, parent); }
    let root = store.top_dir();
    let assets = Store::assets_in(root);
    let base = assets.join("files");
    for d in [&assets, &base] {
        if !d.fs_exists() { vfs::create_dir_all(d)?; }
        ensure!(!is_reparse_or_symlink(d) && d.fs_canonicalize()?.starts_with(root.fs_canonicalize()?), "附件目录不可用");
    }
    let folder = base.join(uuid::Uuid::new_v4().to_string());
    let rel = folder.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
    doc.map_sources(|src| names.get(src).map(|name| format!("{rel}/{name}")));
    vfs::create_dir(&folder)?;
    let result = (|| {
        for (name, bytes) in files {
            use std::io::Write;
            vfs::OpenOptions::new().write(true).create_new(true).open(folder.join(name))?.write_all(&bytes)?;
        }
        store.create_from_in(&doc, parent)
    })();
    if result.is_err() { let _ = vfs::remove_dir_all(&folder); }
    result
}

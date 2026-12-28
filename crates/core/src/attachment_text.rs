//! Bounded, safe-Rust offline text/table/slide/page extraction for attached
//! documents (`.docx`, `.xlsx`, `.pptx`, `.odt`, `.ods`, `.odp`, `.csv`, `.tsv`,
//! `.pdf`, and plain text / source code). Zero extra crate dependencies and
//! wasm32-safe (`crate::vfs` for all file I/O).

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::Path;

use anyhow::{Result, bail};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

pub const DEFAULT_MAX_CHARS: usize = 40_000;
pub const MAX_EXTRACT_CHARS: usize = 550_000;

const MAX_TEXT_READ_BYTES: usize = 512 * 1024;
const MAX_ARCHIVE_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 5_000;
const MAX_ZIP_EXTRACTED_PARTS: usize = 320;
const MAX_ZIP_PART_BYTES: usize = 5 * 1024 * 1024;
const MAX_ZIP_TOTAL_UNCOMPRESSED: usize = 10 * 1024 * 1024;
const MAX_XML_EVENTS: usize = 180_000;
const MAX_CELLS: usize = 15_000;
const MAX_PDF_STREAM_BYTES: usize = 4 * 1024 * 1024;
const MAX_PDF_TOTAL_DECOMPRESSED: usize = 16 * 1024 * 1024;
const DEFAULT_PDF_MAX_PAGES: usize = 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractOptions {
    pub max_chars: usize,
    pub page_range: Option<(usize, usize)>,
    pub sheet: Option<String>,
    pub max_rows: usize,
    pub max_cols: usize,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            max_chars: DEFAULT_MAX_CHARS,
            page_range: None,
            sheet: None,
            max_rows: 1_200,
            max_cols: 60,
        }
    }
}

impl ExtractOptions {
    /// Compact snippet options for inline UI preview cards.
    pub fn preview_snippet() -> Self {
        Self {
            max_chars: 2_400,
            page_range: Some((1, 2)),
            sheet: None,
            max_rows: 18,
            max_cols: 8,
        }
    }

    fn effective_max_chars(&self) -> usize {
        if self.max_chars == 0 { MAX_EXTRACT_CHARS } else { self.max_chars.min(MAX_EXTRACT_CHARS) }
    }

    fn effective_max_rows(&self) -> usize { self.max_rows.clamp(1, 5_000) }
    fn effective_max_cols(&self) -> usize { self.max_cols.clamp(1, 256) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedAttachment {
    pub kind: &'static str,
    pub encoding: Option<&'static str>,
    pub text: String,
    pub truncated: bool,
    pub total_units: Option<usize>,
    pub notice: Option<String>,
}

fn ext_of(name_or_ext: &str) -> String {
    let trimmed = name_or_ext.trim();
    if let Some(ext) = Path::new(trimmed).extension().and_then(|s| s.to_str()) {
        return ext.to_ascii_lowercase();
    }
    trimmed.trim_start_matches('.').to_ascii_lowercase()
}

pub fn kind_for_ext(ext: &str) -> Option<&'static str> {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "docx" => Some("docx"),
        "xlsx" => Some("xlsx"),
        "pptx" => Some("pptx"),
        "odt" => Some("odt"),
        "ods" => Some("ods"),
        "odp" => Some("odp"),
        "csv" => Some("csv"),
        "tsv" => Some("tsv"),
        "pdf" => Some("pdf"),
        "txt" | "md" | "markdown" | "json" | "jsonl" | "log" | "yaml" | "yml" | "toml" | "ini"
        | "cfg" | "conf" | "xml" | "html" | "htm" | "svg" | "srt" | "vtt" | "sql" | "rs" | "py"
        | "js" | "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "go" | "java" | "c" | "cc" | "cpp"
        | "cxx" | "h" | "hpp" | "cs" | "swift" | "kt" | "kts" | "rb" | "php" | "sh" | "bash"
        | "zsh" | "bat" | "cmd" | "ps1" | "tex" | "bib" | "css" | "scss" | "less" | "diff"
        | "patch" | "env" | "gitignore" | "cmake" | "r" | "lua" | "zig" => Some("text"),
        _ => None,
    }
}

pub fn supports_ext(ext: &str) -> bool { kind_for_ext(ext).is_some() }

pub fn supports_path(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(supports_ext)
}

pub fn extract_path(path: &Path, opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default();
    let kind = kind_for_ext(ext).ok_or_else(|| anyhow::anyhow!("unsupported attachment format: .{ext}"))?;
    let meta = crate::vfs::metadata(path)?;
    if !meta.is_file() {
        bail!("attachment path is not a file: {}", path.display());
    }
    let bytes = if matches!(kind, "text" | "csv" | "tsv") {
        let mut f = crate::vfs::File::open(path)?;
        let mut buf = Vec::with_capacity((meta.len() as usize).min(MAX_TEXT_READ_BYTES + 1));
        f.by_ref().take((MAX_TEXT_READ_BYTES + 1) as u64).read_to_end(&mut buf)?;
        buf
    } else {
        if meta.len() > MAX_ARCHIVE_FILE_BYTES {
            bail!("attachment exceeds maximum supported size ({} MiB)", MAX_ARCHIVE_FILE_BYTES >> 20);
        }
        crate::vfs::read(path)?
    };
    extract_bytes(ext, &bytes, opts)
}

pub fn extract_bytes(name_or_ext: &str, bytes: &[u8], opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let ext = ext_of(name_or_ext);
    let kind = kind_for_ext(&ext).ok_or_else(|| anyhow::anyhow!("unsupported attachment format: {name_or_ext}"))?;
    let mut res = match kind {
        "docx" => extract_docx(bytes, opts)?,
        "xlsx" => extract_xlsx(bytes, opts)?,
        "pptx" => extract_pptx(bytes, opts)?,
        "odt" => extract_odt(bytes, opts)?,
        "ods" => extract_ods(bytes, opts)?,
        "odp" => extract_odp(bytes, opts)?,
        "csv" => extract_csv(bytes, opts, false)?,
        "tsv" => extract_csv(bytes, opts, true)?,
        "pdf" => extract_pdf(bytes, opts)?,
        "text" => extract_plain_text(bytes, opts)?,
        _ => unreachable!(),
    };
    let (text, truncated) = clip_chars(res.text, opts.effective_max_chars(), res.truncated);
    res.text = text;
    res.truncated = truncated;
    Ok(res)
}

fn clip_chars(mut text: String, max_chars: usize, mut truncated: bool) -> (String, bool) {
    if let Some((idx, _)) = text.char_indices().nth(max_chars) {
        text.truncate(idx);
        truncated = true;
    }
    (text, truncated)
}

// ---- Bounded Safe ZIP Reader (Store 0 + Deflate 8 via miniz_oxide)

struct ZipEntry {
    name: String,
    method: u16,
    compressed_size: usize,
    uncompressed_size: usize,
    local_offset: usize,
}

struct SafeZip<'a> {
    data: &'a [u8],
    entries: Vec<ZipEntry>,
    extracted_parts: usize,
    total_uncompressed: usize,
}

fn u16_le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

impl<'a> SafeZip<'a> {
    fn open(data: &'a [u8]) -> Result<Self> {
        if data.len() < 22 {
            bail!("not a valid ZIP archive");
        }
        let low = data.len().saturating_sub(22 + 65_535);
        let eocd = (low..=data.len() - 22)
            .rev()
            .find(|&i| {
                if data[i..i + 4] != [0x50, 0x4b, 0x05, 0x06] {
                    return false;
                }
                let comment_len = u16_le(data, i + 20).unwrap_or(u16::MAX) as usize;
                i + 22 + comment_len == data.len()
            })
            .or_else(|| (low..=data.len() - 22).rev().find(|&i| data[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]))
            .ok_or_else(|| anyhow::anyhow!("missing ZIP end-of-central-directory record"))?;

        let count = u16_le(data, eocd + 10).ok_or_else(|| anyhow::anyhow!("corrupt ZIP EOCD"))? as usize;
        let cd_offset = u32_le(data, eocd + 16).ok_or_else(|| anyhow::anyhow!("corrupt ZIP EOCD"))? as usize;
        if count == 0xffff || cd_offset == 0xffff_ffff {
            bail!("Zip64 archives are not supported");
        }
        if count > MAX_ZIP_ENTRIES {
            bail!("ZIP archive exceeds entry limit ({MAX_ZIP_ENTRIES})");
        }
        let mut at = cd_offset;
        let mut entries = Vec::with_capacity(count.min(256));
        for _ in 0..count {
            let head = data.get(at..at + 46).ok_or_else(|| anyhow::anyhow!("truncated ZIP central directory"))?;
            if head[..4] != [0x50, 0x4b, 0x01, 0x02] {
                bail!("corrupt ZIP central directory signature");
            }
            let flags = u16_le(head, 8).unwrap_or(0);
            let method = u16_le(head, 10).unwrap_or(0);
            let compressed = u32_le(head, 20).unwrap_or(0) as usize;
            let uncompressed = u32_le(head, 24).unwrap_or(0) as usize;
            let name_len = u16_le(head, 28).unwrap_or(0) as usize;
            let extra_len = u16_le(head, 30).unwrap_or(0) as usize;
            let comment_len = u16_le(head, 32).unwrap_or(0) as usize;
            let local_offset = u32_le(head, 42).unwrap_or(0) as usize;
            let raw_name = data.get(at + 46..at + 46 + name_len).ok_or_else(|| anyhow::anyhow!("truncated ZIP entry name"))?;
            at = at
                .checked_add(46)
                .and_then(|v| v.checked_add(name_len))
                .and_then(|v| v.checked_add(extra_len))
                .and_then(|v| v.checked_add(comment_len))
                .ok_or_else(|| anyhow::anyhow!("ZIP central directory offset overflow"))?;
            if flags & 1 != 0 {
                bail!("encrypted ZIP archive is not supported");
            }
            if compressed == 0xffff_ffff || uncompressed == 0xffff_ffff || local_offset == 0xffff_ffff {
                bail!("Zip64 entry is not supported");
            }
            let name = String::from_utf8_lossy(raw_name).replace('\\', "/").trim_start_matches('/').to_string();
            if name.is_empty() || name.ends_with('/') || name.split('/').any(|seg| seg == "..") {
                continue;
            }
            entries.push(ZipEntry { name, method, compressed_size: compressed, uncompressed_size: uncompressed, local_offset });
        }
        Ok(Self { data, entries, extracted_parts: 0, total_uncompressed: 0 })
    }

    fn list_names(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.name.clone()).collect()
    }

    fn read_part(&mut self, target: &str) -> Result<Option<Vec<u8>>> {
        let want = target.trim_start_matches('/');
        let idx = self
            .entries
            .iter()
            .position(|e| e.name == want)
            .or_else(|| self.entries.iter().position(|e| e.name.eq_ignore_ascii_case(want)));
        let Some(idx) = idx else { return Ok(None) };
        if self.extracted_parts >= MAX_ZIP_EXTRACTED_PARTS {
            bail!("ZIP archive exceeds extracted part limit ({MAX_ZIP_EXTRACTED_PARTS})");
        }
        let e = &self.entries[idx];
        if e.compressed_size > MAX_ZIP_PART_BYTES || e.uncompressed_size > MAX_ZIP_PART_BYTES {
            bail!("ZIP entry {:?} exceeds single-part limit ({} MiB)", e.name, MAX_ZIP_PART_BYTES >> 20);
        }
        if self.total_uncompressed.saturating_add(e.uncompressed_size) > MAX_ZIP_TOTAL_UNCOMPRESSED {
            bail!("ZIP archive exceeds total decompressed size limit ({} MiB)", MAX_ZIP_TOTAL_UNCOMPRESSED >> 20);
        }
        let lh = self.data.get(e.local_offset..e.local_offset + 30).ok_or_else(|| anyhow::anyhow!("truncated ZIP local header"))?;
        if lh[..4] != [0x50, 0x4b, 0x03, 0x04] {
            bail!("corrupt ZIP local header signature");
        }
        let lh_name_len = u16_le(lh, 26).unwrap_or(0) as usize;
        let lh_extra_len = u16_le(lh, 28).unwrap_or(0) as usize;
        let start = e
            .local_offset
            .checked_add(30)
            .and_then(|v| v.checked_add(lh_name_len))
            .and_then(|v| v.checked_add(lh_extra_len))
            .ok_or_else(|| anyhow::anyhow!("ZIP local header overflow"))?;
        let end = start.checked_add(e.compressed_size).ok_or_else(|| anyhow::anyhow!("ZIP payload range overflow"))?;
        let payload = self.data.get(start..end).ok_or_else(|| anyhow::anyhow!("truncated ZIP entry payload"))?;

        let limit = MAX_ZIP_PART_BYTES.min(MAX_ZIP_TOTAL_UNCOMPRESSED.saturating_sub(self.total_uncompressed));
        let out = match e.method {
            0 => {
                if e.compressed_size != e.uncompressed_size {
                    bail!("stored ZIP entry {:?} has mismatched compressed/uncompressed sizes", e.name);
                }
                if payload.len() > limit {
                    bail!("ZIP entry {:?} exceeds decompression budget", e.name);
                }
                payload.to_vec()
            }
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(payload, limit)
                .map_err(|err| anyhow::anyhow!("failed to inflate ZIP entry {:?} (possible zip bomb): {err:?}", e.name))?,
            m => bail!("unsupported ZIP compression method {m}"),
        };
        if out.len() > MAX_ZIP_PART_BYTES || self.total_uncompressed.saturating_add(out.len()) > MAX_ZIP_TOTAL_UNCOMPRESSED {
            bail!("ZIP entry {:?} exceeded decompression budget", e.name);
        }
        self.extracted_parts += 1;
        self.total_uncompressed += out.len();
        Ok(Some(out))
    }
}

// ---- XML safety & shared helpers

struct XmlBudget {
    events: usize,
}

impl XmlBudget {
    fn new() -> Self { Self { events: 0 } }
    fn tick(&mut self) -> Result<()> {
        self.events += 1;
        if self.events > MAX_XML_EVENTS {
            bail!("XML event limit exceeded ({MAX_XML_EVENTS})");
        }
        Ok(())
    }
}

fn contains_ascii_icase(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

fn check_xml_safety(bytes: &[u8]) -> Result<()> {
    for forbidden in [b"<!doctype".as_slice(), b"<!entity".as_slice(), b"<?xml-stylesheet".as_slice()] {
        if contains_ascii_icase(bytes, forbidden) {
            bail!("XML contains disallowed DOCTYPE, ENTITY, or xml-stylesheet declaration");
        }
    }
    Ok(())
}

fn local_name(raw: &[u8]) -> &[u8] {
    raw.rsplit(|&b| b == b':').next().unwrap_or(raw)
}

fn attr_val(e: &BytesStart<'_>, wanted_local: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == wanted_local {
            return attr.unescape_value().ok().map(|v| v.into_owned());
        }
    }
    None
}

fn parse_rels(bytes: &[u8], base_dir: &str, budget: &mut XmlBudget) -> Result<HashMap<String, String>> {
    check_xml_safety(bytes)?;
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut map = HashMap::new();
    loop {
        budget.tick()?;
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) | Event::Empty(e) if local_name(e.name().as_ref()) == b"Relationship" => {
                let mode = attr_val(&e, b"TargetMode").unwrap_or_default();
                if mode.eq_ignore_ascii_case("External") {
                    continue;
                }
                if let (Some(id), Some(target)) = (attr_val(&e, b"Id"), attr_val(&e, b"Target"))
                    && let Some(resolved) = resolve_zip_rel(base_dir, &target)
                {
                    map.insert(id, resolved);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(map)
}

fn resolve_zip_rel(base_dir: &str, target: &str) -> Option<String> {
    let t = target.trim().replace('\\', "/");
    if t.is_empty() || t.contains("://") {
        return None;
    }
    let joined = if let Some(abs) = t.strip_prefix('/') {
        abs.to_string()
    } else if base_dir.is_empty() {
        t
    } else {
        format!("{}/{t}", base_dir.trim_end_matches('/'))
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn escape_md_cell(s: &str) -> String {
    let flat = s.replace("\r\n", " ").replace(['\n', '\r'], " ");
    flat.trim().replace('|', "\\|")
}

fn format_md_table(rows: &[Vec<String>]) -> String {
    let mut end = rows.len();
    while end > 0 && rows[end - 1].iter().all(|c| c.trim().is_empty()) {
        end -= 1;
    }
    let rows = &rows[..end];
    if rows.is_empty() {
        return String::new();
    }
    let mut cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    while cols > 1 && rows.iter().all(|r| r.get(cols - 1).is_none_or(|c| c.trim().is_empty())) {
        cols -= 1;
    }
    if cols == 0 {
        return String::new();
    }
    let mut out = String::new();
    let emit_row = |out: &mut String, row: &[String]| {
        out.push('|');
        for c in 0..cols {
            out.push(' ');
            if let Some(cell) = row.get(c) {
                out.push_str(&escape_md_cell(cell));
            }
            out.push_str(" |");
        }
        out.push('\n');
    };
    emit_row(&mut out, &rows[0]);
    out.push('|');
    for _ in 0..cols {
        out.push_str(" --- |");
    }
    out.push('\n');
    for row in &rows[1..] {
        emit_row(&mut out, row);
    }
    out.trim_end().to_string()
}

// ---- DOCX

fn docx_heading_level(val: &str) -> Option<usize> {
    let low = val.trim().to_ascii_lowercase();
    let num = low
        .strip_prefix("heading")
        .map(str::trim)
        .or_else(|| low.strip_prefix("标题").map(str::trim))
        .unwrap_or(low.as_str());
    num.parse::<usize>().ok().filter(|&n| (1..=6).contains(&n))
}

fn extract_docx(bytes: &[u8], opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let mut zip = SafeZip::open(bytes)?;
    let xml = zip
        .read_part("word/document.xml")?
        .ok_or_else(|| anyhow::anyhow!("missing word/document.xml in .docx archive"))?;
    check_xml_safety(&xml)?;

    let mut budget = XmlBudget::new();
    let mut reader = Reader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let max_rows = opts.effective_max_rows();
    let max_cols = opts.effective_max_cols();

    let mut blocks: Vec<String> = Vec::new();
    let mut tbl_depth: usize = 0;
    let mut del_depth: usize = 0;
    let mut in_p = false;
    let mut in_t = false;
    let mut in_tc = false;
    let mut p_heading: Option<usize> = None;
    let mut p_buf = String::new();
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cell_paras: Vec<String> = Vec::new();
    let mut total_cells: usize = 0;
    let mut truncated = false;

    loop {
        budget.tick()?;
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => match local_name(e.name().as_ref()) {
                b"del" => del_depth += 1,
                b"tbl" => {
                    if tbl_depth == 0 {
                        table_rows.clear();
                    }
                    tbl_depth += 1;
                }
                b"tr" if tbl_depth == 1 => cur_row.clear(),
                b"tc" if tbl_depth == 1 => {
                    in_tc = true;
                    cell_paras.clear();
                }
                b"p" if del_depth == 0 => {
                    in_p = true;
                    p_heading = None;
                    p_buf.clear();
                }
                b"pStyle" if in_p && del_depth == 0 => {
                    if let Some(v) = attr_val(&e, b"val") {
                        p_heading = docx_heading_level(&v);
                    }
                }
                b"t" if in_p && del_depth == 0 => in_t = true,
                _ => {}
            },
            Event::Empty(e) => match local_name(e.name().as_ref()) {
                b"pStyle" if in_p && del_depth == 0 => {
                    if let Some(v) = attr_val(&e, b"val") {
                        p_heading = docx_heading_level(&v);
                    }
                }
                b"tab" if in_p && del_depth == 0 => p_buf.push('\t'),
                b"br" | b"cr" if in_p && del_depth == 0 => p_buf.push('\n'),
                _ => {}
            },
            Event::Text(t) if in_t && del_depth == 0 => {
                p_buf.push_str(&t.unescape()?);
            }
            Event::CData(c) if in_t && del_depth == 0 => {
                p_buf.push_str(&String::from_utf8_lossy(c.as_ref()));
            }
            Event::End(e) => match local_name(e.name().as_ref()) {
                b"del" => del_depth = del_depth.saturating_sub(1),
                b"t" => in_t = false,
                b"p" if in_p => {
                    in_p = false;
                    in_t = false;
                    let text = p_buf.trim();
                    if in_tc {
                        if !text.is_empty() {
                            cell_paras.push(text.to_string());
                        }
                    } else if !text.is_empty() {
                        if let Some(lvl) = p_heading {
                            blocks.push(format!("{} {text}", "#".repeat(lvl)));
                        } else {
                            blocks.push(text.to_string());
                        }
                    }
                }
                b"tc" if tbl_depth == 1 => {
                    in_tc = false;
                    if cur_row.len() < max_cols && total_cells < MAX_CELLS {
                        cur_row.push(cell_paras.join(" "));
                        total_cells += 1;
                    } else {
                        truncated = true;
                    }
                }
                b"tr" if tbl_depth == 1 => {
                    if table_rows.len() < max_rows {
                        table_rows.push(std::mem::take(&mut cur_row));
                    } else {
                        truncated = true;
                    }
                }
                b"tbl" => {
                    tbl_depth = tbl_depth.saturating_sub(1);
                    if tbl_depth == 0 {
                        let md = format_md_table(&table_rows);
                        if !md.is_empty() {
                            blocks.push(md);
                        }
                        table_rows.clear();
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    Ok(ExtractedAttachment {
        kind: "docx",
        encoding: Some("utf-8"),
        text: blocks.join("\n\n"),
        truncated,
        total_units: None,
        notice: None,
    })
}

// ---- XLSX

fn col_index_from_ref(cell_ref: &str) -> Option<usize> {
    let mut col: usize = 0;
    let mut seen = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            seen = true;
            col = col.checked_mul(26)?.checked_add((b.to_ascii_uppercase() - b'A') as usize + 1)?;
        } else {
            break;
        }
    }
    seen.then(|| col - 1)
}

fn parse_xlsx_shared_strings(bytes: &[u8], budget: &mut XmlBudget) -> Result<Vec<String>> {
    check_xml_safety(bytes)?;
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut strings = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut rph_depth: usize = 0;
    let mut cur = String::new();
    loop {
        budget.tick()?;
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => match local_name(e.name().as_ref()) {
                b"si" => {
                    in_si = true;
                    cur.clear();
                }
                b"rPh" if in_si => rph_depth += 1,
                b"t" if in_si && rph_depth == 0 => in_t = true,
                _ => {}
            },
            Event::Empty(e) if local_name(e.name().as_ref()) == b"si" => strings.push(String::new()),
            Event::Text(t) if in_t && rph_depth == 0 => cur.push_str(&t.unescape()?),
            Event::CData(c) if in_t && rph_depth == 0 => cur.push_str(&String::from_utf8_lossy(c.as_ref())),
            Event::End(e) => match local_name(e.name().as_ref()) {
                b"rPh" => rph_depth = rph_depth.saturating_sub(1),
                b"t" => in_t = false,
                b"si" if in_si => {
                    in_si = false;
                    in_t = false;
                    strings.push(std::mem::take(&mut cur));
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(strings)
}

fn extract_xlsx(bytes: &[u8], opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let mut zip = SafeZip::open(bytes)?;
    let mut budget = XmlBudget::new();

    let rels = match zip.read_part("xl/_rels/workbook.xml.rels")? {
        Some(b) => parse_rels(&b, "xl", &mut budget)?,
        None => HashMap::new(),
    };

    let wb_xml = zip
        .read_part("xl/workbook.xml")?
        .ok_or_else(|| anyhow::anyhow!("missing xl/workbook.xml in .xlsx archive"))?;
    check_xml_safety(&wb_xml)?;

    let mut sheets: Vec<(String, String)> = Vec::new();
    {
        let mut reader = Reader::from_reader(wb_xml.as_slice());
        let mut buf = Vec::new();
        let mut idx = 0usize;
        loop {
            budget.tick()?;
            match reader.read_event_into(&mut buf)? {
                Event::Start(e) | Event::Empty(e) if local_name(e.name().as_ref()) == b"sheet" => {
                    idx += 1;
                    let state = attr_val(&e, b"state").unwrap_or_default();
                    if state.eq_ignore_ascii_case("hidden") || state.eq_ignore_ascii_case("veryHidden") {
                        continue;
                    }
                    let name = attr_val(&e, b"name").unwrap_or_else(|| format!("Sheet{idx}"));
                    let rid = attr_val(&e, b"id");
                    let target = rid
                        .as_deref()
                        .and_then(|r| rels.get(r).cloned())
                        .or_else(|| (rid.is_none()).then(|| format!("xl/worksheets/sheet{idx}.xml")));
                    if let Some(target) = target {
                        sheets.push((name, target));
                    }
                }
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
    }

    let total_sheets = sheets.len();
    let selected: Vec<(String, String)> = if let Some(want) = opts.sheet.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let by_num = want.parse::<usize>().ok().filter(|&n| n >= 1 && n <= sheets.len());
        let matched: Vec<_> = sheets
            .iter()
            .enumerate()
            .filter(|(i, (name, _))| name.eq_ignore_ascii_case(want) || by_num == Some(i + 1))
            .map(|(_, s)| s.clone())
            .collect();
        if matched.is_empty() {
            let avail = sheets.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
            bail!("sheet {want:?} not found (available: {avail})");
        }
        matched
    } else {
        sheets
    };

    let shared = match zip.read_part("xl/sharedStrings.xml")? {
        Some(b) => parse_xlsx_shared_strings(&b, &mut budget)?,
        None => Vec::new(),
    };

    let max_rows = opts.effective_max_rows();
    let max_cols = opts.effective_max_cols();
    let mut total_cells: usize = 0;
    let mut truncated = false;
    let mut sections: Vec<String> = Vec::new();

    for (sheet_name, part_path) in selected {
        let Some(xml) = zip.read_part(&part_path)? else { continue };
        check_xml_safety(&xml)?;
        let mut reader = Reader::from_reader(xml.as_slice());
        let mut buf = Vec::new();

        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut in_row = false;
        let mut skip_row = false;
        let mut cur_row: Vec<String> = Vec::new();
        let mut next_col: usize = 0;

        let mut in_cell = false;
        let mut cell_col: usize = 0;
        let mut cell_type = String::new();
        let mut in_v = false;
        let mut has_v = false;
        let mut v_buf = String::new();
        let mut has_f = false;
        let mut in_is = false;
        let mut is_rph_depth: usize = 0;
        let mut in_is_t = false;
        let mut is_buf = String::new();

        loop {
            budget.tick()?;
            match reader.read_event_into(&mut buf)? {
                Event::Start(e) => match local_name(e.name().as_ref()) {
                    b"row" => {
                        let hidden = attr_val(&e, b"hidden").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                        if hidden {
                            in_row = true;
                            skip_row = true;
                        } else if rows.len() >= max_rows {
                            truncated = true;
                            break;
                        } else {
                            in_row = true;
                            skip_row = false;
                            cur_row.clear();
                            next_col = 0;
                        }
                    }
                    b"c" if in_row && !skip_row => {
                        in_cell = true;
                        cell_col = attr_val(&e, b"r").as_deref().and_then(col_index_from_ref).unwrap_or(next_col);
                        next_col = cell_col + 1;
                        cell_type = attr_val(&e, b"t").unwrap_or_default();
                        in_v = false;
                        has_v = false;
                        v_buf.clear();
                        has_f = false;
                        in_is = false;
                        is_rph_depth = 0;
                        in_is_t = false;
                        is_buf.clear();
                    }
                    b"v" if in_cell => {
                        in_v = true;
                        has_v = true;
                    }
                    b"f" if in_cell => has_f = true,
                    b"is" if in_cell => in_is = true,
                    b"rPh" if in_is => is_rph_depth += 1,
                    b"t" if in_is && is_rph_depth == 0 => in_is_t = true,
                    _ => {}
                },
                Event::Empty(e) => match local_name(e.name().as_ref()) {
                    b"f" if in_cell => has_f = true,
                    b"v" if in_cell => has_v = true,
                    _ => {}
                },
                Event::Text(t) => {
                    if in_v {
                        v_buf.push_str(&t.unescape()?);
                    } else if in_is_t && is_rph_depth == 0 {
                        is_buf.push_str(&t.unescape()?);
                    }
                }
                Event::CData(c) => {
                    if in_v {
                        v_buf.push_str(&String::from_utf8_lossy(c.as_ref()));
                    } else if in_is_t && is_rph_depth == 0 {
                        is_buf.push_str(&String::from_utf8_lossy(c.as_ref()));
                    }
                }
                Event::End(e) => match local_name(e.name().as_ref()) {
                    b"v" => in_v = false,
                    b"rPh" if in_is => is_rph_depth = is_rph_depth.saturating_sub(1),
                    b"t" if in_is => in_is_t = false,
                    b"is" => {
                        in_is = false;
                        in_is_t = false;
                    }
                    b"c" if in_cell => {
                        in_cell = false;
                        if cell_col >= max_cols {
                            truncated = true;
                        } else if total_cells >= MAX_CELLS {
                            truncated = true;
                            break;
                        } else {
                            let val = match cell_type.as_str() {
                                "s" => v_buf.trim().parse::<usize>().ok().and_then(|i| shared.get(i)).cloned().unwrap_or_default(),
                                "inlineStr" => std::mem::take(&mut is_buf),
                                "b" => if v_buf.trim() == "1" || v_buf.trim().eq_ignore_ascii_case("true") { "TRUE".into() } else { "FALSE".into() },
                                _ if has_v => std::mem::take(&mut v_buf),
                                _ if has_f => "[formula]".into(),
                                _ => String::new(),
                            };
                            if cur_row.len() <= cell_col {
                                cur_row.resize(cell_col + 1, String::new());
                            }
                            cur_row[cell_col] = val;
                            total_cells += 1;
                        }
                    }
                    b"row" if in_row => {
                        in_row = false;
                        if !skip_row && cur_row.iter().any(|c| !c.trim().is_empty()) {
                            rows.push(std::mem::take(&mut cur_row));
                        }
                        skip_row = false;
                    }
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }

        let table = format_md_table(&rows);
        if table.is_empty() {
            sections.push(format!("## {sheet_name}\n\n(empty)"));
        } else {
            sections.push(format!("## {sheet_name}\n\n{table}"));
        }
        if total_cells >= MAX_CELLS {
            truncated = true;
            break;
        }
    }

    Ok(ExtractedAttachment {
        kind: "xlsx",
        encoding: Some("utf-8"),
        text: sections.join("\n\n"),
        truncated,
        total_units: Some(total_sheets),
        notice: None,
    })
}

// ---- PPTX

fn numeric_slide_key(name: &str) -> (usize, &str) {
    let base = name.rsplit('/').next().unwrap_or(name);
    let digits: String = base.chars().filter(char::is_ascii_digit).collect();
    (digits.parse::<usize>().unwrap_or(usize::MAX), name)
}

fn extract_pptx(bytes: &[u8], opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let mut zip = SafeZip::open(bytes)?;
    let mut budget = XmlBudget::new();

    let rels = match zip.read_part("ppt/_rels/presentation.xml.rels")? {
        Some(b) => parse_rels(&b, "ppt", &mut budget)?,
        None => HashMap::new(),
    };

    let mut slide_paths: Vec<String> = Vec::new();
    if let Some(pres) = zip.read_part("ppt/presentation.xml")? {
        check_xml_safety(&pres)?;
        let mut reader = Reader::from_reader(pres.as_slice());
        let mut buf = Vec::new();
        loop {
            budget.tick()?;
            match reader.read_event_into(&mut buf)? {
                Event::Start(e) | Event::Empty(e) if local_name(e.name().as_ref()) == b"sldId" => {
                    if let Some(rid) = attr_val(&e, b"id")
                        && let Some(target) = rels.get(&rid)
                    {
                        slide_paths.push(target.clone());
                    }
                }
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
    }
    if slide_paths.is_empty() {
        let mut found: Vec<String> = zip
            .list_names()
            .into_iter()
            .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
            .collect();
        found.sort_by(|a, b| numeric_slide_key(a).cmp(&numeric_slide_key(b)));
        slide_paths = found;
    }

    let mut visible_slides: Vec<Vec<String>> = Vec::new();
    for path in slide_paths {
        let Some(xml) = zip.read_part(&path)? else { continue };
        check_xml_safety(&xml)?;
        let mut reader = Reader::from_reader(xml.as_slice());
        let mut buf = Vec::new();
        let mut hidden = false;
        let mut in_p = false;
        let mut in_t = false;
        let mut p_buf = String::new();
        let mut lines: Vec<String> = Vec::new();
        loop {
            budget.tick()?;
            match reader.read_event_into(&mut buf)? {
                Event::Start(e) => match local_name(e.name().as_ref()) {
                    b"sld" => {
                        if attr_val(&e, b"show").is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("false")) {
                            hidden = true;
                            break;
                        }
                    }
                    b"p" => {
                        in_p = true;
                        p_buf.clear();
                    }
                    b"t" if in_p => in_t = true,
                    _ => {}
                },
                Event::Empty(e) => match local_name(e.name().as_ref()) {
                    b"br" if in_p => p_buf.push('\n'),
                    b"tab" if in_p => p_buf.push('\t'),
                    _ => {}
                },
                Event::Text(t) if in_t => p_buf.push_str(&t.unescape()?),
                Event::CData(c) if in_t => p_buf.push_str(&String::from_utf8_lossy(c.as_ref())),
                Event::End(e) => match local_name(e.name().as_ref()) {
                    b"t" => in_t = false,
                    b"p" if in_p => {
                        in_p = false;
                        in_t = false;
                        let s = p_buf.trim();
                        if !s.is_empty() {
                            lines.push(s.to_string());
                        }
                    }
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        if !hidden {
            visible_slides.push(lines);
        }
    }

    let total_slides = visible_slides.len();
    let (start, end) = opts.page_range.map_or((1, total_slides.max(1)), |(a, b)| (a.max(1), b.max(a.max(1))));
    let mut out = Vec::new();
    for (i, lines) in visible_slides.into_iter().enumerate() {
        let num = i + 1;
        if num < start || num > end {
            continue;
        }
        if !lines.is_empty() {
            out.push(format!("## Slide {num}\n{}", lines.join("\n")));
        }
    }

    Ok(ExtractedAttachment {
        kind: "pptx",
        encoding: Some("utf-8"),
        text: out.join("\n\n"),
        truncated: false,
        total_units: Some(total_slides),
        notice: None,
    })
}

// ---- ODF (.odt / .ods / .odp)

fn extract_odt(bytes: &[u8], opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let mut zip = SafeZip::open(bytes)?;
    let xml = zip
        .read_part("content.xml")?
        .ok_or_else(|| anyhow::anyhow!("missing content.xml in .odt archive"))?;
    check_xml_safety(&xml)?;

    let mut budget = XmlBudget::new();
    let mut reader = Reader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let max_rows = opts.effective_max_rows();
    let max_cols = opts.effective_max_cols();

    let mut in_text_body = false;
    let mut tbl_depth: usize = 0;
    let mut in_cell = false;
    let mut in_para = false;
    let mut heading_lvl: Option<usize> = None;
    let mut p_buf = String::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cell_paras: Vec<String> = Vec::new();
    let mut total_cells: usize = 0;
    let mut truncated = false;

    loop {
        budget.tick()?;
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => {
                let raw = e.name();
                let loc = local_name(raw.as_ref());
                match loc {
                    b"text" if raw.as_ref().starts_with(b"office:") => in_text_body = true,
                    b"table" if in_text_body => {
                        if tbl_depth == 0 {
                            table_rows.clear();
                        }
                        tbl_depth += 1;
                    }
                    b"table-row" if in_text_body && tbl_depth == 1 => cur_row.clear(),
                    b"table-cell" if in_text_body && tbl_depth == 1 => {
                        in_cell = true;
                        cell_paras.clear();
                    }
                    b"h" if in_text_body => {
                        in_para = true;
                        heading_lvl = Some(attr_val(&e, b"outline-level").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 6));
                        p_buf.clear();
                    }
                    b"p" if in_text_body => {
                        in_para = true;
                        heading_lvl = None;
                        p_buf.clear();
                    }
                    _ => {}
                }
            }
            Event::Empty(e) if in_para => match local_name(e.name().as_ref()) {
                b"s" => {
                    let c = attr_val(&e, b"c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(64);
                    for _ in 0..c {
                        p_buf.push(' ');
                    }
                }
                b"tab" => p_buf.push('\t'),
                b"line-break" => p_buf.push('\n'),
                _ => {}
            },
            Event::Text(t) if in_para => p_buf.push_str(&t.unescape()?),
            Event::CData(c) if in_para => p_buf.push_str(&String::from_utf8_lossy(c.as_ref())),
            Event::End(e) => {
                let raw = e.name();
                let loc = local_name(raw.as_ref());
                match loc {
                    b"text" if raw.as_ref().starts_with(b"office:") => in_text_body = false,
                    b"h" | b"p" if in_para => {
                        in_para = false;
                        let s = p_buf.trim();
                        if in_cell {
                            if !s.is_empty() {
                                cell_paras.push(s.to_string());
                            }
                        } else if !s.is_empty() {
                            if let Some(lvl) = heading_lvl {
                                blocks.push(format!("{} {s}", "#".repeat(lvl)));
                            } else {
                                blocks.push(s.to_string());
                            }
                        }
                    }
                    b"table-cell" if tbl_depth == 1 => {
                        in_cell = false;
                        if cur_row.len() < max_cols && total_cells < MAX_CELLS {
                            cur_row.push(cell_paras.join(" "));
                            total_cells += 1;
                        } else {
                            truncated = true;
                        }
                    }
                    b"table-row" if tbl_depth == 1 => {
                        if table_rows.len() < max_rows {
                            table_rows.push(std::mem::take(&mut cur_row));
                        } else {
                            truncated = true;
                        }
                    }
                    b"table" if in_text_body => {
                        tbl_depth = tbl_depth.saturating_sub(1);
                        if tbl_depth == 0 {
                            let md = format_md_table(&table_rows);
                            if !md.is_empty() {
                                blocks.push(md);
                            }
                            table_rows.clear();
                        }
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    Ok(ExtractedAttachment {
        kind: "odt",
        encoding: Some("utf-8"),
        text: blocks.join("\n\n"),
        truncated,
        total_units: None,
        notice: None,
    })
}

fn extract_ods(bytes: &[u8], opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let mut zip = SafeZip::open(bytes)?;
    let xml = zip
        .read_part("content.xml")?
        .ok_or_else(|| anyhow::anyhow!("missing content.xml in .ods archive"))?;
    check_xml_safety(&xml)?;

    let mut budget = XmlBudget::new();
    let mut reader = Reader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let max_rows = opts.effective_max_rows();
    let max_cols = opts.effective_max_cols();

    let mut sheets: Vec<(String, Vec<Vec<String>>)> = Vec::new();
    let mut in_table = false;
    let mut table_name = String::new();
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut in_row = false;
    let mut row_repeat: usize = 1;
    let mut cur_row: Vec<String> = Vec::new();
    let mut in_cell = false;
    let mut cell_repeat: usize = 1;
    let mut cell_fallback: Option<String> = None;
    let mut cell_paras: Vec<String> = Vec::new();
    let mut in_p = false;
    let mut p_buf = String::new();
    let mut total_cells: usize = 0;
    let mut truncated = false;

    let push_cell = |cur_row: &mut Vec<String>, val: String, repeat: usize, total_cells: &mut usize, truncated: &mut bool| {
        if val.is_empty() {
            // Delay expanding empty trailing cells only up to max_cols; trimmed at row end if trailing.
            let take = repeat.min(max_cols.saturating_sub(cur_row.len()));
            for _ in 0..take {
                cur_row.push(String::new());
            }
            return;
        }
        for _ in 0..repeat {
            if cur_row.len() >= max_cols || *total_cells >= MAX_CELLS {
                *truncated = true;
                break;
            }
            cur_row.push(val.clone());
            *total_cells += 1;
        }
    };

    loop {
        budget.tick()?;
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => match local_name(e.name().as_ref()) {
                b"table" => {
                    in_table = true;
                    table_name = attr_val(&e, b"name").unwrap_or_else(|| format!("Sheet{}", sheets.len() + 1));
                    table_rows.clear();
                }
                b"table-row" if in_table => {
                    in_row = true;
                    row_repeat = attr_val(&e, b"number-rows-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
                    cur_row.clear();
                }
                b"table-cell" | b"covered-table-cell" if in_row => {
                    in_cell = true;
                    cell_repeat = attr_val(&e, b"number-columns-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
                    cell_fallback = attr_val(&e, b"string-value").or_else(|| attr_val(&e, b"value"));
                    cell_paras.clear();
                }
                b"p" if in_cell => {
                    in_p = true;
                    p_buf.clear();
                }
                _ => {}
            },
            Event::Empty(e) => match local_name(e.name().as_ref()) {
                b"table-cell" | b"covered-table-cell" if in_row => {
                    let rep = attr_val(&e, b"number-columns-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
                    let val = attr_val(&e, b"string-value").or_else(|| attr_val(&e, b"value")).unwrap_or_default();
                    push_cell(&mut cur_row, val, rep, &mut total_cells, &mut truncated);
                }
                b"s" if in_p => {
                    let c = attr_val(&e, b"c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(64);
                    for _ in 0..c {
                        p_buf.push(' ');
                    }
                }
                b"tab" if in_p => p_buf.push('\t'),
                b"line-break" if in_p => p_buf.push('\n'),
                _ => {}
            },
            Event::Text(t) if in_p => p_buf.push_str(&t.unescape()?),
            Event::CData(c) if in_p => p_buf.push_str(&String::from_utf8_lossy(c.as_ref())),
            Event::End(e) => match local_name(e.name().as_ref()) {
                b"p" if in_p => {
                    in_p = false;
                    let s = p_buf.trim();
                    if !s.is_empty() {
                        cell_paras.push(s.to_string());
                    }
                }
                b"table-cell" | b"covered-table-cell" if in_cell => {
                    in_cell = false;
                    let val = if !cell_paras.is_empty() {
                        cell_paras.join(" ")
                    } else {
                        cell_fallback.take().unwrap_or_default()
                    };
                    push_cell(&mut cur_row, val, cell_repeat, &mut total_cells, &mut truncated);
                }
                b"table-row" if in_row => {
                    in_row = false;
                    while cur_row.last().is_some_and(|c| c.trim().is_empty()) {
                        cur_row.pop();
                    }
                    if !cur_row.is_empty() {
                        let copies = row_repeat.min(max_rows.saturating_sub(table_rows.len()));
                        if copies < row_repeat {
                            truncated = true;
                        }
                        for _ in 0..copies {
                            if total_cells >= MAX_CELLS {
                                truncated = true;
                                break;
                            }
                            table_rows.push(cur_row.clone());
                        }
                    }
                }
                b"table" if in_table => {
                    in_table = false;
                    sheets.push((std::mem::take(&mut table_name), std::mem::take(&mut table_rows)));
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    let total_sheets = sheets.len();
    let selected: Vec<(String, Vec<Vec<String>>)> = if let Some(want) = opts.sheet.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let by_num = want.parse::<usize>().ok().filter(|&n| n >= 1 && n <= sheets.len());
        let matched: Vec<_> = sheets
            .iter()
            .enumerate()
            .filter(|(i, (name, _))| name.eq_ignore_ascii_case(want) || by_num == Some(i + 1))
            .map(|(_, s)| s.clone())
            .collect();
        if matched.is_empty() {
            let avail = sheets.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
            bail!("sheet {want:?} not found (available: {avail})");
        }
        matched
    } else {
        sheets
    };

    let sections: Vec<String> = selected
        .into_iter()
        .map(|(name, rows)| {
            let md = format_md_table(&rows);
            if md.is_empty() { format!("## {name}\n\n(empty)") } else { format!("## {name}\n\n{md}") }
        })
        .collect();

    Ok(ExtractedAttachment {
        kind: "ods",
        encoding: Some("utf-8"),
        text: sections.join("\n\n"),
        truncated,
        total_units: Some(total_sheets),
        notice: None,
    })
}

fn extract_odp(bytes: &[u8], opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let mut zip = SafeZip::open(bytes)?;
    let xml = zip
        .read_part("content.xml")?
        .ok_or_else(|| anyhow::anyhow!("missing content.xml in .odp archive"))?;
    check_xml_safety(&xml)?;

    let mut budget = XmlBudget::new();
    let mut reader = Reader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let mut slides: Vec<Vec<String>> = Vec::new();
    let mut in_page = false;
    let mut cur_lines: Vec<String> = Vec::new();
    let mut in_p = false;
    let mut p_buf = String::new();

    loop {
        budget.tick()?;
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => match local_name(e.name().as_ref()) {
                b"page" => {
                    in_page = true;
                    cur_lines.clear();
                }
                b"p" | b"h" if in_page => {
                    in_p = true;
                    p_buf.clear();
                }
                _ => {}
            },
            Event::Empty(e) if in_p => match local_name(e.name().as_ref()) {
                b"s" => {
                    let c = attr_val(&e, b"c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(64);
                    for _ in 0..c {
                        p_buf.push(' ');
                    }
                }
                b"tab" => p_buf.push('\t'),
                b"line-break" => p_buf.push('\n'),
                _ => {}
            },
            Event::Text(t) if in_p => p_buf.push_str(&t.unescape()?),
            Event::CData(c) if in_p => p_buf.push_str(&String::from_utf8_lossy(c.as_ref())),
            Event::End(e) => match local_name(e.name().as_ref()) {
                b"p" | b"h" if in_p => {
                    in_p = false;
                    let s = p_buf.trim();
                    if !s.is_empty() {
                        cur_lines.push(s.to_string());
                    }
                }
                b"page" if in_page => {
                    in_page = false;
                    slides.push(std::mem::take(&mut cur_lines));
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    let total_slides = slides.len();
    let (start, end) = opts.page_range.map_or((1, total_slides.max(1)), |(a, b)| (a.max(1), b.max(a.max(1))));
    let mut out = Vec::new();
    for (i, lines) in slides.into_iter().enumerate() {
        let num = i + 1;
        if num < start || num > end {
            continue;
        }
        if !lines.is_empty() {
            out.push(format!("## Slide {num}\n{}", lines.join("\n")));
        }
    }

    Ok(ExtractedAttachment {
        kind: "odp",
        encoding: Some("utf-8"),
        text: out.join("\n\n"),
        truncated: false,
        total_units: Some(total_slides),
        notice: None,
    })
}

// ---- Plain Text & CSV / TSV

fn decode_text_bytes(bytes: &[u8]) -> Result<(String, &'static str, bool)> {
    let byte_truncated = bytes.len() > MAX_TEXT_READ_BYTES;
    let slice = &bytes[..bytes.len().min(MAX_TEXT_READ_BYTES)];

    let (raw, encoding) = if slice.starts_with(&[0xFF, 0xFE]) {
        let body = &slice[2..];
        let units = body.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c));
        let decoded: String = char::decode_utf16(units).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        (decoded, "utf-16le")
    } else if slice.starts_with(&[0xFE, 0xFF]) {
        let body = &slice[2..];
        let units = body.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c));
        let decoded: String = char::decode_utf16(units).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        (decoded, "utf-16be")
    } else {
        let body = slice.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(slice);
        match std::str::from_utf8(body) {
            Ok(s) => (s.to_string(), "utf-8"),
            Err(e) if byte_truncated && e.error_len().is_none() => (String::from_utf8_lossy(&body[..e.valid_up_to()]).into_owned(), "utf-8"),
            Err(_) => bail!("file is not valid UTF-8 text"),
        }
    };

    let cleaned = raw.trim_end_matches('\0');
    if cleaned.contains('\0') {
        bail!("binary content detected (interior NUL byte)");
    }
    let normalized = cleaned.replace("\r\n", "\n").replace('\r', "\n");
    Ok((normalized, encoding, byte_truncated))
}

fn extract_plain_text(bytes: &[u8], _opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let (text, encoding, truncated) = decode_text_bytes(bytes)?;
    Ok(ExtractedAttachment {
        kind: "text",
        encoding: Some(encoding),
        text,
        truncated,
        total_units: None,
        notice: None,
    })
}

fn extract_csv(bytes: &[u8], opts: &ExtractOptions, is_tsv: bool) -> Result<ExtractedAttachment> {
    let (decoded, encoding, mut truncated) = decode_text_bytes(bytes)?;
    let mut delim = if is_tsv { '\t' } else { ',' };
    let mut src = decoded.as_str();
    if !is_tsv
        && let Some((first, rest)) = src.split_once('\n')
        && first.len() == 5
        && first[..4].eq_ignore_ascii_case("sep=")
        && let Some(ch) = first[4..].chars().next()
    {
        delim = ch;
        src = rest;
    }

    let max_rows = opts.effective_max_rows();
    let max_cols = opts.effective_max_cols();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut total_cells: usize = 0;

    let mut chars = src.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        if ch == '"' && field.is_empty() {
            in_quotes = true;
        } else if ch == delim {
            if cur_row.len() < max_cols && total_cells < MAX_CELLS {
                cur_row.push(std::mem::take(&mut field));
                total_cells += 1;
            } else {
                field.clear();
                truncated = true;
            }
        } else if ch == '\n' {
            if cur_row.len() < max_cols && total_cells < MAX_CELLS {
                cur_row.push(std::mem::take(&mut field));
                total_cells += 1;
            } else {
                field.clear();
                truncated = true;
            }
            if cur_row.iter().any(|c| !c.trim().is_empty()) {
                if rows.len() < max_rows {
                    rows.push(std::mem::take(&mut cur_row));
                } else {
                    truncated = true;
                    break;
                }
            } else {
                cur_row.clear();
            }
            if total_cells >= MAX_CELLS {
                truncated = true;
                break;
            }
        } else {
            field.push(ch);
        }
    }
    if !field.is_empty() || !cur_row.is_empty() {
        if cur_row.len() < max_cols && total_cells < MAX_CELLS {
            cur_row.push(field);
        } else {
            truncated = true;
        }
        if cur_row.iter().any(|c| !c.trim().is_empty()) {
            if rows.len() < max_rows {
                rows.push(cur_row);
            } else {
                truncated = true;
            }
        }
    }

    Ok(ExtractedAttachment {
        kind: if is_tsv { "tsv" } else { "csv" },
        encoding: Some(encoding),
        text: format_md_table(&rows),
        truncated,
        total_units: None,
        notice: None,
    })
}

// ---- Pure-Rust Bounded PDF Text-Layer Extractor

#[derive(Clone)]
struct PdfObj {
    dict: Vec<u8>,
    stream: Option<Vec<u8>>,
}

#[derive(Default)]
struct FontCMap {
    map_2byte: HashMap<u16, String>,
    map_1byte: HashMap<u8, String>,
    has_2byte: bool,
}

fn is_pdf_ws(b: u8) -> bool { matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0C | 0x00) }

fn is_pdf_delim(b: u8) -> bool {
    is_pdf_ws(b) || matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn pdf_has_encrypt_entry(bytes: &[u8]) -> bool {
    let mut i = 0;
    let n = bytes.len();
    let mut paren_depth: usize = 0;
    while i < n {
        let b = bytes[i];
        if paren_depth > 0 {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'(' {
                paren_depth += 1;
            } else if b == b')' {
                paren_depth -= 1;
            }
            i += 1;
            continue;
        }
        if b == b'%' {
            while i < n && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            paren_depth = 1;
            i += 1;
            continue;
        }
        if b == b'/' && bytes[i..].starts_with(b"/Encrypt") {
            let after = i + 8;
            if after >= n || is_pdf_delim(bytes[after]) {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn find_bytes(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from + needle.len() > haystack.len() {
        return None;
    }
    haystack[from..].windows(needle.len()).position(|w| w == needle).map(|p| from + p)
}

fn skip_pdf_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if is_pdf_ws(bytes[i]) {
            i += 1;
        } else if bytes[i] == b'%' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
        } else {
            break;
        }
    }
    i
}

fn find_dict_value<'a>(dict: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let mut i = 0;
    let mut depth: usize = 0;
    let mut paren: usize = 0;
    while i < dict.len() {
        let b = dict[i];
        if paren > 0 {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'(' { paren += 1; } else if b == b')' { paren -= 1; }
            i += 1;
            continue;
        }
        if b == b'(' {
            paren = 1;
            i += 1;
            continue;
        }
        if b == b'%' {
            while i < dict.len() && dict[i] != b'\n' && dict[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if i + 1 < dict.len() && dict[i] == b'<' && dict[i + 1] == b'<' {
            depth += 1;
            i += 2;
            continue;
        }
        if i + 1 < dict.len() && dict[i] == b'>' && dict[i + 1] == b'>' {
            depth = depth.saturating_sub(1);
            i += 2;
            continue;
        }
        if depth <= 1 && b == b'/' && dict[i..].starts_with(key) {
            let after = i + key.len();
            if after >= dict.len() || is_pdf_delim(dict[after]) {
                let start = skip_pdf_ws_and_comments(dict, after);
                return Some(&dict[start..]);
            }
        }
        i += 1;
    }
    None
}

fn parse_leading_int(slice: &[u8]) -> Option<(i64, usize)> {
    let start = skip_pdf_ws_and_comments(slice, 0);
    let mut i = start;
    if i < slice.len() && matches!(slice[i], b'+' | b'-') {
        i += 1;
    }
    let digits = i;
    while i < slice.len() && slice[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits {
        return None;
    }
    let v = std::str::from_utf8(&slice[start..i]).ok()?.parse::<i64>().ok()?;
    Some((v, i))
}

fn parse_indirect_ref(slice: &[u8]) -> Option<u32> {
    let (num, p1) = parse_leading_int(slice)?;
    let (gen_n, p2) = parse_leading_int(&slice[p1..])?;
    if num <= 0 || gen_n < 0 {
        return None;
    }
    let p3 = skip_pdf_ws_and_comments(slice, p1 + p2);
    if p3 < slice.len() && slice[p3] == b'R' && (p3 + 1 >= slice.len() || is_pdf_delim(slice[p3 + 1])) {
        Some(num as u32)
    } else {
        None
    }
}

fn parse_name_token(slice: &[u8]) -> Option<(&[u8], usize)> {
    let start = skip_pdf_ws_and_comments(slice, 0);
    if start >= slice.len() || slice[start] != b'/' {
        return None;
    }
    let mut i = start + 1;
    while i < slice.len() && !is_pdf_delim(slice[i]) {
        i += 1;
    }
    Some((&slice[start + 1..i], i))
}

fn extract_balanced<'a>(slice: &'a [u8], open: &[u8], close: &[u8]) -> Option<&'a [u8]> {
    let start = skip_pdf_ws_and_comments(slice, 0);
    if !slice[start..].starts_with(open) {
        return None;
    }
    let mut i = start;
    let mut depth: usize = 0;
    let mut paren: usize = 0;
    while i < slice.len() {
        if paren > 0 {
            if slice[i] == b'\\' {
                i += 2;
                continue;
            }
            if slice[i] == b'(' { paren += 1; } else if slice[i] == b')' { paren -= 1; }
            i += 1;
            continue;
        }
        if slice[i] == b'(' {
            paren = 1;
            i += 1;
            continue;
        }
        if slice[i..].starts_with(open) {
            depth += 1;
            i += open.len();
            continue;
        }
        if slice[i..].starts_with(close) {
            depth -= 1;
            i += close.len();
            if depth == 0 {
                return Some(&slice[start..i]);
            }
            continue;
        }
        i += 1;
    }
    None
}

fn parse_refs_in_array(arr: &[u8]) -> Vec<u32> {
    let mut refs = Vec::new();
    let mut i = 0;
    while i < arr.len() {
        if arr[i].is_ascii_digit()
            && let Some(r) = parse_indirect_ref(&arr[i..])
        {
            refs.push(r);
            while i < arr.len() && arr[i] != b'R' {
                i += 1;
            }
            i += 1;
            continue;
        }
        i += 1;
    }
    refs
}

fn parse_direct_length(dict: &[u8]) -> Option<usize> {
    let val = find_dict_value(dict, b"/Length")?;
    if parse_indirect_ref(val).is_some() {
        return None;
    }
    let (n, _) = parse_leading_int(val)?;
    (n >= 0).then_some(n as usize)
}

fn parse_pdf_objects(bytes: &[u8], decomp_total: &mut usize) -> HashMap<u32, PdfObj> {
    let mut objects: HashMap<u32, PdfObj> = HashMap::new();
    let mut i = 0;
    let n = bytes.len();

    while i < n {
        // Look for `N G obj` at token boundaries.
        if bytes[i].is_ascii_digit()
            && (i == 0 || is_pdf_delim(bytes[i - 1]))
            && let Some((obj_num, p1)) = parse_leading_int(&bytes[i..])
            && obj_num > 0
            && let Some((gen_num, p2)) = parse_leading_int(&bytes[i + p1..])
            && gen_num >= 0
        {
            let after_gen = skip_pdf_ws_and_comments(bytes, i + p1 + p2);
            if bytes[after_gen..].starts_with(b"obj")
                && (after_gen + 3 >= n || is_pdf_delim(bytes[after_gen + 3]))
            {
                let body_start = skip_pdf_ws_and_comments(bytes, after_gen + 3);
                // Locate dict or value, and optional stream.
                let dict_end = if bytes[body_start..].starts_with(b"<<") {
                    extract_balanced(&bytes[body_start..], b"<<", b">>").map(|d| body_start + d.len())
                } else {
                    None
                };
                if let Some(dend) = dict_end {
                    let dict_slice = &bytes[body_start..dend];
                    let after_dict = skip_pdf_ws_and_comments(bytes, dend);
                    if bytes[after_dict..].starts_with(b"stream") {
                        let mut s_start = after_dict + 6;
                        if s_start < n && bytes[s_start] == b'\r' {
                            s_start += 1;
                        }
                        if s_start < n && bytes[s_start] == b'\n' {
                            s_start += 1;
                        }
                        let s_end = parse_direct_length(dict_slice)
                            .and_then(|len| s_start.checked_add(len))
                            .filter(|&end| {
                                end <= n && {
                                    let k = skip_pdf_ws_and_comments(bytes, end);
                                    bytes[k..].starts_with(b"endstream")
                                }
                            })
                            .or_else(|| find_bytes(bytes, b"endstream", s_start));
                        if let Some(s_end) = s_end {
                            let mut raw_end = s_end;
                            if raw_end > s_start && bytes[raw_end - 1] == b'\n' {
                                raw_end -= 1;
                                if raw_end > s_start && bytes[raw_end - 1] == b'\r' {
                                    raw_end -= 1;
                                }
                            }
                            objects.insert(
                                obj_num as u32,
                                PdfObj { dict: dict_slice.to_vec(), stream: Some(bytes[s_start..raw_end].to_vec()) },
                            );
                            i = find_bytes(bytes, b"endobj", s_end).map_or(s_end + 9, |p| p + 6);
                            continue;
                        }
                    }
                }
                if let Some(endobj) = find_bytes(bytes, b"endobj", body_start) {
                    objects.insert(obj_num as u32, PdfObj { dict: bytes[body_start..endobj].to_vec(), stream: None });
                    i = endobj + 6;
                    continue;
                }
            }
        }
        i += 1;
    }

    // Expand `/Type /ObjStm` object streams.
    let objstm_ids: Vec<u32> = objects
        .iter()
        .filter(|(_, o)| {
            o.stream.is_some()
                && find_dict_value(&o.dict, b"/Type")
                    .and_then(parse_name_token)
                    .is_some_and(|(name, _)| name == b"ObjStm")
        })
        .map(|(&id, _)| id)
        .collect();

    for id in objstm_ids {
        let Some(obj) = objects.get(&id).cloned() else { continue };
        let count = find_dict_value(&obj.dict, b"/N").and_then(parse_leading_int).map(|(v, _)| v).unwrap_or(0);
        let first = find_dict_value(&obj.dict, b"/First").and_then(parse_leading_int).map(|(v, _)| v).unwrap_or(0);
        if count <= 0 || first <= 0 {
            continue;
        }
        let Ok(decompressed) = decompress_pdf_obj_stream(&obj, &objects, decomp_total) else { continue };
        let first = first as usize;
        if first > decompressed.len() {
            continue;
        }
        let header = &decompressed[..first];
        let mut pairs: Vec<(u32, usize)> = Vec::new();
        let mut pos = 0;
        for _ in 0..count.min(4_096) {
            let Some((onum, p1)) = parse_leading_int(&header[pos..]) else { break };
            pos += p1;
            let Some((off, p2)) = parse_leading_int(&header[pos..]) else { break };
            pos += p2;
            if onum > 0 && off >= 0 {
                pairs.push((onum as u32, off as usize));
            }
        }
        for idx in 0..pairs.len() {
            let (onum, off) = pairs[idx];
            let start = first.saturating_add(off);
            let end = pairs.get(idx + 1).map_or(decompressed.len(), |&(_, next_off)| first.saturating_add(next_off)).min(decompressed.len());
            if start < end {
                objects.entry(onum).or_insert_with(|| PdfObj { dict: decompressed[start..end].to_vec(), stream: None });
            }
        }
    }

    objects
}

fn unfilter_png_predictor(data: &[u8], columns: usize, colors: usize, bpc: usize) -> Option<Vec<u8>> {
    let bpp = (colors.saturating_mul(bpc).saturating_add(7) / 8).max(1);
    let row_bytes = (columns.saturating_mul(colors).saturating_mul(bpc).saturating_add(7) / 8).max(1);
    let stride = row_bytes.checked_add(1)?;
    if data.is_empty() || stride == 0 {
        return Some(Vec::new());
    }
    let rows = data.len() / stride;
    let mut out = Vec::with_capacity(rows.saturating_mul(row_bytes));
    let mut prev = vec![0u8; row_bytes];
    for r in 0..rows {
        let base = r * stride;
        let filter = data[base];
        let raw = &data[base + 1..base + stride];
        let mut cur = vec![0u8; row_bytes];
        match filter {
            0 => cur.copy_from_slice(raw),
            1 => {
                for x in 0..row_bytes {
                    let left = if x >= bpp { cur[x - bpp] } else { 0 };
                    cur[x] = raw[x].wrapping_add(left);
                }
            }
            2 => {
                for x in 0..row_bytes {
                    cur[x] = raw[x].wrapping_add(prev[x]);
                }
            }
            3 => {
                for x in 0..row_bytes {
                    let left = if x >= bpp { cur[x - bpp] as u16 } else { 0 };
                    let up = prev[x] as u16;
                    cur[x] = raw[x].wrapping_add(((left + up) / 2) as u8);
                }
            }
            4 => {
                for x in 0..row_bytes {
                    let a = if x >= bpp { cur[x - bpp] as i32 } else { 0 };
                    let b = prev[x] as i32;
                    let c = if x >= bpp { prev[x - bpp] as i32 } else { 0 };
                    let p = a + b - c;
                    let pa = (p - a).abs();
                    let pb = (p - b).abs();
                    let pc = (p - c).abs();
                    let pr = if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c };
                    cur[x] = raw[x].wrapping_add(pr as u8);
                }
            }
            _ => cur.copy_from_slice(raw),
        }
        out.extend_from_slice(&cur);
        prev = cur;
    }
    Some(out)
}

fn decompress_pdf_obj_stream(obj: &PdfObj, objects: &HashMap<u32, PdfObj>, decomp_total: &mut usize) -> Result<Vec<u8>> {
    let Some(raw) = &obj.stream else { return Ok(Vec::new()) };
    let filter_flate = find_dict_value(&obj.dict, b"/Filter").is_some_and(|v| {
        if let Some((name, _)) = parse_name_token(v) {
            name == b"FlateDecode"
        } else if let Some(arr) = extract_balanced(v, b"[", b"]") {
            contains_ascii_icase(arr, b"/FlateDecode")
        } else {
            false
        }
    });
    let remaining = MAX_PDF_TOTAL_DECOMPRESSED.saturating_sub(*decomp_total);
    let limit = MAX_PDF_STREAM_BYTES.min(remaining);
    if limit == 0 {
        bail!("PDF decompressed size budget exceeded");
    }

    let mut data = if filter_flate {
        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(raw, limit)
            .or_else(|_| miniz_oxide::inflate::decompress_to_vec_with_limit(raw, limit))
            .map_err(|e| anyhow::anyhow!("PDF FlateDecode error: {e:?}"))?
    } else if find_dict_value(&obj.dict, b"/Filter").is_some() {
        // Unsupported non-Flate stream filter (e.g. DCTDecode image): skip cleanly.
        return Ok(Vec::new());
    } else {
        if raw.len() > limit {
            bail!("PDF uncompressed stream exceeds budget");
        }
        raw.clone()
    };

    if filter_flate {
        let parms_dict: Option<Vec<u8>> = find_dict_value(&obj.dict, b"/DecodeParms").and_then(|v| {
            if let Some(d) = extract_balanced(v, b"<<", b">>") {
                Some(d.to_vec())
            } else {
                parse_indirect_ref(v).and_then(|id| objects.get(&id).map(|o| o.dict.clone()))
            }
        });
        if let Some(parms) = parms_dict {
            let predictor = find_dict_value(&parms, b"/Predictor").and_then(parse_leading_int).map(|(v, _)| v).unwrap_or(1);
            let columns = find_dict_value(&parms, b"/Columns").and_then(parse_leading_int).map(|(v, _)| v.max(1) as usize).unwrap_or(1);
            let colors = find_dict_value(&parms, b"/Colors").and_then(parse_leading_int).map(|(v, _)| v.max(1) as usize).unwrap_or(1);
            let bpc = find_dict_value(&parms, b"/BitsPerComponent").and_then(parse_leading_int).map(|(v, _)| v.max(1) as usize).unwrap_or(8);
            if (10..=15).contains(&predictor)
                && let Some(unfiltered) = unfilter_png_predictor(&data, columns, colors, bpc)
            {
                data = unfiltered;
            }
        }
    }

    *decomp_total = decomp_total.saturating_add(data.len());
    if *decomp_total > MAX_PDF_TOTAL_DECOMPRESSED {
        bail!("PDF total decompressed size budget exceeded");
    }
    Ok(data)
}

fn collect_pdf_pages(objects: &HashMap<u32, PdfObj>) -> Vec<(u32, Option<Vec<u8>>)> {
    let is_type = |obj: &PdfObj, want: &[u8]| {
        find_dict_value(&obj.dict, b"/Type").and_then(parse_name_token).is_some_and(|(n, _)| n == want)
    };

    let root_pages = objects
        .values()
        .find(|o| is_type(o, b"Catalog"))
        .and_then(|cat| find_dict_value(&cat.dict, b"/Pages").and_then(parse_indirect_ref))
        .or_else(|| {
            objects
                .iter()
                .find(|(_, o)| is_type(o, b"Pages") && find_dict_value(&o.dict, b"/Parent").is_none())
                .map(|(&id, _)| id)
        });

    fn walk(
        id: u32,
        inherited_res: Option<Vec<u8>>,
        objects: &HashMap<u32, PdfObj>,
        visited: &mut HashSet<u32>,
        depth: usize,
        out: &mut Vec<(u32, Option<Vec<u8>>)>,
    ) {
        if depth > 64 || !visited.insert(id) {
            return;
        }
        let Some(obj) = objects.get(&id) else { return };
        let own_res = resolve_resources_dict(&obj.dict, objects);
        let res = own_res.or(inherited_res);
        let typ = find_dict_value(&obj.dict, b"/Type").and_then(parse_name_token).map(|(n, _)| n);
        if typ == Some(b"Page") {
            out.push((id, res));
            return;
        }
        if let Some(kids_val) = find_dict_value(&obj.dict, b"/Kids") {
            let kids_arr = extract_balanced(kids_val, b"[", b"]")
                .map(|s| s.to_vec())
                .or_else(|| parse_indirect_ref(kids_val).and_then(|rid| objects.get(&rid).map(|o| o.dict.clone())));
            if let Some(arr) = kids_arr {
                for kid in parse_refs_in_array(&arr) {
                    walk(kid, res.clone(), objects, visited, depth + 1, out);
                }
            }
        }
    }

    let mut pages = Vec::new();
    if let Some(root) = root_pages {
        walk(root, None, objects, &mut HashSet::new(), 0, &mut pages);
    }
    if pages.is_empty() {
        let mut ids: Vec<u32> = objects.iter().filter(|(_, o)| is_type(o, b"Page")).map(|(&id, _)| id).collect();
        ids.sort_unstable();
        for id in ids {
            let res = objects.get(&id).and_then(|o| resolve_resources_dict(&o.dict, objects));
            pages.push((id, res));
        }
    }
    pages
}

fn resolve_resources_dict(dict: &[u8], objects: &HashMap<u32, PdfObj>) -> Option<Vec<u8>> {
    let val = find_dict_value(dict, b"/Resources")?;
    if let Some(d) = extract_balanced(val, b"<<", b">>") {
        Some(d.to_vec())
    } else {
        parse_indirect_ref(val).and_then(|id| objects.get(&id).map(|o| o.dict.clone()))
    }
}

fn hex_to_bytes(hex: &[u8]) -> Vec<u8> {
    let clean: Vec<u8> = hex.iter().copied().filter(u8::is_ascii_hexdigit).collect();
    let mut out = Vec::with_capacity(clean.len().div_ceil(2));
    let mut i = 0;
    while i < clean.len() {
        let hi = hex_nibble(clean[i]);
        let lo = if i + 1 < clean.len() { hex_nibble(clean[i + 1]) } else { 0 };
        out.push((hi << 4) | lo);
        i += 2;
    }
    out
}

fn hex_nibble(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

fn decode_utf16be_bytes(bytes: &[u8]) -> String {
    if bytes.len() == 1 {
        return (bytes[0] as char).to_string();
    }
    let units = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c));
    char::decode_utf16(units).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

fn parse_cmap(bytes: &[u8]) -> FontCMap {
    let mut cmap = FontCMap::default();
    let text = String::from_utf8_lossy(bytes);
    let mut pos = 0;

    fn next_hex(s: &str, from: usize) -> Option<(Vec<u8>, usize)> {
        let open = s[from..].find('<')? + from;
        let close = s[open + 1..].find('>')? + open + 1;
        Some((hex_to_bytes(&s.as_bytes()[open + 1..close]), close + 1))
    }

    // Parse beginbfchar .. endbfchar
    while let Some(rel) = text[pos..].find("beginbfchar") {
        let start = pos + rel + "beginbfchar".len();
        let Some(end_rel) = text[start..].find("endbfchar") else { break };
        let section = &text[start..start + end_rel];
        let mut p = 0;
        while let Some((src, p1)) = next_hex(section, p) {
            let Some((dst, p2)) = next_hex(section, p1) else { break };
            p = p2;
            let mapped = decode_utf16be_bytes(&dst);
            if src.len() == 2 {
                cmap.has_2byte = true;
                cmap.map_2byte.insert(u16::from_be_bytes([src[0], src[1]]), mapped);
            } else if src.len() == 1 {
                cmap.map_1byte.insert(src[0], mapped);
            }
        }
        pos = start + end_rel + "endbfchar".len();
    }

    // Parse beginbfrange .. endbfrange
    pos = 0;
    while let Some(rel) = text[pos..].find("beginbfrange") {
        let start = pos + rel + "beginbfrange".len();
        let Some(end_rel) = text[start..].find("endbfrange") else { break };
        let section = &text[start..start + end_rel];
        let mut p = 0;
        while let Some((lo_b, p1)) = next_hex(section, p) {
            let Some((hi_b, p2)) = next_hex(section, p1) else { break };
            let rest = section[p2..].trim_start();
            let rest_offset = section.len() - rest.len();
            let lo = match lo_b.len() {
                1 => lo_b[0] as u32,
                2 => u16::from_be_bytes([lo_b[0], lo_b[1]]) as u32,
                _ => { p = p2; continue; }
            };
            let hi = match hi_b.len() {
                1 => hi_b[0] as u32,
                2 => u16::from_be_bytes([hi_b[0], hi_b[1]]) as u32,
                _ => { p = p2; continue; }
            };
            let is_two = lo_b.len() == 2;
            if rest.starts_with('[') {
                let Some(close_br) = section[rest_offset..].find(']').map(|k| rest_offset + k) else { break };
                let mut ap = rest_offset + 1;
                for code in lo..=hi.min(lo.saturating_add(4096)) {
                    let Some((dst, next_ap)) = next_hex(&section[..close_br], ap) else { break };
                    ap = next_ap;
                    let mapped = decode_utf16be_bytes(&dst);
                    if is_two {
                        cmap.has_2byte = true;
                        cmap.map_2byte.insert(code as u16, mapped);
                    } else {
                        cmap.map_1byte.insert(code as u8, mapped);
                    }
                }
                p = close_br + 1;
            } else if let Some((mut dst, p3)) = next_hex(section, rest_offset) {
                p = p3;
                for code in lo..=hi.min(lo.saturating_add(4096)) {
                    let mapped = decode_utf16be_bytes(&dst);
                    if is_two {
                        cmap.has_2byte = true;
                        cmap.map_2byte.insert(code as u16, mapped);
                    } else {
                        cmap.map_1byte.insert(code as u8, mapped);
                    }
                    // Increment big-endian dst last code unit.
                    for b in dst.iter_mut().rev() {
                        *b = b.wrapping_add(1);
                        if *b != 0 {
                            break;
                        }
                    }
                }
            } else {
                break;
            }
        }
        pos = start + end_rel + "endbfrange".len();
    }

    cmap
}

fn load_page_fonts(res_dict: &[u8], objects: &HashMap<u32, PdfObj>, decomp_total: &mut usize) -> HashMap<String, FontCMap> {
    let mut fonts = HashMap::new();
    let Some(font_val) = find_dict_value(res_dict, b"/Font") else { return fonts };
    let font_dict = extract_balanced(font_val, b"<<", b">>")
        .map(|d| d.to_vec())
        .or_else(|| parse_indirect_ref(font_val).and_then(|id| objects.get(&id).map(|o| o.dict.clone())));
    let Some(font_dict) = font_dict else { return fonts };

    // Walk top-level `/FontName <ref or dict>` entries inside `font_dict`.
    let inner = font_dict.strip_prefix(b"<<").and_then(|s| s.strip_suffix(b">>")).unwrap_or(&font_dict);
    let mut i = 0;
    while i < inner.len() {
        i = skip_pdf_ws_and_comments(inner, i);
        let Some((name_bytes, next)) = parse_name_token(&inner[i..]) else {
            i += 1;
            continue;
        };
        i += next;
        i = skip_pdf_ws_and_comments(inner, i);
        let f_dict = if let Some(inline) = extract_balanced(&inner[i..], b"<<", b">>") {
            i += inline.len();
            Some(inline.to_vec())
        } else if let Some(fid) = parse_indirect_ref(&inner[i..]) {
            while i < inner.len() && inner[i] != b'R' {
                i += 1;
            }
            if i < inner.len() { i += 1; }
            objects.get(&fid).map(|o| o.dict.clone())
        } else {
            None
        };
        if let Some(fd) = f_dict
            && let Some(tu_val) = find_dict_value(&fd, b"/ToUnicode")
            && let Some(tu_id) = parse_indirect_ref(tu_val)
            && let Some(tu_obj) = objects.get(&tu_id)
            && let Ok(cmap_bytes) = decompress_pdf_obj_stream(tu_obj, objects, decomp_total)
        {
            fonts.insert(String::from_utf8_lossy(name_bytes).into_owned(), parse_cmap(&cmap_bytes));
        }
    }
    fonts
}

#[derive(Clone)]
enum ContentTok {
    Name(String),
    Str(Vec<u8>),
    Num(f64),
    Array(Vec<ContentTok>),
    Op(String),
}

fn parse_pdf_literal_string(bytes: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut i = start + 1; // skip '('
    let mut depth: usize = 1;
    while i < bytes.len() && depth > 0 {
        let b = bytes[i];
        if b == b'\\' {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'n' => { out.push(b'\n'); i += 1; }
                b'r' => { out.push(b'\r'); i += 1; }
                b't' => { out.push(b'\t'); i += 1; }
                b'b' => { out.push(0x08); i += 1; }
                b'f' => { out.push(0x0C); i += 1; }
                b'(' | b')' | b'\\' => { out.push(bytes[i]); i += 1; }
                b'\r' => {
                    i += 1;
                    if i < bytes.len() && bytes[i] == b'\n' { i += 1; }
                }
                b'\n' => { i += 1; }
                b'0'..=b'7' => {
                    let mut val: u16 = (bytes[i] - b'0') as u16;
                    i += 1;
                    for _ in 0..2 {
                        if i < bytes.len() && matches!(bytes[i], b'0'..=b'7') {
                            val = val * 8 + (bytes[i] - b'0') as u16;
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    out.push((val & 0xFF) as u8);
                }
                other => { out.push(other); i += 1; }
            }
            continue;
        }
        if b == b'(' {
            depth += 1;
            out.push(b);
        } else if b == b')' {
            depth -= 1;
            if depth > 0 {
                out.push(b);
            }
        } else {
            out.push(b);
        }
        i += 1;
    }
    (out, i)
}

fn tokenize_content_stream(bytes: &[u8]) -> Vec<ContentTok> {
    fn parse_one(bytes: &[u8], mut i: usize, depth: usize) -> Option<(ContentTok, usize)> {
        i = skip_pdf_ws_and_comments(bytes, i);
        if i >= bytes.len() {
            return None;
        }
        match bytes[i] {
            b'(' => {
                let (s, next) = parse_pdf_literal_string(bytes, i);
                Some((ContentTok::Str(s), next))
            }
            b'<' if i + 1 < bytes.len() && bytes[i + 1] == b'<' => {
                // Skip inline dictionary `<< ... >>`.
                let next = extract_balanced(&bytes[i..], b"<<", b">>").map_or(i + 2, |d| i + d.len());
                Some((ContentTok::Op(String::new()), next))
            }
            b'<' => {
                let close = bytes[i + 1..].iter().position(|&b| b == b'>').map_or(bytes.len(), |p| i + 1 + p);
                let decoded = hex_to_bytes(&bytes[i + 1..close]);
                Some((ContentTok::Str(decoded), (close + 1).min(bytes.len())))
            }
            b'[' if depth < 8 => {
                let mut items = Vec::new();
                i += 1;
                loop {
                    i = skip_pdf_ws_and_comments(bytes, i);
                    if i >= bytes.len() {
                        break;
                    }
                    if bytes[i] == b']' {
                        i += 1;
                        break;
                    }
                    let Some((tok, next)) = parse_one(bytes, i, depth + 1) else { break };
                    items.push(tok);
                    i = next;
                }
                Some((ContentTok::Array(items), i))
            }
            b'/' => {
                let (name, len) = parse_name_token(&bytes[i..])?;
                Some((ContentTok::Name(String::from_utf8_lossy(name).into_owned()), i + len))
            }
            b']' | b'>' => Some((ContentTok::Op(String::new()), i + 1)),
            _ => {
                let start = i;
                while i < bytes.len() && !is_pdf_delim(bytes[i]) {
                    i += 1;
                }
                let word = std::str::from_utf8(&bytes[start..i]).unwrap_or_default();
                if let Ok(num) = word.parse::<f64>() {
                    Some((ContentTok::Num(num), i))
                } else {
                    Some((ContentTok::Op(word.to_string()), i))
                }
            }
        }
    }

    let mut toks = Vec::new();
    let mut i = 0;
    while i < bytes.len() && toks.len() < 400_000 {
        let Some((tok, next)) = parse_one(bytes, i, 0) else { break };
        if next <= i {
            break;
        }
        toks.push(tok);
        i = next;
    }
    toks
}

fn winansi_char(b: u8) -> char {
    match b {
        0x20..=0x7E | b'\t' | b'\n' => b as char,
        0x80 => '\u{20AC}',
        0x85 => '\u{2026}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0xA0..=0xFF => b as char,
        _ => ' ',
    }
}

fn decode_pdf_text(bytes: &[u8], cmap: Option<&FontCMap>) -> String {
    if let Some(cm) = cmap {
        let mut out = String::new();
        let mut i = 0;
        while i < bytes.len() {
            if cm.has_2byte && i + 1 < bytes.len() {
                let code = u16::from_be_bytes([bytes[i], bytes[i + 1]]);
                if let Some(s) = cm.map_2byte.get(&code) {
                    out.push_str(s);
                    i += 2;
                    continue;
                }
            }
            if let Some(s) = cm.map_1byte.get(&bytes[i]) {
                out.push_str(s);
                i += 1;
                continue;
            }
            out.push(winansi_char(bytes[i]));
            i += 1;
        }
        return out;
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return decode_utf16be_bytes(&bytes[2..]);
    }
    bytes.iter().map(|&b| winansi_char(b)).collect()
}

fn extract_text_from_content(content: &[u8], fonts: &HashMap<String, FontCMap>) -> String {
    let toks = tokenize_content_stream(content);
    let mut stack: Vec<ContentTok> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut cur_line = String::new();
    let mut active_font: Option<String> = None;
    let mut in_text = false;
    let mut last_y: Option<f64> = None;

    let flush_line = |cur_line: &mut String, lines: &mut Vec<String>| {
        let trimmed = cur_line.trim();
        if !trimmed.is_empty() {
            lines.push(trimmed.to_string());
        }
        cur_line.clear();
    };

    for tok in toks {
        match tok {
            ContentTok::Op(op) => {
                match op.as_str() {
                    "BT" => {
                        in_text = true;
                        last_y = None;
                    }
                    "ET" => {
                        flush_line(&mut cur_line, &mut lines);
                        in_text = false;
                        last_y = None;
                    }
                    "Tf" if in_text => {
                        for item in stack.iter().rev() {
                            if let ContentTok::Name(n) = item {
                                active_font = Some(n.clone());
                                break;
                            }
                        }
                    }
                    "Td" | "TD" if in_text => {
                        if let Some(ContentTok::Num(ty)) = stack.last()
                            && ty.abs() > 0.5
                        {
                            flush_line(&mut cur_line, &mut lines);
                        }
                    }
                    "Tm" if in_text => {
                        if let Some(ContentTok::Num(ty)) = stack.last() {
                            if let Some(prev) = last_y
                                && (ty - prev).abs() > 1.5
                            {
                                flush_line(&mut cur_line, &mut lines);
                            }
                            last_y = Some(*ty);
                        }
                    }
                    "T*" if in_text => flush_line(&mut cur_line, &mut lines),
                    "Tj" if in_text => {
                        if let Some(ContentTok::Str(b)) = stack.last() {
                            let cm = active_font.as_deref().and_then(|f| fonts.get(f));
                            cur_line.push_str(&decode_pdf_text(b, cm));
                        }
                    }
                    "'" | "\"" if in_text => {
                        flush_line(&mut cur_line, &mut lines);
                        if let Some(ContentTok::Str(b)) = stack.last() {
                            let cm = active_font.as_deref().and_then(|f| fonts.get(f));
                            cur_line.push_str(&decode_pdf_text(b, cm));
                        }
                    }
                    "TJ" if in_text => {
                        if let Some(ContentTok::Array(items)) = stack.last() {
                            let cm = active_font.as_deref().and_then(|f| fonts.get(f));
                            for item in items {
                                match item {
                                    ContentTok::Str(b) => cur_line.push_str(&decode_pdf_text(b, cm)),
                                    ContentTok::Num(adj) if *adj < -180.0 && !cur_line.ends_with(' ') => cur_line.push(' '),
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
                stack.clear();
            }
            other => {
                if stack.len() < 32 {
                    stack.push(other);
                }
            }
        }
    }
    flush_line(&mut cur_line, &mut lines);
    lines.join("\n")
}

fn extract_pdf(bytes: &[u8], opts: &ExtractOptions) -> Result<ExtractedAttachment> {
    let head = &bytes[..bytes.len().min(1024)];
    if find_bytes(head, b"%PDF-", 0).is_none() {
        bail!("file does not start with a valid %PDF- header");
    }
    if pdf_has_encrypt_entry(bytes) {
        return Ok(ExtractedAttachment {
            kind: "pdf",
            encoding: None,
            text: String::new(),
            truncated: false,
            total_units: None,
            notice: Some("PDF is encrypted; offline text extraction is unavailable".into()),
        });
    }

    let mut decomp_total: usize = 0;
    let objects = parse_pdf_objects(bytes, &mut decomp_total);
    let pages = collect_pdf_pages(&objects);
    let total_pages = pages.len();
    let (start, end) = opts.page_range.map_or((1, DEFAULT_PDF_MAX_PAGES), |(a, b)| (a.max(1), b.max(a.max(1))));
    let truncated = opts.page_range.is_none() && total_pages > DEFAULT_PDF_MAX_PAGES;

    let mut out_pages: Vec<String> = Vec::new();
    for (i, (page_id, res_dict)) in pages.into_iter().enumerate() {
        let page_num = i + 1;
        if page_num < start || page_num > end {
            continue;
        }
        let Some(page_obj) = objects.get(&page_id) else { continue };
        let fonts = res_dict
            .as_deref()
            .map(|r| load_page_fonts(r, &objects, &mut decomp_total))
            .unwrap_or_default();

        let content_ids: Vec<u32> = match find_dict_value(&page_obj.dict, b"/Contents") {
            Some(val) => {
                if let Some(arr) = extract_balanced(val, b"[", b"]") {
                    parse_refs_in_array(arr)
                } else if let Some(id) = parse_indirect_ref(val) {
                    if let Some(obj) = objects.get(&id)
                        && obj.stream.is_none()
                        && let Some(arr) = extract_balanced(&obj.dict, b"[", b"]")
                    {
                        parse_refs_in_array(arr)
                    } else {
                        vec![id]
                    }
                } else {
                    vec![]
                }
            }
            None => vec![],
        };

        let mut content_buf = Vec::new();
        for cid in content_ids {
            if let Some(cobj) = objects.get(&cid)
                && let Ok(stream) = decompress_pdf_obj_stream(cobj, &objects, &mut decomp_total)
            {
                if !content_buf.is_empty() {
                    content_buf.push(b'\n');
                }
                content_buf.extend_from_slice(&stream);
            }
        }
        let page_text = extract_text_from_content(&content_buf, &fonts);
        if !page_text.trim().is_empty() {
            out_pages.push(format!("## Page {page_num}\n{page_text}"));
        }
    }

    let notice = if out_pages.is_empty() {
        Some("No extractable PDF text layer found (likely a scanned image PDF)".into())
    } else {
        None
    };

    Ok(ExtractedAttachment {
        kind: "pdf",
        encoding: Some("utf-8"),
        text: out_pages.join("\n\n"),
        truncated,
        total_units: (total_pages > 0).then_some(total_pages),
        notice,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn build_zip(entries: &[(&str, &[u8], u16)]) -> Vec<u8> {
        let (mut out, mut dir) = (Vec::new(), Vec::new());
        for &(name, data, method) in entries {
            let packed = match method {
                0 => data.to_vec(),
                8 => miniz_oxide::deflate::compress_to_vec(data, 6),
                _ => panic!("unsupported test method"),
            };
            let crc = crc32(data);
            let local = out.len() as u32;
            let make_head = |sig: u32, central: bool| {
                let mut h = sig.to_le_bytes().to_vec();
                if central { h.extend(20u16.to_le_bytes()); }
                h.extend(20u16.to_le_bytes());
                h.extend((1u16 << 11).to_le_bytes());
                h.extend(method.to_le_bytes());
                h.extend([0u8; 4]);
                h.extend(crc.to_le_bytes());
                h.extend((packed.len() as u32).to_le_bytes());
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
            out.extend(make_head(0x0403_4b50, false));
            out.extend(&packed);
            dir.extend(make_head(0x0201_4b50, true));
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

    #[test]
    fn extracts_docx_headings_paragraphs_and_tables() {
        let doc_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Experiment Summary</w:t></w:r></w:p>
    <w:p><w:r><w:t>Baseline converged cleanly.</w:t></w:r></w:p>
    <w:tbl>
      <w:tr><w:tc><w:p><w:r><w:t>Model</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>F1</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>v2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>94.2%</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
  </w:body>
</w:document>"#;
        let zip = build_zip(&[("word/document.xml", doc_xml, 8)]);
        let res = extract_bytes("report.docx", &zip, &ExtractOptions::default()).unwrap();
        assert_eq!(res.kind, "docx");
        assert!(res.text.contains("# Experiment Summary"));
        assert!(res.text.contains("Baseline converged cleanly."));
        assert!(res.text.contains("| Model | F1 |"));
        assert!(res.text.contains("| v2 | 94.2% |"));
    }

    #[test]
    fn extracts_xlsx_with_shared_strings_rph_hidden_rows_and_sheet_filter() {
        let wb = br#"<?xml version="1.0"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Metrics" sheetId="1" r:id="rId1"/>
    <sheet name="Secret" sheetId="2" state="hidden" r:id="rId2"/>
    <sheet name="Notes" sheetId="3" r:id="rId3"/>
  </sheets>
</workbook>"#;
        let rels = br#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Target="worksheets/sheet2.xml"/>
  <Relationship Id="rId3" Target="worksheets/sheet3.xml"/>
</Relationships>"#;
        let ss = br#"<?xml version="1.0"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <si><t>Metric</t><rPh sb="0" eb="1"><t>PHONETIC</t></rPh></si>
  <si><t>Accuracy</t></si>
</sst>"#;
        let s1 = br#"<?xml version="1.0"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>Value</t></is></c><c r="C1" t="inlineStr"><is><t>Pass</t></is></c><c r="D1" t="inlineStr"><is><t>Calc</t></is></c></row>
    <row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2"><v>94.2</v></c><c r="C2" t="b"><v>1</v></c><c r="D2"><f>B2*2</f></c></row>
    <row r="3" hidden="1"><c r="A3" t="inlineStr"><is><t>HiddenRow</t></is></c></row>
  </sheetData>
</worksheet>"#;
        let s3 = br#"<?xml version="1.0"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>SecondSheet</t></is></c></row></sheetData>
</worksheet>"#;
        let zip = build_zip(&[
            ("xl/workbook.xml", wb, 8),
            ("xl/_rels/workbook.xml.rels", rels, 0),
            ("xl/sharedStrings.xml", ss, 8),
            ("xl/worksheets/sheet1.xml", s1, 8),
            ("xl/worksheets/sheet3.xml", s3, 0),
        ]);
        let all = extract_bytes("results.xlsx", &zip, &ExtractOptions::default()).unwrap();
        assert_eq!(all.kind, "xlsx");
        assert_eq!(all.total_units, Some(2));
        assert!(all.text.contains("## Metrics"));
        assert!(all.text.contains("| Metric | Value | Pass | Calc |"));
        assert!(all.text.contains("| Accuracy | 94.2 | TRUE | [formula] |"));
        assert!(!all.text.contains("PHONETIC"));
        assert!(!all.text.contains("HiddenRow"));
        assert!(!all.text.contains("Secret"));
        assert!(all.text.contains("## Notes"));

        let mut opts = ExtractOptions::default();
        opts.sheet = Some("2".into());
        let only_notes = extract_bytes("results.xlsx", &zip, &opts).unwrap();
        assert!(only_notes.text.contains("SecondSheet"));
        assert!(!only_notes.text.contains("Accuracy"));
    }

    #[test]
    fn extracts_pptx_with_page_range_and_skips_hidden_slides() {
        let pres = br#"<?xml version="1.0"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId1"/>
    <p:sldId id="257" r:id="rId2"/>
    <p:sldId id="258" r:id="rId3"/>
  </p:sldIdLst>
</p:presentation>"#;
        let rels = br#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Target="slides/slide2.xml"/>
  <Relationship Id="rId3" Target="slides/slide3.xml"/>
</Relationships>"#;
        let s1 = br#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Title Slide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
        let s2 = br#"<p:sld show="0" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Hidden Slide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
        let s3 = br#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Conclusion</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
        let zip = build_zip(&[
            ("ppt/presentation.xml", pres, 8),
            ("ppt/_rels/presentation.xml.rels", rels, 0),
            ("ppt/slides/slide1.xml", s1, 8),
            ("ppt/slides/slide2.xml", s2, 8),
            ("ppt/slides/slide3.xml", s3, 8),
        ]);
        let mut opts = ExtractOptions::default();
        opts.page_range = Some((2, 2));
        let res = extract_bytes("deck.pptx", &zip, &opts).unwrap();
        assert_eq!(res.total_units, Some(2));
        assert!(res.text.contains("## Slide 2\nConclusion"));
        assert!(!res.text.contains("Title Slide"));
        assert!(!res.text.contains("Hidden Slide"));
    }

    #[test]
    fn extracts_odt_and_ods_with_repeated_columns() {
        let odt_xml = br#"<?xml version="1.0"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body><office:text>
    <text:h text:outline-level="2">Overview</text:h>
    <text:p>OpenDocument paragraph.</text:p>
  </office:text></office:body>
</office:document-content>"#;
        let odt = extract_bytes("a.odt", &build_zip(&[("content.xml", odt_xml, 8)]), &ExtractOptions::default()).unwrap();
        assert!(odt.text.contains("## Overview"));
        assert!(odt.text.contains("OpenDocument paragraph."));

        let ods_xml = br#"<?xml version="1.0"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body><office:spreadsheet>
    <table:table table:name="Data">
      <table:table-row>
        <table:table-cell><text:p>K</text:p></table:table-cell>
        <table:table-cell table:number-columns-repeated="2"><text:p>V</text:p></table:table-cell>
      </table:table-row>
      <table:table-row table:number-rows-repeated="50000">
        <table:table-cell/>
      </table:table-row>
    </table:table>
  </office:spreadsheet></office:body>
</office:document-content>"#;
        let ods = extract_bytes("b.ods", &build_zip(&[("content.xml", ods_xml, 8)]), &ExtractOptions::default()).unwrap();
        assert_eq!(ods.total_units, Some(1));
        assert!(ods.text.contains("## Data"));
        assert!(ods.text.contains("| K | V | V |"));
    }

    #[test]
    fn extracts_csv_tsv_and_text_encodings_and_rejects_binary() {
        let csv = b"sep=;\nName;Note\n\"Alpha;1\";\"Line 1\n\"\"quoted\"\"\"";
        let res = extract_bytes("data.csv", csv, &ExtractOptions::default()).unwrap();
        assert_eq!(res.kind, "csv");
        assert!(res.text.contains("| Name | Note |"));
        assert!(res.text.contains("| Alpha;1 | Line 1 \"quoted\" |"));

        let tsv = b"ColA\tColB\n1\t2";
        let tsv_res = extract_bytes("data.tsv", tsv, &ExtractOptions::default()).unwrap();
        assert_eq!(tsv_res.kind, "tsv");
        assert!(tsv_res.text.contains("| ColA | ColB |"));

        let mut u16le = vec![0xFF, 0xFE];
        for cu in "你好 UTF16LE".encode_utf16() {
            u16le.extend_from_slice(&cu.to_le_bytes());
        }
        let le_res = extract_bytes("notes.txt", &u16le, &ExtractOptions::default()).unwrap();
        assert_eq!(le_res.encoding, Some("utf-16le"));
        assert_eq!(le_res.text, "你好 UTF16LE");

        let mut u16be = vec![0xFE, 0xFF];
        for cu in "Hello BE".encode_utf16() {
            u16be.extend_from_slice(&cu.to_be_bytes());
        }
        let be_res = extract_bytes("notes.txt", &u16be, &ExtractOptions::default()).unwrap();
        assert_eq!(be_res.encoding, Some("utf-16be"));
        assert_eq!(be_res.text, "Hello BE");

        assert!(extract_bytes("bad.txt", b"abc\x00def", &ExtractOptions::default()).is_err());
    }

    fn build_minimal_pdf(objects: &[(u32, String, Option<&[u8]>)]) -> Vec<u8> {
        let mut out = b"%PDF-1.4\n".to_vec();
        for &(id, ref dict, stream) in objects {
            out.extend_from_slice(format!("{id} 0 obj\n{dict}").as_bytes());
            if let Some(s) = stream {
                out.extend_from_slice(b"\nstream\n");
                out.extend_from_slice(s);
                out.extend_from_slice(b"\nendstream");
            }
            out.extend_from_slice(b"\nendobj\n");
        }
        out.extend_from_slice(b"%%EOF\n");
        out
    }

    #[test]
    fn extracts_pdf_flate_tounicode_cjk_pages_and_notices() {
        let cmap = b"/CIDInit /ProcSet findresource begin\n1 beginbfchar\n<0001> <4E2D>\n<0002> <6587>\nendbfchar\nend\n";
        let cmap_z = miniz_oxide::deflate::compress_to_vec_zlib(cmap, 6);
        let p1_content = b"BT /F1 12 Tf 72 720 Td [(Hello) -250 (World)] TJ 0 -16 Td <00010002> Tj ET";
        let p1_z = miniz_oxide::deflate::compress_to_vec_zlib(p1_content, 6);
        let p2_content = b"BT /F1 12 Tf (Page Two) Tj ET";
        let p2_z = miniz_oxide::deflate::compress_to_vec_zlib(p2_content, 6);

        let pdf = build_minimal_pdf(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>".into(), None),
            (2, "<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>".into(), None),
            (3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".into(), None),
            (4, "<< /Type /Font /Subtype /Type0 /ToUnicode 8 0 R >>".into(), None),
            (5, format!("<< /Length {} /Filter /FlateDecode >>", p1_z.len()), Some(&p1_z)),
            (6, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 7 0 R >>".into(), None),
            (7, format!("<< /Length {} /Filter /FlateDecode >>", p2_z.len()), Some(&p2_z)),
            (8, format!("<< /Length {} /Filter /FlateDecode >>", cmap_z.len()), Some(&cmap_z)),
        ]);

        let all = extract_bytes("paper.pdf", &pdf, &ExtractOptions::default()).unwrap();
        assert_eq!(all.kind, "pdf");
        assert_eq!(all.total_units, Some(2));
        assert!(all.notice.is_none());
        assert!(all.text.contains("## Page 1\nHello World\n中文"), "got: {}", all.text);
        assert!(all.text.contains("## Page 2\nPage Two"));

        let mut opts = ExtractOptions::default();
        opts.page_range = Some((2, 2));
        let p2_only = extract_bytes("paper.pdf", &pdf, &opts).unwrap();
        assert!(p2_only.text.contains("Page Two"));
        assert!(!p2_only.text.contains("Hello World"));

        // Encrypted PDF returns clean notice without error.
        let enc_pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Encrypt 2 0 R >>\n%%EOF";
        let enc = extract_bytes("locked.pdf", enc_pdf, &ExtractOptions::default()).unwrap();
        assert!(enc.text.is_empty());
        assert!(enc.notice.as_deref().unwrap_or("").contains("encrypted"));

        // Scanned / empty text layer returns clean notice.
        let empty_pdf = build_minimal_pdf(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>".into(), None),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(), None),
            (3, "<< /Type /Page /Parent 2 0 R >>".into(), None),
        ]);
        let scanned = extract_bytes("scan.pdf", &empty_pdf, &ExtractOptions::default()).unwrap();
        assert!(scanned.text.is_empty());
        assert!(scanned.notice.as_deref().unwrap_or("").contains("No extractable PDF text layer"));
    }

    #[test]
    fn rejects_zip_bomb_and_xxe_doctype() {
        // Forged 6 MiB payload compressed to a tiny deflate stream exceeds 5 MiB part limit.
        let bomb_payload = vec![b'A'; 6 * 1024 * 1024];
        let packed = miniz_oxide::deflate::compress_to_vec(&bomb_payload, 6);
        let mut fake_zip = build_zip(&[("word/document.xml", &bomb_payload, 8)]);
        assert!(extract_bytes("bomb.docx", &fake_zip, &ExtractOptions::default()).is_err());

        // Forge uncompressed size in central directory to 100 bytes while actual deflate expands to 6 MiB!
        // Build manually with forged uncompressed_size = 100.
        let name = b"word/document.xml";
        let mut out = Vec::new();
        let make_forged = |sig: u32, central: bool| {
            let mut h = sig.to_le_bytes().to_vec();
            if central { h.extend(20u16.to_le_bytes()); }
            h.extend(20u16.to_le_bytes());
            h.extend((1u16 << 11).to_le_bytes());
            h.extend(8u16.to_le_bytes());
            h.extend([0u8; 4]);
            h.extend(crc32(&bomb_payload).to_le_bytes());
            h.extend((packed.len() as u32).to_le_bytes());
            h.extend(100u32.to_le_bytes()); // Forged small uncompressed size!
            h.extend((name.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes());
            if central {
                h.extend([0u8; 10]);
                h.extend(0u32.to_le_bytes());
            }
            h.extend(name);
            h
        };
        out.extend(make_forged(0x0403_4b50, false));
        out.extend(&packed);
        let cd_off = out.len() as u32;
        let dir = make_forged(0x0201_4b50, true);
        out.extend(&dir);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0u8; 4]);
        out.extend(1u16.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend((dir.len() as u32).to_le_bytes());
        out.extend(cd_off.to_le_bytes());
        out.extend([0u8; 2]);
        fake_zip = out;
        assert!(extract_bytes("forged.docx", &fake_zip, &ExtractOptions::default()).is_err());

        // XXE / DOCTYPE rejection.
        let xxe_xml = br#"<?xml version="1.0"?><!DOCTYPE foo [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]><w:document><w:body><w:p><w:r><w:t>&xxe;</w:t></w:r></w:p></w:body></w:document>"#;
        let xxe_zip = build_zip(&[("word/document.xml", xxe_xml, 8)]);
        let err = extract_bytes("xxe.docx", &xxe_zip, &ExtractOptions::default()).unwrap_err();
        assert!(err.to_string().contains("DOCTYPE"));
    }
}

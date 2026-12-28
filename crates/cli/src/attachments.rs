//! `paw attachments` and `paw attachment [read]`: list and extract text/tables
//! from attached `.pdf`, `.docx`, `.xlsx`, `.pptx`, `.odt`, `.ods`, `.odp`,
//! `.csv`, `.tsv`, and plain text files safely within the library.

use std::path::{Component, Path, PathBuf};

use fdl_core::attachment_text::{ExtractOptions, extract_path, kind_for_ext, supports_ext};
use fdl_core::model::{BlockKind, Document, FileView, InlineKind};
use fdl_core::store::{DocKind, image_path_in};
use serde_json::{Value, json};

use crate::blocks;
use crate::fail::{R, fail};
use crate::session::{Session, arg, num};

struct FoundAttachment {
    doc_path: String,
    block_ref: String,
    name: String,
    src: String,
    view: &'static str,
    inline: bool,
    from_file_block: bool,
    disk_path: Option<PathBuf>,
}

fn slashes(s: &str) -> String {
    if cfg!(windows) { s.replace('\\', "/") } else { s.to_string() }
}

fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn parse_page_range(v: Option<&Value>) -> R<Option<(usize, usize)>> {
    let Some(v) = v else { return Ok(None) };
    if v.is_null() {
        return Ok(None);
    }
    if let Some(arr) = v.as_array() {
        if arr.len() == 2
            && let (Some(a), Some(b)) = (arr[0].as_u64(), arr[1].as_u64())
            && a >= 1
            && b >= a
        {
            return Ok(Some((a as usize, b as usize)));
        }
        return Err(fail("bad_args", "pages array must be [start, end] (1-based)"));
    }
    let raw = match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => return Err(fail("bad_args", "--pages: expected N or START-END (1-based)")),
    };
    if raw.is_empty() {
        return Ok(None);
    }
    let (a_str, b_str) = raw
        .split_once('-')
        .or_else(|| raw.split_once(".."))
        .unwrap_or((raw.as_str(), raw.as_str()));
    let start = a_str
        .trim()
        .parse::<usize>()
        .map_err(|_| fail("bad_args", format!("--pages {raw:?}: expected N or START-END (1-based)")))?;
    let end = b_str
        .trim()
        .parse::<usize>()
        .map_err(|_| fail("bad_args", format!("--pages {raw:?}: expected N or START-END (1-based)")))?;
    if start == 0 || end < start {
        return Err(fail("bad_args", format!("--pages {raw:?}: start must be >= 1 and end >= start")));
    }
    Ok(Some((start, end)))
}

fn has_parent_dir(p: &Path) -> bool {
    p.components().any(|c| matches!(c, Component::ParentDir))
}

fn is_local_asset_link(link: &str) -> bool {
    if link.is_empty() || link.contains("://") || link.starts_with(['#', '?']) || link.starts_with("mailto:") || link.starts_with("quiet-wiki:") {
        return false;
    }
    let norm = link.replace('\\', "/");
    norm.contains(".assets/") || norm.starts_with("assets/")
}

fn resolve_file_src(top_dir: &Path, doc_dir: Option<&Path>, src_kind: &str, src: &str) -> Option<PathBuf> {
    if src_kind == "token" || src.trim().is_empty() {
        return None;
    }
    if let Some(p) = image_path_in(top_dir, src)
        && p.is_file()
    {
        return Some(p);
    }
    let decoded = fdl_core::markdown::percent_decode(src);
    if let Some(p) = image_path_in(top_dir, &decoded)
        && p.is_file()
    {
        return Some(p);
    }
    if let Some(dir) = doc_dir {
        let rel = dir.join(&decoded);
        if rel.is_file() {
            return Some(rel);
        }
    }
    image_path_in(top_dir, src)
}

fn collect_doc_attachments(doc: &Document, doc_path: &str, top_dir: &Path, doc_dir: Option<&Path>) -> Vec<FoundAttachment> {
    let mut out = Vec::new();
    for it in blocks::items(doc) {
        let block_ref = blocks::pin(&it);
        if let BlockKind::File(f) = &it.block.kind {
            let disk_path = resolve_file_src(top_dir, doc_dir, &f.src_kind, &f.src);
            out.push(FoundAttachment {
                doc_path: doc_path.to_string(),
                block_ref,
                name: f.name.clone(),
                src: f.src.clone(),
                view: match f.view {
                    FileView::Card => "card",
                    FileView::Preview => "preview",
                },
                inline: false,
                from_file_block: true,
                disk_path,
            });
            continue;
        }
        let mut seen_inline: Vec<String> = Vec::new();
        for (range, marks) in it.block.text.spans() {
            if let Some(inline) = &marks.inline
                && let InlineKind::File(f) = &inline.kind
            {
                let disk_path = resolve_file_src(top_dir, doc_dir, &f.src_kind, &f.src);
                out.push(FoundAttachment {
                    doc_path: doc_path.to_string(),
                    block_ref: block_ref.clone(),
                    name: f.name.clone(),
                    src: f.src.clone(),
                    view: "text",
                    inline: true,
                    from_file_block: true,
                    disk_path,
                });
                seen_inline.push(f.src.clone());
                continue;
            }
            if let Some(link) = marks.link.as_deref()
                && is_local_asset_link(link)
                && !seen_inline.iter().any(|s| s == link)
            {
                let disk_path = resolve_file_src(top_dir, doc_dir, "path", link);
                let label = it.block.text.text[range].trim();
                let name = if !label.is_empty() && Path::new(label).extension().is_some() {
                    label.to_string()
                } else {
                    disk_path
                        .as_deref()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| link.rsplit(['/', '\\']).next().unwrap_or(link).to_string())
                };
                out.push(FoundAttachment {
                    doc_path: doc_path.to_string(),
                    block_ref: block_ref.clone(),
                    name,
                    src: link.to_string(),
                    view: "link",
                    inline: true,
                    from_file_block: false,
                    disk_path,
                });
                seen_inline.push(link.to_string());
            }
        }
    }
    out
}

impl Session {
    fn open_top_canon_dirs(&self) -> Vec<PathBuf> {
        self.tops
            .folders
            .iter()
            .filter(|r| r.store.is_some())
            .map(|r| std::fs::canonicalize(&r.path).unwrap_or_else(|_| r.path.clone()))
            .collect()
    }

    fn is_inside_open_library(&self, path: &Path) -> bool {
        let Ok(canon) = std::fs::canonicalize(path) else { return false };
        self.open_top_canon_dirs().iter().any(|root| canon.starts_with(root))
    }

    fn validate_attachment_path(&self, path: &Path, allow_external_file_block: bool) -> R<PathBuf> {
        let canon = std::fs::canonicalize(path).map_err(|_| fail("not_found", format!("attachment file not found: {}", path.display())))?;
        if !canon.is_file() {
            return Err(fail("not_found", format!("attachment path is not a file: {}", path.display())));
        }
        let inside = self.open_top_canon_dirs().iter().any(|root| canon.starts_with(root));
        if inside {
            return Ok(canon);
        }
        if !self.sandbox && allow_external_file_block {
            return Ok(canon);
        }
        Err(fail("forbidden", format!("attachment path escapes the open library: {}", path.display()))
            .hint("only files inside an open PawMD library (or a note's own linked attachment on CLI) may be read"))
    }

    fn attachment_item_json(&self, a: &FoundAttachment) -> Value {
        let ext = ext_of(&a.name);
        let kind = kind_for_ext(&ext).unwrap_or(if ext.is_empty() { "file" } else { "other" });
        let accessible = a
            .disk_path
            .as_deref()
            .filter(|p| p.is_file() && (!self.sandbox || self.is_inside_open_library(p)));
        let size = accessible.and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len());
        json!({
            "doc": a.doc_path,
            "ref": a.block_ref,
            "name": a.name,
            "src": a.src,
            "view": a.view,
            "inline": a.inline,
            "kind": kind,
            "size": size,
            "exists": accessible.is_some(),
            "extractable": supports_ext(&ext),
        })
    }

    pub(crate) fn attachments(&mut self, a: &Value) -> R<Value> {
        if let Some(doc_spec) = arg(a, "doc") {
            let i = self.doc(doc_spec)?;
            let top = self.docs[i].top.clone();
            let top_dir = self.top_dir(&top);
            let doc_dir = self.docs[i]
                .id
                .as_deref()
                .and_then(|id| self.tops.folder(&top).and_then(|r| r.store.as_ref()).and_then(|s| s.file_path(id)))
                .and_then(|p| p.parent().map(Path::to_path_buf));
            let doc_path = self.docs[i].path.clone();
            let found = collect_doc_attachments(&self.docs[i].doc, &doc_path, &top_dir, doc_dir.as_deref());
            let items: Vec<Value> = found.iter().map(|item| self.attachment_item_json(item)).collect();
            return Ok(json!({ "doc": doc_path, "attachments": items, "total": items.len() }));
        }

        let candidates: Vec<(String, String, String)> = self
            .scoped_docs(a)?
            .filter(|e| e.meta.kind == DocKind::Doc)
            .map(|e| (e.id.clone(), e.top.clone(), self.label(e)))
            .collect();

        let mut items: Vec<Value> = Vec::new();
        for (id, top, label) in candidates {
            let top_dir = self.top_dir(&top);
            let (doc, doc_dir) = if let Some(open) = self.docs.iter().find(|d| d.id.as_deref() == Some(id.as_str())) {
                let dir = self.tops.folder(&top).and_then(|r| r.store.as_ref()).and_then(|s| s.file_path(&id)).and_then(|p| p.parent().map(Path::to_path_buf));
                (open.doc.clone(), dir)
            } else {
                let Ok(store) = self.lib(&top) else { continue };
                let dir = store.file_path(&id).and_then(|p| p.parent().map(Path::to_path_buf));
                let Ok(doc) = store.load_for_edit(&id, false) else { continue };
                (doc, dir)
            };
            let found = collect_doc_attachments(&doc, &label, &top_dir, doc_dir.as_deref());
            for item in &found {
                items.push(self.attachment_item_json(item));
            }
        }
        Ok(json!({ "attachments": items, "total": items.len() }))
    }

    fn resolve_direct_library_file(&self, target: &str) -> R<PathBuf> {
        let norm = slashes(target.trim());
        let raw_path = Path::new(&norm);
        if has_parent_dir(raw_path) {
            return Err(fail("forbidden", format!("path traversal is not allowed: {target:?}"))
                .hint("pass a library-relative path or DOC#REF from `paw attachments`"));
        }
        if raw_path.is_absolute() {
            return self.validate_attachment_path(raw_path, false);
        }
        if let Some((top_key, rest)) = self.split_top(&norm)?
            && !rest.is_empty()
        {
            let cand = self.top_dir(&top_key).join(&rest);
            if cand.exists() {
                return self.validate_attachment_path(&cand, false);
            }
        }
        if !self.alone {
            let mut hits: Vec<PathBuf> = Vec::new();
            for r in self.tops.folders.iter().filter(|r| r.store.is_some()) {
                let cand = r.path.join(&norm);
                if cand.is_file() {
                    hits.push(cand);
                }
            }
            match hits.len() {
                1 => return self.validate_attachment_path(&hits[0], false),
                n if n > 1 => {
                    return Err(fail("ambiguous", format!("{n} library files match {target:?}"))
                        .hint("prefix the path with the top-level folder name"));
                }
                _ => {}
            }
        }
        Err(fail("not_found", format!("no document or library attachment file matches {target:?}"))
            .hint("use `paw attachments [DOC]` to list available attachments and their #REF"))
    }

    fn split_doc_target(&self, spec: &str) -> Option<(String, Option<String>)> {
        if self.docs.iter().any(|d| d.key == spec || d.path == spec.trim_matches('/')) {
            return Some((spec.to_string(), None));
        }
        if !spec.contains('#') {
            return self.find_entry(spec).ok().map(|_| (spec.to_string(), None));
        }
        if self.find_entry(spec).is_ok() {
            return Some((spec.to_string(), None));
        }
        let cuts: Vec<usize> = spec.match_indices('#').map(|(i, _)| i).collect();
        for &i in cuts.iter().rev() {
            let prefix = &spec[..i];
            if self.docs.iter().any(|d| d.key == prefix || d.path == prefix.trim_matches('/'))
                || self.find_entry(prefix).is_ok()
            {
                let r = spec[i + 1..].trim();
                return Some((prefix.to_string(), (!r.is_empty()).then(|| r.to_string())));
            }
        }
        None
    }

    pub(crate) fn attachment_read(&mut self, a: &Value) -> R<Value> {
        let explicit_doc = arg(a, "doc");
        let raw_target = arg(a, "target").or(explicit_doc).ok_or_else(|| {
            fail("bad_args", "missing attachment target (`target` or `doc`)")
                .hint("pass DOC#REF, DOC, or a relative file path inside the library")
        })?;
        let mut at = arg(a, "at").map(str::to_string);

        let mut resolved_doc_meta: Option<(String, String)> = None;
        let (file_path, display_name) = if let Some((doc_spec, split_ref)) = if explicit_doc.is_some() {
            Some((raw_target.to_string(), None))
        } else {
            self.split_doc_target(raw_target)
        } {
            if at.is_none() {
                at = split_ref;
            }
            let i = self.doc(&doc_spec)?;
            let top = self.docs[i].top.clone();
            let top_dir = self.top_dir(&top);
            let doc_dir = self.docs[i]
                .id
                .as_deref()
                .and_then(|id| self.tops.folder(&top).and_then(|r| r.store.as_ref()).and_then(|s| s.file_path(id)))
                .and_then(|p| p.parent().map(Path::to_path_buf));
            let doc_path = self.docs[i].path.clone();
            let found = collect_doc_attachments(&self.docs[i].doc, &doc_path, &top_dir, doc_dir.as_deref());

            let chosen = if let Some(ref_str) = at.as_deref() {
                let bid = blocks::resolve(&self.docs[i].doc, ref_str)?;
                let want_pin = blocks::pin_of(&self.docs[i].doc, bid).unwrap_or_default();
                let matching: Vec<&FoundAttachment> = found.iter().filter(|f| f.block_ref == want_pin).collect();
                match matching.len() {
                    0 => {
                        return Err(fail("bad_kind", format!("{doc_path}#{want_pin} is not an attachment"))
                            .hint(format!("run `paw attachments {doc_path}` to list attachment refs")));
                    }
                    1 => matching[0],
                    n => {
                        let names = matching.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ");
                        return Err(fail("ambiguous", format!("{doc_path}#{want_pin} contains {n} inline attachments: {names}"))
                            .hint("pass the attachment file's library path directly"));
                    }
                }
            } else {
                match found.len() {
                    0 => {
                        return Err(fail("not_found", format!("{doc_path} has no attachments"))
                            .hint("use `paw attachments` to list attachments across the library"));
                    }
                    1 => &found[0],
                    n => {
                        let refs = found
                            .iter()
                            .map(|f| format!("{} ({})", f.block_ref, f.name))
                            .collect::<Vec<_>>()
                            .join(", ");
                        return Err(fail("ambiguous", format!("{doc_path} has {n} attachments: {refs}"))
                            .hint(format!("specify DOC#REF, e.g. `paw attachment {doc_path}{}` (from `paw attachments`)", found[0].block_ref)));
                    }
                }
            };

            let raw_disk = chosen.disk_path.as_deref().ok_or_else(|| {
                fail("not_found", format!("attachment {:?} has no local file", chosen.name))
            })?;
            let valid = self.validate_attachment_path(raw_disk, chosen.from_file_block)?;
            resolved_doc_meta = Some((doc_path, chosen.block_ref.clone()));
            (valid, chosen.name.clone())
        } else {
            // Propagate ambiguous document match instead of falling through to file lookup.
            if let Err(e) = self.find_entry(raw_target)
                && e.code == "ambiguous"
            {
                return Err(e);
            }
            let valid = self.resolve_direct_library_file(raw_target)?;
            let name = valid
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| raw_target.to_string());
            (valid, name)
        };

        let mut opts = ExtractOptions::default();
        if let Some(mc) = num(a, "max_chars") {
            opts.max_chars = mc;
        }
        opts.page_range = parse_page_range(a.get("pages"))?;
        opts.sheet = arg(a, "sheet").map(str::to_string);

        let size = std::fs::metadata(&file_path).map(|m| m.len()).unwrap_or(0);
        let extracted = extract_path(&file_path, &opts).map_err(|e| fail("parse", format!("{display_name}: {e:#}")))?;

        let mut out = json!({
            "name": display_name,
            "kind": extracted.kind,
            "size": size,
            "text": extracted.text,
            "truncated": extracted.truncated,
            "total_units": extracted.total_units,
            "encoding": extracted.encoding,
            "notice": extracted.notice,
        });
        if let Some((doc, r)) = resolved_doc_meta {
            out["doc"] = json!(doc);
            out["ref"] = json!(r);
        }
        Ok(out)
    }
}

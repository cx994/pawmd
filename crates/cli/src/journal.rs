//! `paw log` / `paw journal`: reverse-chronological monthly research journal
//! operations backed by `fdl_core::journal` and `Core::{ensure_journal_day, append_journal_blocks}`.

use fdl_core::editor::core::Core;
use fdl_core::journal::{JournalResolution, doc_journal_days, is_journal_folder_name, journal_month, normalize_journal_day, resolve_monthly_journal, today_date_string};
use fdl_core::model::Block;
use serde_json::{Value, json};

use crate::blocks;
use crate::fail::{R, fail};
use crate::session::{Pending, Session, arg};

impl Session {
    pub(crate) fn log(&mut self, a: &Value) -> R<Value> {
        let day = match arg(a, "date") {
            Some(raw) => normalize_journal_day(raw)
                .ok_or_else(|| fail("bad_args", format!("date {raw:?}: expected YYYY-MM-DD (a valid calendar date)")))?,
            None => today_date_string(),
        };
        let month = journal_month(&day).unwrap();
        let month_dash = format!("{month}-");
        let (top, _) = self.landing(arg(a, "folder"))?;

        // Reuse a monthly journal already staged earlier in this same `paw run` / `paw batch` transaction.
        let staged_idx = self.docs.iter().position(|d| {
            d.id.is_none()
                && d.top == top
                && matches!(d.kind, "md" | "doc")
                && (d.title.trim() == month
                    || doc_journal_days(&d.doc).iter().any(|x| x.starts_with(&month_dash)))
        });

        let (i, created_doc) = if let Some(idx) = staged_idx {
            (idx, false)
        } else {
            let entries: Vec<_> = self.entries.iter().filter(|e| e.top == top).cloned().collect();
            let resolved = resolve_monthly_journal(&day, entries.iter(), "Journal", |e| {
                if let Some(open) = self.docs.iter().find(|d| d.id.as_deref() == Some(e.id.as_str())) {
                    return Some(open.doc.clone());
                }
                self.tops.store(&top).and_then(|s| s.load(&e.id).ok())
            }).map_err(|e| fail("bad_args", format!("{e:#}")))?;

            match resolved {
                JournalResolution::Ambiguous(paths) => {
                    let labels: Vec<String> = paths.iter().map(|p| self.full_path(&top, p)).collect();
                    return Err(fail("ambiguous", format!("multiple monthly journals for {month}: {}", labels.join(", ")))
                        .hint("keep one monthly journal or move duplicates to trash"));
                }
                JournalResolution::Found(id) => (self.doc(&id)?, false),
                JournalResolution::Missing { folder_id, folder_name } => {
                    let rel = if let Some(fid) = folder_id {
                        self.folder_rel(Some(&fid))
                    } else if let Some(name) = self.pending.iter().find_map(|p| match p {
                        Pending::Mkdir { top: k, name, folder: None, .. } if *k == top && is_journal_folder_name(name) => Some(name.clone()),
                        _ => None,
                    }) {
                        name
                    } else {
                        self.pending.push(Pending::Mkdir { top: top.clone(), name: folder_name.clone(), folder: None, sticky: false });
                        folder_name
                    };
                    let folder_path = self.full_path(&top, &rel);
                    self.create(&json!({ "title": month, "folder": folder_path, "kind": "md" }))?;
                    (self.docs.len() - 1, true)
                }
            }
        };

        let mut new_blocks = match arg(a, "md") {
            Some(md) if !md.trim().is_empty() => {
                let mut b = blocks::from_markdown(md);
                if b.is_empty() {
                    return Err(fail("bad_args", "the Markdown holds no blocks"));
                }
                let (markdown, top_k) = (self.docs[i].kind == "md", self.docs[i].top.clone());
                self.link(&mut b, markdown, &top_k)?;
                b
            }
            _ => vec![],
        };

        let (target, inserted_ids) = if new_blocks.is_empty() {
            let mut core = Core::new(std::mem::take(&mut self.docs[i].doc));
            let res = core.ensure_journal_day(&day).map_err(|e| fail("bad_args", format!("{e:#}")));
            let mutated = core.dirty;
            let d = &mut self.docs[i];
            d.doc = core.doc;
            if d.doc.blocks.is_empty() { d.doc.blocks.push(Block::text("")); }
            if res.is_ok() && mutated { d.dirty = true; }
            (res?, vec![])
        } else {
            let blocks_to_add = std::mem::take(&mut new_blocks);
            self.edit(i, |core| core.append_journal_blocks(&day, blocks_to_add).map_err(|e| fail("bad_args", format!("{e:#}"))))?
        };

        let primary_id = inserted_ids.first().copied().unwrap_or(target.body_id);
        let block_ref = blocks::pin_of(&self.docs[i].doc, primary_id).unwrap_or_default();
        let heading_ref = blocks::pin_of(&self.docs[i].doc, target.heading_id).unwrap_or_default();

        Ok(json!({
            "path": self.docs[i].path,
            "date": day,
            "month": month,
            "ref": block_ref,
            "heading_ref": heading_ref,
            "created_doc": created_doc,
            "created_section": target.created_section,
            "appended": inserted_ids.len(),
        }))
    }
}

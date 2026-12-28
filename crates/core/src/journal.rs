//! Monthly reverse-chronological research journal: date/heading primitives,
//! candidate resolution with multi-device split-journal ambiguity protection.

use std::collections::HashSet;

use crate::model::{Block, BlockId, BlockKind, Document};
use crate::stickies::{TOP_ROW, is_document, is_root_parent};
use crate::store::Entry;

/// Recognized root journal folder names, in preference order when multiple exist.
pub const JOURNAL_FOLDERS: &[&str] = &["日记", "Journal", "实验日志"];

/// Result of ensuring or focusing a `## YYYY-MM-DD` daily section in `Core`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalDayTarget {
    pub heading_id: BlockId,
    pub body_id: BlockId,
    pub created_section: bool,
}

/// Resolution of the active monthly journal document for a given date within one top-level library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalResolution {
    /// Uniquely resolved existing monthly journal entry ID.
    Found(String),
    /// No monthly journal exists yet for this month; create `YYYY-MM.md` in `folder_id` or `folder_name`.
    Missing { folder_id: Option<String>, folder_name: String },
    /// Multiple active monthly journals match without a unique `## YYYY-MM-DD` anchor; fail closed.
    Ambiguous(Vec<String>),
}

/// Rank of a folder name in `JOURNAL_FOLDERS` (case-insensitive for ASCII).
pub fn journal_folder_rank(name: &str) -> Option<usize> {
    let name = name.trim();
    JOURNAL_FOLDERS.iter().position(|f| name.eq_ignore_ascii_case(f))
}

/// Whether `name` matches any recognized root journal folder name.
pub fn is_journal_folder_name(name: &str) -> bool {
    journal_folder_rank(name).is_some()
}

/// Today's local date as `"YYYY-MM-DD"`.
pub fn today_date_string() -> String {
    let (y, m, d, _, _) = crate::time::civil(crate::time::now());
    format!("{y:04}-{m:02}-{d:02}")
}

/// Strictly validates an ISO-like `YYYY-MM-DD` calendar date (4 ASCII digits year,
/// `1..=12` month, `1..=days_in_month(y, m)` day) and returns canonical `"YYYY-MM-DD"`.
pub fn normalize_journal_day(s: &str) -> Option<String> {
    let s = s.trim();
    let mut parts = s.split('-');
    let ys = parts.next()?;
    let ms = parts.next()?;
    let ds = parts.next()?;
    if parts.next().is_some() { return None; }
    if ys.len() != 4 || !ys.bytes().all(|b| b.is_ascii_digit()) { return None; }
    if !(1..=2).contains(&ms.len()) || !ms.bytes().all(|b| b.is_ascii_digit()) { return None; }
    if !(1..=2).contains(&ds.len()) || !ds.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let y: i64 = ys.parse().ok()?;
    let m: u32 = ms.parse().ok()?;
    let d: u32 = ds.parse().ok()?;
    if !(1..=12).contains(&m) || d == 0 || d > crate::time::days_in_month(y, m) { return None; }
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Validates `day` and returns its canonical `"YYYY-MM"` month key.
pub fn journal_month(day: &str) -> Option<String> {
    normalize_journal_day(day).map(|d| d[..7].to_string())
}

/// Returns `Some("YYYY-MM-DD")` iff `block` is an exact `## YYYY-MM-DD` level-2 heading.
pub fn block_day_heading(block: &Block) -> Option<String> {
    match block.kind {
        BlockKind::Heading { level: 2, .. } => normalize_journal_day(block.text.text.trim()),
        _ => None,
    }
}

/// Collects all top-level `## YYYY-MM-DD` heading dates in `doc.blocks`, in document order.
pub fn doc_journal_days(doc: &Document) -> Vec<String> {
    doc.blocks.iter().filter_map(block_day_heading).collect()
}

fn folder_name(e: &Entry) -> &str {
    e.meta.folder.as_deref().unwrap_or(e.title.as_str())
}

fn is_root_journal_folder(e: &Entry) -> bool {
    !e.id.starts_with(TOP_ROW)
        && e.meta.folder.is_some()
        && !e.meta.local()
        && is_root_parent(e.meta.parent.as_deref())
        && is_journal_folder_name(folder_name(e))
}

fn file_stem(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if let Some((stem, ext)) = name.rsplit_once('.')
        && (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("xml"))
    {
        return stem;
    }
    name
}

fn candidate_label(e: &Entry) -> String {
    if !e.meta.rel.is_empty() { e.meta.rel.clone() } else { e.title.clone() }
}

/// Fast metadata-only check for sidebar highlighting: true when `entry` is a document
/// sitting inside a root journal folder of the same top-level library whose title or
/// file stem matches `month` (`"YYYY-MM"`).
pub fn is_monthly_journal_entry(entry: &Entry, month: &str, entries: &[Entry]) -> bool {
    if !is_document(entry) { return false; }
    let Some(parent_id) = entry.meta.parent.as_deref() else { return false };
    let title_match = entry.title.trim() == month || file_stem(&entry.meta.rel) == month;
    if !title_match { return false; }
    entries.iter().any(|f| f.id == parent_id && f.top == entry.top && is_root_journal_folder(f))
}

/// Resolves the monthly journal document for `day` (`YYYY-MM-DD`) among active entries
/// of a single top-level library.
pub fn resolve_monthly_journal<'a>(
    day: &str,
    entries: impl IntoIterator<Item = &'a Entry>,
    default_folder_name: &str,
    mut load_doc: impl FnMut(&Entry) -> Option<Document>,
) -> anyhow::Result<JournalResolution> {
    let day = normalize_journal_day(day).ok_or_else(|| anyhow::anyhow!("invalid journal date: {day}"))?;
    let month = &day[..7];
    let month_dash = format!("{month}-");
    let year: i64 = day[..4].parse().unwrap_or(0);
    let mon: u32 = day[5..7].parse().unwrap_or(0);
    let short_month_dash = format!("{year:04}-{mon}-");

    let all: Vec<&'a Entry> = entries.into_iter().collect();

    // Locate all root journal folders and pick the preferred existing one.
    let mut root_folders: Vec<&'a Entry> = all.iter().copied().filter(|e| is_root_journal_folder(e)).collect();
    root_folders.sort_by(|a, b| {
        journal_folder_rank(folder_name(a))
            .cmp(&journal_folder_rank(folder_name(b)))
            .then_with(|| a.meta.rel.cmp(&b.meta.rel))
            .then_with(|| a.id.cmp(&b.id))
    });
    let journal_folder_ids: HashSet<&str> = root_folders.iter().map(|e| e.id.as_str()).collect();
    let preferred_folder = root_folders.first().copied();

    struct Candidate<'a> {
        entry: &'a Entry,
        days: Option<Vec<String>>,
    }

    let mut candidates: Vec<Candidate<'a>> = vec![];
    for &e in &all {
        if !is_document(e) { continue; }
        let in_journal_folder = e.meta.parent.as_deref().is_some_and(|p| journal_folder_ids.contains(p));
        let path_match = in_journal_folder && (e.title.trim() == month || file_stem(&e.meta.rel) == month);
        if path_match {
            candidates.push(Candidate { entry: e, days: None });
            continue;
        }
        // Only parse documents outside journal folder (or renamed inside it) when their plain text
        // could contain a heading for this month, or when plain text was not pre-populated.
        let body_may_match = e.body.is_empty()
            || e.body.contains(&month_dash)
            || e.body.contains(&short_month_dash);
        if !body_may_match { continue; }
        if let Some(doc) = load_doc(e) {
            let days = doc_journal_days(&doc);
            if days.iter().any(|d| d.starts_with(&month_dash)) {
                candidates.push(Candidate { entry: e, days: Some(days) });
            }
        }
    }

    match candidates.len() {
        0 => Ok(JournalResolution::Missing {
            folder_id: preferred_folder.map(|f| f.id.clone()),
            folder_name: preferred_folder.map(|f| folder_name(f).to_string()).unwrap_or_else(|| default_folder_name.to_string()),
        }),
        1 => Ok(JournalResolution::Found(candidates[0].entry.id.clone())),
        _ => {
            let mut exact: Vec<&'a Entry> = vec![];
            for c in &mut candidates {
                let days = match &c.days {
                    Some(d) => d.as_slice(),
                    None => {
                        let loaded = load_doc(c.entry).map(|doc| doc_journal_days(&doc)).unwrap_or_default();
                        c.days = Some(loaded);
                        c.days.as_deref().unwrap()
                    }
                };
                if days.iter().any(|d| d == &day) {
                    exact.push(c.entry);
                }
            }
            if exact.len() == 1 {
                return Ok(JournalResolution::Found(exact[0].id.clone()));
            }
            let mut labels: Vec<String> = candidates.iter().map(|c| candidate_label(c.entry)).collect();
            labels.sort();
            Ok(JournalResolution::Ambiguous(labels))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::core::Core;
    use crate::model::{Block, BlockKind, Document, RichText};
    use crate::store::{DocKind, Meta};

    fn folder_entry(id: &str, name: &str, parent: Option<&str>) -> Entry {
        Entry {
            id: id.into(),
            meta: Meta {
                folder: Some(name.into()),
                parent: parent.map(str::to_string),
                rel: name.into(),
                ..Default::default()
            },
            title: name.into(),
            icon: None,
            body: Default::default(),
            reminders: vec![],
            tasks: vec![],
            links: vec![],
            tags: vec![],
            note: None,
            top: "t1".into(),
        }
    }

    fn doc_entry(id: &str, title: &str, rel: &str, parent: Option<&str>, body: &str) -> Entry {
        Entry {
            id: id.into(),
            meta: Meta {
                parent: parent.map(str::to_string),
                rel: rel.into(),
                kind: DocKind::Doc,
                markdown: rel.ends_with(".md"),
                ..Default::default()
            },
            title: title.into(),
            icon: None,
            body: body.into(),
            reminders: vec![],
            tasks: vec![],
            links: vec![],
            tags: vec![],
            note: None,
            top: "t1".into(),
        }
    }

    fn h2(text: &str) -> Block {
        Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain(text))
    }

    #[test]
    fn normalize_validates_calendar_dates() {
        assert_eq!(normalize_journal_day("2026-12-28").as_deref(), Some("2026-12-28"));
        assert_eq!(normalize_journal_day(" 2024-2-29 ").as_deref(), Some("2024-02-29"));
        assert_eq!(normalize_journal_day("2000-02-29").as_deref(), Some("2000-02-29"));
        assert_eq!(journal_month("2026-1-5").as_deref(), Some("2026-01"));

        for bad in ["", "2026-02-29", "2026-02-30", "1900-02-29", "2026-13-01", "2026-00-10", "2026-12-00", "26-12-28", "2026/12/28", "2026-12-28 extra", "2026-12", "2026-12-001"] {
            assert_eq!(normalize_journal_day(bad), None, "should reject {bad:?}");
        }
    }

    #[test]
    fn block_day_heading_matches_exact_h2_only() {
        assert_eq!(block_day_heading(&h2("2026-12-28")).as_deref(), Some("2026-12-28"));
        assert_eq!(block_day_heading(&h2("2026-12-5")).as_deref(), Some("2026-12-05"));
        assert_eq!(block_day_heading(&h2("2026-12-28 Notes")), None);
        assert_eq!(block_day_heading(&Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("2026-12-28"))), None);
        assert_eq!(block_day_heading(&Block::new(BlockKind::Heading { level: 3, seq_auto: false }, RichText::plain("2026-12-28"))), None);
        assert_eq!(block_day_heading(&Block::text("2026-12-28")), None);
    }

    #[test]
    fn ensure_journal_day_orders_unfolds_and_undoes_cleanly() {
        let mut core = Core::new(Document::default());
        // Blank doc: replaces single empty paragraph cleanly with H2 + empty body.
        let t1 = core.ensure_journal_day("2026-12-27").unwrap();
        assert!(t1.created_section);
        assert_eq!(core.doc.blocks.len(), 2);
        assert_eq!(doc_journal_days(&core.doc), ["2026-12-27"]);
        assert_eq!(core.sel.head.block, t1.body_id);

        core.insert_text("Yesterday note");
        core.break_coalescing();

        // Newer date prepends at index 0.
        let t2 = core.ensure_journal_day("2026-12-28").unwrap();
        assert!(t2.created_section);
        assert_eq!(doc_journal_days(&core.doc), ["2026-12-28", "2026-12-27"]);
        assert_eq!(core.doc.blocks[0].id, t2.heading_id);
        assert_eq!(core.doc.blocks[1].id, t2.body_id);

        // Older date (backfill / clock skew) inserts in strictly descending order.
        let t3 = core.ensure_journal_day("2026-12-25").unwrap();
        assert!(t3.created_section);
        assert_eq!(doc_journal_days(&core.doc), ["2026-12-28", "2026-12-27", "2026-12-25"]);

        let t4 = core.ensure_journal_day("2026-12-26").unwrap();
        assert!(t4.created_section);
        assert_eq!(doc_journal_days(&core.doc), ["2026-12-28", "2026-12-27", "2026-12-26", "2026-12-25"]);

        // Single undo reverts 2026-12-26 while preserving earlier history.
        assert!(core.undo());
        assert_eq!(doc_journal_days(&core.doc), ["2026-12-28", "2026-12-27", "2026-12-25"]);

        // Focusing an existing folded day unfolds it without duplicating or adding an undo step.
        let h27_idx = core.doc.blocks.iter().position(|b| block_day_heading(b).as_deref() == Some("2026-12-27")).unwrap();
        core.doc.blocks[h27_idx].folded = true;
        let t_existing = core.ensure_journal_day("2026-12-27").unwrap();
        assert!(!t_existing.created_section);
        assert!(!core.doc.blocks[h27_idx].folded);
        assert_eq!(core.sel.head.block, t_existing.body_id);
        assert_eq!(doc_journal_days(&core.doc), ["2026-12-28", "2026-12-27", "2026-12-25"]);
        // Next undo reverts 2026-12-25 directly (no extra checkpoint was pushed by focusing 2026-12-27).
        assert!(core.undo());
        assert_eq!(doc_journal_days(&core.doc), ["2026-12-28", "2026-12-27"]);
    }

    #[test]
    fn append_journal_blocks_replaces_placeholder_appends_at_section_end_and_undoes_in_one_step() {
        let mut core = Core::new(Document::default());
        let (t1, ids1) = core.append_journal_blocks("2026-12-27", vec![Block::text("First run")]).unwrap();
        assert!(t1.created_section);
        assert_eq!(ids1.len(), 1);
        assert_eq!(core.doc.blocks.len(), 2);
        assert_eq!(core.doc.blocks[1].text.text, "First run");

        // Ensure 2026-12-28 with empty placeholder, then append replaces placeholder.
        let _ = core.ensure_journal_day("2026-12-28").unwrap();
        assert_eq!(core.doc.blocks[1].text.text, "");
        let (t2, ids2) = core.append_journal_blocks("2026-12-28", vec![Block::text("Morning")]).unwrap();
        assert!(!t2.created_section);
        assert_eq!(ids2.len(), 1);
        assert_eq!(core.doc.blocks[1].text.text, "Morning");
        assert_eq!(block_day_heading(&core.doc.blocks[2]).as_deref(), Some("2026-12-27"));

        // Subsequent append lands at end of 2026-12-28, before 2026-12-27.
        let (_, ids3) = core.append_journal_blocks("2026-12-28", vec![Block::text("Afternoon"), Block::text("Evening")]).unwrap();
        assert_eq!(ids3.len(), 2);
        let texts: Vec<&str> = core.doc.blocks.iter().map(|b| b.text.text.as_str()).collect();
        assert_eq!(texts, ["2026-12-28", "Morning", "Afternoon", "Evening", "2026-12-27", "First run"]);

        // One undo reverts the whole multi-block append.
        assert!(core.undo());
        let texts: Vec<&str> = core.doc.blocks.iter().map(|b| b.text.text.as_str()).collect();
        assert_eq!(texts, ["2026-12-28", "Morning", "2026-12-27", "First run"]);

        // Creating section + appending blocks in one call also undoes in a single step.
        let (t4, ids4) = core.append_journal_blocks("2026-12-26", vec![Block::text("Backfill A"), Block::text("Backfill B")]).unwrap();
        assert!(t4.created_section);
        assert_eq!(ids4.len(), 2);
        assert_eq!(doc_journal_days(&core.doc), ["2026-12-28", "2026-12-27", "2026-12-26"]);
        assert!(core.undo());
        assert_eq!(doc_journal_days(&core.doc), ["2026-12-28", "2026-12-27"]);
    }

    #[test]
    fn resolve_monthly_journal_handles_renamed_split_and_ambiguous() {
        // Renamed / moved document recognized by ## YYYY-MM-DD heading.
        let moved = doc_entry("d1", "Lab Notes Dec", "Research/Lab Notes Dec.md", None, "2026-12-20");
        let moved_doc = Document { blocks: vec![h2("2026-12-20"), Block::text("ok")], ..Default::default() };
        let res = resolve_monthly_journal("2026-12-28", [&moved], "Journal", |e| (e.id == "d1").then(|| moved_doc.clone())).unwrap();
        assert_eq!(res, JournalResolution::Found("d1".into()));

        // Split conflict: uniquely 1 candidate has ## 2026-12-28 -> resolves to it.
        let jf = folder_entry("f1", "Journal", Some("top:t1"));
        let a = doc_entry("da", "2026-12", "Journal/2026-12.md", Some("f1"), "2026-12-28");
        let b = doc_entry("db", "2026-12 (conflict)", "Journal/2026-12 (conflict).md", Some("f1"), "2026-12-27");
        let doc_a = Document { blocks: vec![h2("2026-12-28"), Block::text("a")], ..Default::default() };
        let doc_b = Document { blocks: vec![h2("2026-12-27"), Block::text("b")], ..Default::default() };
        let entries = [jf.clone(), a.clone(), b.clone()];
        let res = resolve_monthly_journal("2026-12-28", entries.iter(), "Journal", |e| match e.id.as_str() {
            "da" => Some(doc_a.clone()),
            "db" => Some(doc_b.clone()),
            _ => None,
        }).unwrap();
        assert_eq!(res, JournalResolution::Found("da".into()));

        // Split conflict without unique today anchor -> Ambiguous.
        let res = resolve_monthly_journal("2026-12-29", entries.iter(), "Journal", |e| match e.id.as_str() {
            "da" => Some(doc_a.clone()),
            "db" => Some(doc_b.clone()),
            _ => None,
        }).unwrap();
        assert_eq!(res, JournalResolution::Ambiguous(vec!["Journal/2026-12 (conflict).md".into(), "Journal/2026-12.md".into()]));

        // Missing prefers existing 日记 over Journal, and ignores synthetic top: row.
        let top_row = folder_entry("top:t1", "Journal", None);
        let f_en = folder_entry("f_en", "Journal", Some("top:t1"));
        let f_zh = folder_entry("f_zh", "日记", Some("top:t1"));
        let res = resolve_monthly_journal("2026-12-28", [&top_row, &f_en, &f_zh], "Journal", |_| None).unwrap();
        assert_eq!(res, JournalResolution::Missing { folder_id: Some("f_zh".into()), folder_name: "日记".into() });
    }
}

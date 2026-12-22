//! Slide deck grouping for fullscreen presentation mode.
//! Slides are separated ONLY by explicit `BlockKind::SlideBreak` blocks
//! (never by regular `BlockKind::Divider` / `---` horizontal rules).

use crate::model::{Block, BlockId, BlockKind, Document, RichText};

#[derive(Clone, Debug, PartialEq)]
pub struct Slide {
    pub index: usize,
    pub blocks: Vec<Block>,
    pub show_title: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlideDeck {
    pub title: RichText,
    pub icon: Option<String>,
    pub slides: Vec<Slide>,
}

impl SlideDeck {
    /// Group the document's top-level blocks into slides separated by `BlockKind::SlideBreak`.
    pub fn from_document(doc: &Document) -> Self {
        let mut slides = vec![];
        let mut cur = vec![];
        for b in &doc.blocks {
            if matches!(b.kind, BlockKind::SlideBreak) {
                let idx = slides.len();
                slides.push(Slide { index: idx, blocks: std::mem::take(&mut cur), show_title: idx == 0 });
            } else {
                cur.push(b.clone());
            }
        }
        let idx = slides.len();
        slides.push(Slide { index: idx, blocks: cur, show_title: idx == 0 });
        SlideDeck {
            title: doc.title.clone(),
            icon: doc.icon.clone(),
            slides,
        }
    }

    pub fn len(&self) -> usize { self.slides.len() }
    pub fn is_empty(&self) -> bool { self.slides.is_empty() }
}

/// A note or action item captured on a specific slide during presentation mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlideNoteEntry {
    pub slide_index: usize,
    pub text: String,
    pub is_todo: bool,
    pub done: bool,
}

/// Short human-readable summary of a slide (first heading or non-empty text block).
pub fn slide_summary(deck: &SlideDeck, slide_index: usize) -> Option<String> {
    let slide = deck.slides.get(slide_index)?;
    if slide.show_title && !deck.title.text.trim().is_empty() {
        return Some(truncate_chars(deck.title.text.trim(), 36));
    }
    for b in &slide.blocks {
        if matches!(b.kind, BlockKind::Heading { .. }) && !b.text.text.trim().is_empty() {
            return Some(truncate_chars(b.text.text.trim(), 36));
        }
    }
    for b in &slide.blocks {
        let t = b.text.text.trim();
        if !t.is_empty() {
            return Some(truncate_chars(t, 36));
        }
    }
    None
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        if ch == '\n' || ch == '\r' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn slide_group_heading(deck: &SlideDeck, slide_index: usize, english: bool) -> String {
    let page = slide_index + 1;
    match slide_summary(deck, slide_index) {
        Some(sum) if english => format!("Slide {page} · {sum}"),
        Some(sum) => format!("第 {page} 页 · {sum}"),
        None if english => format!("Slide {page}"),
        None => format!("第 {page} 页"),
    }
}

/// Build document blocks grouped by slide for appending presentation notes into the source document.
pub fn build_presentation_note_blocks(
    deck: &SlideDeck,
    notes: &[SlideNoteEntry],
    include_section_header: bool,
    english: bool,
) -> Vec<Block> {
    let mut by_slide: std::collections::BTreeMap<usize, Vec<&SlideNoteEntry>> = std::collections::BTreeMap::new();
    for n in notes {
        if !n.text.trim().is_empty() {
            by_slide.entry(n.slide_index).or_default().push(n);
        }
    }
    if by_slide.is_empty() {
        return vec![];
    }

    let mut out = Vec::new();
    if include_section_header {
        out.push(Block::new(BlockKind::Divider, RichText::default()));
        let title = if english { "Presentation Notes" } else { "演示笔记" };
        out.push(Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain(title)));
    }
    for (slide_idx, entries) in by_slide {
        let heading = slide_group_heading(deck, slide_idx, english);
        out.push(Block::new(BlockKind::Heading { level: 3, seq_auto: false }, RichText::plain(&heading)));
        for entry in entries {
            let lines: Vec<&str> = entry.text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            let Some((&first, rest)) = lines.split_first() else { continue };
            let kind = if entry.is_todo {
                BlockKind::Todo { done: entry.done }
            } else {
                BlockKind::Bullet
            };
            let mut blk = Block::new(kind, RichText::plain(first));
            for cont in rest {
                blk.children.push(Block::text(cont));
            }
            out.push(blk);
        }
    }
    out
}

/// Format presentation notes grouped by slide as plain Markdown for clipboard copy.
pub fn format_presentation_notes_markdown(deck: &SlideDeck, notes: &[SlideNoteEntry], english: bool) -> String {
    let mut by_slide: std::collections::BTreeMap<usize, Vec<&SlideNoteEntry>> = std::collections::BTreeMap::new();
    for n in notes {
        if !n.text.trim().is_empty() {
            by_slide.entry(n.slide_index).or_default().push(n);
        }
    }
    if by_slide.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push_str(if english { "## Presentation Notes\n" } else { "## 演示笔记\n" });
    for (slide_idx, entries) in by_slide {
        out.push('\n');
        out.push_str("### ");
        out.push_str(&slide_group_heading(deck, slide_idx, english));
        out.push('\n');
        for entry in entries {
            let lines: Vec<&str> = entry.text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            let Some((&first, rest)) = lines.split_first() else { continue };
            let prefix = if entry.is_todo {
                if entry.done { "- [x] " } else { "- [ ] " }
            } else {
                "- "
            };
            out.push_str(prefix);
            out.push_str(first);
            out.push('\n');
            for cont in rest {
                out.push_str("  ");
                out.push_str(cont);
                out.push('\n');
            }
        }
    }
    out
}

/// Which 0-based slide contains `target` (searches descendants and table cells).
/// Returns 0 for the document title or if `target` is not found.
pub fn slide_index_for_block(doc: &Document, target: BlockId) -> usize {
    let mut slide = 0usize;
    for b in &doc.blocks {
        if matches!(b.kind, BlockKind::SlideBreak) {
            if b.id == target {
                return slide + 1;
            }
            slide += 1;
            continue;
        }
        if contains_block(b, target) {
            return slide;
        }
    }
    0
}

/// 1-based page number of the slide started by a `SlideBreak` block (e.g. first break starts Slide 2).
pub fn slide_number_of_break(doc: &Document, id: BlockId) -> Option<usize> {
    let mut n = 1usize;
    for b in &doc.blocks {
        if matches!(b.kind, BlockKind::SlideBreak) {
            n += 1;
            if b.id == id {
                return Some(n);
            }
        }
    }
    None
}

fn contains_block(b: &Block, target: BlockId) -> bool {
    if b.id == target {
        return true;
    }
    if b.children.iter().any(|c| contains_block(c, target)) {
        return true;
    }
    if let BlockKind::Table(t) = &b.kind {
        for cell in t.rows.iter().flatten() {
            if cell.blocks.iter().any(|c| contains_block(c, target)) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_only_on_slide_break_not_divider() {
        let mut doc = Document::default();
        doc.title = RichText::plain("Deck");
        let b1 = Block::text("Slide 1");
        let div = Block::new(BlockKind::Divider, RichText::default());
        let b2 = Block::text("Still Slide 1");
        let brk = Block::new(BlockKind::SlideBreak, RichText::default());
        let b3 = Block::text("Slide 2");
        let (id1, id2, id_brk, id3) = (b1.id, b2.id, brk.id, b3.id);
        doc.blocks = vec![b1, div, b2, brk, b3];

        let deck = SlideDeck::from_document(&doc);
        assert_eq!(deck.len(), 2);
        assert_eq!(deck.slides[0].blocks.len(), 3);
        assert!(deck.slides[0].show_title);
        assert_eq!(deck.slides[1].blocks.len(), 1);
        assert!(!deck.slides[1].show_title);

        assert_eq!(slide_index_for_block(&doc, id1), 0);
        assert_eq!(slide_index_for_block(&doc, id2), 0);
        assert_eq!(slide_index_for_block(&doc, id_brk), 1);
        assert_eq!(slide_index_for_block(&doc, id3), 1);
        assert_eq!(slide_number_of_break(&doc, id_brk), Some(2));
    }

    #[test]
    fn builds_grouped_presentation_note_blocks_and_markdown() {
        let mut doc = Document::default();
        doc.title = RichText::plain("Weekly Lab");
        let b1 = Block::text("Intro");
        let brk = Block::new(BlockKind::SlideBreak, RichText::default());
        let h2 = Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("Ablation"));
        doc.blocks = vec![b1, brk, h2];
        let deck = SlideDeck::from_document(&doc);

        let notes = vec![
            SlideNoteEntry { slide_index: 1, text: "Check learning rate\nTry 1e-4".into(), is_todo: true, done: false },
            SlideNoteEntry { slide_index: 0, text: "Clarify baseline".into(), is_todo: false, done: false },
            SlideNoteEntry { slide_index: 1, text: "   ".into(), is_todo: false, done: false },
        ];
        let blocks = build_presentation_note_blocks(&deck, &notes, true, false);
        assert_eq!(blocks.len(), 6);
        assert!(matches!(blocks[0].kind, BlockKind::Divider));
        assert!(matches!(blocks[1].kind, BlockKind::Heading { level: 2, .. }));
        assert_eq!(blocks[2].text.text, "第 1 页 · Weekly Lab");
        assert!(matches!(blocks[3].kind, BlockKind::Bullet));
        assert_eq!(blocks[4].text.text, "第 2 页 · Ablation");
        assert!(matches!(blocks[5].kind, BlockKind::Todo { done: false }));
        assert_eq!(blocks[5].children.len(), 1);
        assert_eq!(blocks[5].children[0].text.text, "Try 1e-4");

        let md = format_presentation_notes_markdown(&deck, &notes, true);
        assert!(md.contains("## Presentation Notes"));
        assert!(md.contains("### Slide 1 · Weekly Lab"));
        assert!(md.contains("- Clarify baseline"));
        assert!(md.contains("- [ ] Check learning rate"));
        assert!(md.contains("  Try 1e-4"));
    }
}

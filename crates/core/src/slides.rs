//! Slide deck grouping for fullscreen presentation mode.
//! Slides are separated ONLY by explicit `BlockKind::SlideBreak` blocks
//! (never by regular `BlockKind::Divider` / `---` horizontal rules).

use crate::model::{Block, BlockId, BlockKind, Document, RichText};
use std::collections::HashSet;

/// The heading displayed in the top-left corner of a slide.
#[derive(Clone, Debug, PartialEq)]
pub struct SlideHeader {
    /// `Some(id)` when promoted from a leading H1 block on this slide (so the slide
    /// body avoids duplicating it and folding it hides its section); `None` when
    /// synced from a mid-slide H1, inherited from an earlier slide's H1, or falling
    /// back to the document title.
    pub block_id: Option<BlockId>,
    pub text: RichText,
    /// `true` when falling back to `Document::title` because no H1 has appeared yet.
    pub is_doc_title: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Slide {
    pub index: usize,
    pub blocks: Vec<Block>,
    pub show_title: bool,
    pub header_h1: Option<SlideHeader>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlideDeck {
    pub title: RichText,
    pub icon: Option<String>,
    pub slides: Vec<Slide>,
}

fn is_blank_placeholder(b: &Block) -> bool {
    matches!(b.kind, BlockKind::Text) && b.text.text.trim().is_empty() && b.children.is_empty()
}

fn is_non_empty_h1(b: &Block) -> bool {
    matches!(b.kind, BlockKind::Heading { level: 1, .. }) && !b.text.text.trim().is_empty()
}

fn build_slide(idx: usize, blocks: Vec<Block>, doc_title: &RichText, running_h1: &mut Option<RichText>) -> Slide {
    let first_non_blank = blocks.iter().find(|b| !is_blank_placeholder(b));
    let header_h1 = if let Some(b) = first_non_blank.filter(|b| is_non_empty_h1(b)) {
        Some(SlideHeader { block_id: Some(b.id), text: b.text.clone(), is_doc_title: false })
    } else if let Some(b) = blocks.iter().find(|b| is_non_empty_h1(b)) {
        Some(SlideHeader { block_id: None, text: b.text.clone(), is_doc_title: false })
    } else if let Some(text) = running_h1.clone() {
        Some(SlideHeader { block_id: None, text, is_doc_title: false })
    } else if !doc_title.text.trim().is_empty() {
        Some(SlideHeader { block_id: None, text: doc_title.clone(), is_doc_title: true })
    } else {
        None
    };
    for b in &blocks {
        if is_non_empty_h1(b) {
            *running_h1 = Some(b.text.clone());
        }
    }
    Slide { index: idx, blocks, show_title: idx == 0, header_h1 }
}

impl SlideDeck {
    /// Group the document's top-level blocks into slides separated by `BlockKind::SlideBreak`.
    pub fn from_document(doc: &Document) -> Self {
        let mut slides = vec![];
        let mut cur = vec![];
        let mut running_h1 = None;
        for b in &doc.blocks {
            if matches!(b.kind, BlockKind::SlideBreak) {
                let idx = slides.len();
                slides.push(build_slide(idx, std::mem::take(&mut cur), &doc.title, &mut running_h1));
            } else {
                cur.push(b.clone());
            }
        }
        let idx = slides.len();
        slides.push(build_slide(idx, cur, &doc.title, &mut running_h1));
        SlideDeck {
            title: doc.title.clone(),
            icon: doc.icon.clone(),
            slides,
        }
    }

    pub fn len(&self) -> usize { self.slides.len() }
    pub fn is_empty(&self) -> bool { self.slides.is_empty() }
}

/// Collect block IDs that are already folded in the source document so presentation
/// mode starts from the same fold state without mutating the document.
pub fn collect_initial_folded(blocks: &[Block]) -> HashSet<BlockId> {
    let mut out = HashSet::new();
    fn walk(blocks: &[Block], out: &mut HashSet<BlockId>) {
        for b in blocks {
            if b.folded {
                out.insert(b.id);
            }
            walk(&b.children, out);
        }
    }
    walk(blocks, &mut out);
    out
}

/// Visible indices in a sibling slice under presentation-mode heading folding:
/// a folded heading hides following siblings until the next heading of the same
/// or higher level.
pub fn visible_sibling_indices(siblings: &[Block], folded: &HashSet<BlockId>) -> Vec<usize> {
    let mut out = Vec::with_capacity(siblings.len());
    let mut hide_below: Option<u8> = None;
    for (i, b) in siblings.iter().enumerate() {
        if let Some(level) = hide_below {
            match b.kind {
                BlockKind::Heading { level: l, .. } if l <= level => hide_below = None,
                _ => continue,
            }
        }
        out.push(i);
        if let BlockKind::Heading { level, .. } = b.kind
            && folded.contains(&b.id)
        {
            hide_below = Some(level);
        }
    }
    out
}

/// How many non-blank direct children / following section blocks would be hidden when `siblings[index]` is folded.
pub fn foldable_hidden_count(siblings: &[Block], index: usize) -> usize {
    let Some(b) = siblings.get(index) else { return 0 };
    match &b.kind {
        BlockKind::Heading { level, .. } => {
            let following = siblings[index + 1..]
                .iter()
                .take_while(|s| !matches!(s.kind, BlockKind::Heading { level: l, .. } if l <= *level))
                .filter(|s| !is_blank_placeholder(s))
                .count();
            let kids = b.children.iter().filter(|c| !is_blank_placeholder(c)).count();
            kids + following
        }
        BlockKind::Text | BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. }
        | BlockKind::Callout { .. } | BlockKind::Quote => {
            b.children.iter().filter(|c| !is_blank_placeholder(c)).count()
        }
        _ => 0,
    }
}

/// Whether `siblings[index]` supports collapsing/expanding in presentation mode.
pub fn block_can_fold(siblings: &[Block], index: usize) -> bool {
    let Some(b) = siblings.get(index) else { return false };
    match &b.kind {
        BlockKind::Code { .. } | BlockKind::HtmlEmbed(_) => true,
        _ => foldable_hidden_count(siblings, index) > 0,
    }
}

/// Return `(header_h1_fold_id, body_fold_ids)` for all foldable blocks on `slide`.
pub fn slide_foldable_ids(slide: &Slide) -> (Option<BlockId>, Vec<BlockId>) {
    let header_id = slide.header_h1.as_ref().and_then(|h| h.block_id);
    let mut header_foldable = None;
    let mut body = Vec::new();
    fn walk(list: &[Block], header_id: Option<BlockId>, header_foldable: &mut Option<BlockId>, body: &mut Vec<BlockId>) {
        for i in 0..list.len() {
            let b = &list[i];
            if block_can_fold(list, i) {
                if Some(b.id) == header_id {
                    *header_foldable = Some(b.id);
                } else {
                    body.push(b.id);
                }
            }
            if matches!(b.kind, BlockKind::Grid) {
                for col in &b.children {
                    walk(&col.children, header_id, header_foldable, body);
                }
            } else {
                walk(&b.children, header_id, header_foldable, body);
            }
        }
    }
    walk(&slide.blocks, header_id, &mut header_foldable, &mut body);
    (header_foldable, body)
}

/// Whether the interactive body of an `HtmlEmbed` block `target` is currently visible
/// (neither hidden by an ancestor/heading fold nor collapsed itself).
pub fn is_html_body_visible_in_slide(slide: &Slide, target: BlockId, folded: &HashSet<BlockId>) -> bool {
    fn walk(list: &[Block], target: BlockId, folded: &HashSet<BlockId>) -> bool {
        for idx in visible_sibling_indices(list, folded) {
            let b = &list[idx];
            if b.id == target {
                return !folded.contains(&b.id);
            }
            if matches!(b.kind, BlockKind::Grid) {
                for col in &b.children {
                    if walk(&col.children, target, folded) {
                        return true;
                    }
                }
            } else if !folded.contains(&b.id) && walk(&b.children, target, folded) {
                return true;
            }
        }
        false
    }
    walk(&slide.blocks, target, folded)
}

/// Count visible and expanded `HtmlEmbed` blocks on `slide` for dynamic slide height sizing.
pub fn count_visible_unfolded_html(slide: &Slide, folded: &HashSet<BlockId>) -> usize {
    fn walk(list: &[Block], folded: &HashSet<BlockId>) -> usize {
        let mut count = 0;
        for idx in visible_sibling_indices(list, folded) {
            let b = &list[idx];
            if matches!(b.kind, BlockKind::HtmlEmbed(_)) {
                if !folded.contains(&b.id) {
                    count += 1;
                }
            } else if matches!(b.kind, BlockKind::Grid) {
                let max_col = b.children.iter().map(|col| walk(&col.children, folded)).max().unwrap_or(0);
                count += max_col;
            } else if !folded.contains(&b.id) {
                count += walk(&b.children, folded);
            }
        }
        count
    }
    walk(&slide.blocks, folded)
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

    #[test]
    fn promotes_leading_h1_and_inherits_across_slides() {
        let mut doc = Document::default();
        let blank = Block::text("   ");
        let h1_a = Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("Chapter 1"));
        let h1_a_id = h1_a.id;
        let p1 = Block::text("Intro");
        let brk1 = Block::new(BlockKind::SlideBreak, RichText::default());
        let h2 = Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("Details"));
        let brk2 = Block::new(BlockKind::SlideBreak, RichText::default());
        let h1_b = Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("Chapter 2"));
        let h1_b_id = h1_b.id;
        let p2 = Block::text("Results");
        doc.blocks = vec![blank, h1_a, p1, brk1, h2, brk2, h1_b, p2];

        let deck = SlideDeck::from_document(&doc);
        assert_eq!(deck.len(), 3);
        let s0 = deck.slides[0].header_h1.as_ref().expect("slide 0 header");
        assert_eq!(s0.block_id, Some(h1_a_id));
        assert_eq!(s0.text.text, "Chapter 1");

        let s1 = deck.slides[1].header_h1.as_ref().expect("slide 1 inherited header");
        assert_eq!(s1.block_id, None);
        assert_eq!(s1.text.text, "Chapter 1");

        let s2 = deck.slides[2].header_h1.as_ref().expect("slide 2 header");
        assert_eq!(s2.block_id, Some(h1_b_id));
        assert_eq!(s2.text.text, "Chapter 2");
        assert!(!s2.is_doc_title);

        // Mid-slide H1 syncs to top-left without hiding it in body; doc title acts as fallback before any H1
        let mut doc2 = Document::default();
        doc2.title = RichText::plain("Weekly Deck");
        doc2.blocks = vec![
            Block::text("Overview"),
            Block::new(BlockKind::SlideBreak, RichText::default()),
            Block::text("Lead-in"),
            Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("Mid H1")),
            Block::new(BlockKind::SlideBreak, RichText::default()),
            Block::text("After"),
        ];
        let deck2 = SlideDeck::from_document(&doc2);
        let d0 = deck2.slides[0].header_h1.as_ref().expect("doc title fallback");
        assert_eq!(d0.block_id, None);
        assert_eq!(d0.text.text, "Weekly Deck");
        assert!(d0.is_doc_title);

        let d1 = deck2.slides[1].header_h1.as_ref().expect("mid-slide H1 synced");
        assert_eq!(d1.block_id, None);
        assert_eq!(d1.text.text, "Mid H1");
        assert!(!d1.is_doc_title);

        let d2 = deck2.slides[2].header_h1.as_ref().expect("inherits mid-slide H1");
        assert_eq!(d2.block_id, None);
        assert_eq!(d2.text.text, "Mid H1");
        assert!(!d2.is_doc_title);
    }

    #[test]
    fn fold_visibility_and_html_tracking() {
        let mut doc = Document::default();
        let h1 = Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("Top"));
        let h1_id = h1.id;
        let mut h2 = Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("Sub"));
        h2.folded = true;
        let h2_id = h2.id;
        let html = Block::new(
            BlockKind::HtmlEmbed(crate::model::HtmlEmbed {
                src: ".assets/files/u1/a.html".into(),
                name: "a.html".into(),
                selector: None,
                label: None,
                width: None,
                height: None,
            }),
            RichText::default(),
        );
        let html_id = html.id;
        let h2_next = Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("Next"));
        let mut bullet = Block::new(BlockKind::Bullet, RichText::plain("Item"));
        bullet.children.push(Block::text("Nested"));
        let bullet_id = bullet.id;
        doc.blocks = vec![h1, h2, html, h2_next, bullet];

        let deck = SlideDeck::from_document(&doc);
        let slide = &deck.slides[0];
        let mut folded = collect_initial_folded(&doc.blocks);
        assert!(folded.contains(&h2_id));
        // h2 is folded so html is hidden, h2_next and bullet remain visible
        assert_eq!(visible_sibling_indices(&slide.blocks, &folded), vec![0, 1, 3, 4]);
        assert!(!is_html_body_visible_in_slide(slide, html_id, &folded));
        assert_eq!(count_visible_unfolded_html(slide, &folded), 0);

        // Unfold h2 -> html becomes visible; collapse html itself -> body hidden again
        folded.remove(&h2_id);
        assert!(is_html_body_visible_in_slide(slide, html_id, &folded));
        assert_eq!(count_visible_unfolded_html(slide, &folded), 1);

        folded.insert(html_id);
        assert!(!is_html_body_visible_in_slide(slide, html_id, &folded));
        assert_eq!(count_visible_unfolded_html(slide, &folded), 0);

        let (hdr_id, body_ids) = slide_foldable_ids(slide);
        assert_eq!(hdr_id, Some(h1_id));
        assert!(body_ids.contains(&h2_id));
        assert!(body_ids.contains(&html_id));
        assert!(body_ids.contains(&bullet_id));

        // Trailing blank placeholder alone should not make a title-only slide foldable
        let mut cover_doc = Document::default();
        cover_doc.blocks = vec![
            Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("Cover")),
            Block::text("   "),
        ];
        let cover_deck = SlideDeck::from_document(&cover_doc);
        assert_eq!(foldable_hidden_count(&cover_deck.slides[0].blocks, 0), 0);
        assert_eq!(slide_foldable_ids(&cover_deck.slides[0]), (None, vec![]));
    }
}

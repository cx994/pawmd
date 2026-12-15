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
}

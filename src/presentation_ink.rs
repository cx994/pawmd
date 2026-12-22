//! Freehand ink annotations (highlighter, pen, eraser) for fullscreen slide
//! presentation mode (`PresentationView`). Strokes are stored in slide-content
//! coordinates so annotations stay anchored to text and figures as the slide
//! scrolls or when the notes drawer toggles.

use crate::theme::rgbaf;
use fdl_core::board::freehand::{InputPoint, StrokeOptions, get_stroke};
use gpui::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawTool {
    Pointer,
    Highlighter,
    Pen,
    Eraser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InkColor {
    Yellow,
    Green,
    Pink,
    Blue,
    Red,
}

impl InkColor {
    pub const ALL: [InkColor; 5] = [
        InkColor::Yellow,
        InkColor::Green,
        InkColor::Pink,
        InkColor::Blue,
        InkColor::Red,
    ];

    pub fn hex(self) -> u32 {
        match self {
            InkColor::Yellow => 0xfacc15,
            InkColor::Green => 0x4ade80,
            InkColor::Pink => 0xf472b6,
            InkColor::Blue => 0x60a5fa,
            InkColor::Red => 0xef4444,
        }
    }

    pub fn swatch(self) -> Hsla {
        rgb(self.hex()).into()
    }

    pub fn paint(self, tool: DrawTool) -> Hsla {
        let h = self.hex();
        let (r, g, b) = (((h >> 16) & 0xff) as u8, ((h >> 8) & 0xff) as u8, (h & 0xff) as u8);
        match tool {
            DrawTool::Highlighter => {
                let alpha = if crate::theme::dark() { 0.34 } else { 0.40 };
                rgbaf(r, g, b, alpha)
            }
            _ => rgbaf(r, g, b, 0.92),
        }
    }

    pub fn label(self) -> &'static str {
        use crate::settings::tr;
        match self {
            InkColor::Yellow => tr("荧光黄", "Yellow"),
            InkColor::Green => tr("荧光绿", "Green"),
            InkColor::Pink => tr("荧光粉", "Pink"),
            InkColor::Blue => tr("荧光蓝", "Blue"),
            InkColor::Red => tr("标注红", "Red"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeSize {
    Thin,
    Medium,
    Thick,
}

impl StrokeSize {
    pub const ALL: [StrokeSize; 3] = [StrokeSize::Thin, StrokeSize::Medium, StrokeSize::Thick];

    pub fn width_px(self, tool: DrawTool) -> f32 {
        match (tool, self) {
            (DrawTool::Highlighter, StrokeSize::Thin) => 18.,
            (DrawTool::Highlighter, StrokeSize::Medium) => 28.,
            (DrawTool::Highlighter, StrokeSize::Thick) => 40.,
            (_, StrokeSize::Thin) => 2.5,
            (_, StrokeSize::Medium) => 4.5,
            (_, StrokeSize::Thick) => 7.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StrokeSize::Thin => "S",
            StrokeSize::Medium => "M",
            StrokeSize::Thick => "L",
        }
    }
}

#[derive(Clone, Debug)]
pub struct InkStroke {
    pub id: u64,
    pub tool: DrawTool,
    pub color: InkColor,
    pub size: StrokeSize,
    pub points: Vec<[f32; 2]>,
}

#[derive(Clone, Debug)]
enum InkAction {
    Add(u64),
    Remove { index: usize, stroke: InkStroke },
    Clear(Vec<InkStroke>),
}

#[derive(Default)]
struct SlideInk {
    strokes: Vec<InkStroke>,
    undo: Vec<InkAction>,
}

#[derive(Default)]
pub struct InkDeck {
    slides: HashMap<usize, SlideInk>,
    next_id: u64,
    pub active: Option<(usize, InkStroke)>,
}

impl InkDeck {
    pub fn begin_stroke(&mut self, slide: usize, tool: DrawTool, color: InkColor, size: StrokeSize, pt: [f32; 2]) {
        if !matches!(tool, DrawTool::Highlighter | DrawTool::Pen) {
            return;
        }
        self.next_id += 1;
        self.active = Some((
            slide,
            InkStroke { id: self.next_id, tool, color, size, points: vec![pt] },
        ));
    }

    pub fn extend_stroke(&mut self, pt: [f32; 2]) -> bool {
        let Some((_, stroke)) = &mut self.active else { return false };
        if let Some(last) = stroke.points.last() {
            let dx = pt[0] - last[0];
            let dy = pt[1] - last[1];
            if dx * dx + dy * dy < 2.25 {
                return false;
            }
        }
        stroke.points.push(pt);
        true
    }

    pub fn finish_stroke(&mut self) -> bool {
        let Some((slide, stroke)) = self.active.take() else { return false };
        let id = stroke.id;
        let entry = self.slides.entry(slide).or_default();
        entry.strokes.push(stroke);
        entry.undo.push(InkAction::Add(id));
        true
    }

    pub fn cancel_active(&mut self) -> bool {
        self.active.take().is_some()
    }

    pub fn erase_at(&mut self, slide: usize, pt: [f32; 2]) -> bool {
        let Some(entry) = self.slides.get_mut(&slide) else { return false };
        let found = entry.strokes.iter().rposition(|s| {
            let r = (s.size.width_px(s.tool) * 0.55).max(12.);
            stroke_hits_point(&s.points, pt, r)
        });
        if let Some(idx) = found {
            let stroke = entry.strokes.remove(idx);
            entry.undo.push(InkAction::Remove { index: idx, stroke });
            return true;
        }
        false
    }

    pub fn undo(&mut self, slide: usize) -> bool {
        let Some(entry) = self.slides.get_mut(&slide) else { return false };
        let Some(action) = entry.undo.pop() else { return false };
        match action {
            InkAction::Add(id) => {
                if let Some(pos) = entry.strokes.iter().rposition(|s| s.id == id) {
                    entry.strokes.remove(pos);
                }
            }
            InkAction::Remove { index, stroke } => {
                let at = index.min(entry.strokes.len());
                entry.strokes.insert(at, stroke);
            }
            InkAction::Clear(prev) => {
                entry.strokes = prev;
            }
        }
        true
    }

    pub fn clear_slide(&mut self, slide: usize) -> bool {
        let Some(entry) = self.slides.get_mut(&slide) else { return false };
        if entry.strokes.is_empty() {
            return false;
        }
        let prev = std::mem::take(&mut entry.strokes);
        entry.undo.push(InkAction::Clear(prev));
        true
    }

    pub fn strokes(&self, slide: usize) -> &[InkStroke] {
        self.slides.get(&slide).map(|s| s.strokes.as_slice()).unwrap_or(&[])
    }

    pub fn active_for(&self, slide: usize) -> Option<&InkStroke> {
        self.active.as_ref().and_then(|(s, st)| (*s == slide).then_some(st))
    }

    pub fn has_strokes(&self, slide: usize) -> bool {
        !self.strokes(slide).is_empty() || self.active_for(slide).is_some()
    }

    pub fn can_undo(&self, slide: usize) -> bool {
        self.slides.get(&slide).is_some_and(|s| !s.undo.is_empty())
    }
}

pub fn stroke_hits_point(points: &[[f32; 2]], pt: [f32; 2], radius: f32) -> bool {
    if points.is_empty() {
        return false;
    }
    let r2 = radius * radius;
    if points.len() == 1 {
        let dx = pt[0] - points[0][0];
        let dy = pt[1] - points[0][1];
        return dx * dx + dy * dy <= r2;
    }
    for seg in points.windows(2) {
        if dist_sq_to_segment(pt, seg[0], seg[1]) <= r2 {
            return true;
        }
    }
    false
}

fn dist_sq_to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-6 {
        let dx = p[0] - a[0];
        let dy = p[1] - a[1];
        return dx * dx + dy * dy;
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0., 1.);
    let proj_x = a[0] + t * abx;
    let proj_y = a[1] + t * aby;
    let dx = p[0] - proj_x;
    let dy = p[1] - proj_y;
    dx * dx + dy * dy
}

fn build_stroke_path(stroke: &InkStroke, origin: Point<Pixels>) -> Option<Path> {
    if stroke.points.is_empty() {
        return None;
    }
    let input: Vec<InputPoint> = stroke
        .points
        .iter()
        .map(|p| InputPoint { point: [p[0] as f64, p[1] as f64], pressure: None })
        .collect();
    let is_hi = stroke.tool == DrawTool::Highlighter;
    let opts = StrokeOptions {
        size: stroke.size.width_px(stroke.tool) as f64,
        thinning: if is_hi { 0.0 } else { 0.32 },
        smoothing: if is_hi { 0.65 } else { 0.5 },
        streamline: if is_hi { 0.65 } else { 0.5 },
        easing: |t| t,
        simulate_pressure: !is_hi,
        last: true,
    };
    let poly = get_stroke(&input, &opts);
    if poly.len() < 3 {
        return None;
    }
    let to_pt = |p: [f64; 2]| point(origin.x + px(p[0] as f32), origin.y + px(p[1] as f32));
    let avg = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
    let mut pb = PathBuilder::fill();
    let last = *poly.last()?;
    pb.move_to(to_pt(avg(last, poly[0])));
    for i in 0..poly.len() {
        let cur = poly[i];
        let next = poly[(i + 1) % poly.len()];
        pb.curve_to(to_pt(avg(cur, next)), to_pt(cur));
    }
    pb.close();
    pb.build().ok()
}

pub fn paint_strokes(strokes: &[InkStroke], active: Option<&InkStroke>, origin: Point<Pixels>, window: &mut Window) {
    for stroke in strokes.iter().chain(active) {
        if let Some(path) = build_stroke_path(stroke, origin) {
            window.paint_path(path, stroke.color.paint(stroke.tool));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DrawTool, InkColor, InkDeck, StrokeSize};

    #[test]
    fn ink_deck_draw_erase_clear_and_undo_roundtrip() {
        let mut deck = InkDeck::default();
        deck.begin_stroke(0, DrawTool::Highlighter, InkColor::Yellow, StrokeSize::Medium, [10., 10.]);
        assert!(deck.extend_stroke([100., 10.]));
        assert!(deck.finish_stroke());
        assert_eq!(deck.strokes(0).len(), 1);
        assert!(deck.can_undo(0));

        // Miss far away, then hit near the segment.
        assert!(!deck.erase_at(0, [50., 80.]));
        assert!(deck.erase_at(0, [55., 15.]));
        assert!(deck.strokes(0).is_empty());

        // Undo restores erased stroke; second undo removes it.
        assert!(deck.undo(0));
        assert_eq!(deck.strokes(0).len(), 1);
        assert!(deck.clear_slide(0));
        assert!(deck.strokes(0).is_empty());
        assert!(deck.undo(0));
        assert_eq!(deck.strokes(0).len(), 1);
        assert!(deck.undo(0));
        assert!(deck.strokes(0).is_empty());
    }
}

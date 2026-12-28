//! Fullscreen paginated slide presentation mode (`PresentationView`).
//! Groups the current document's read-only snapshot by `BlockKind::SlideBreak`,
//! fits charts/images/HTML figures to available slide height, scrolls long tables
//! internally, preserves sandboxed on-demand HTML interaction, and cleanly
//! manages Esc layering (leave HTML interaction first, then exit presentation).

use crate::design::{Badge, Button, ButtonSize, Dialog, Separator, Textarea, Toggle, ToggleSize, color, scrim};
use crate::editor::html_embed::resolve_embed_path;
use crate::editor_theme::{self as theme, Theme};
use crate::editor_ui::{TipExt, icon};
use crate::html_webview::{self, HtmlBookmarkItem, InteractiveView};
use crate::input::{TextField, TextFieldEvent};
use crate::model::{Block, BlockId, BlockKind, Document, HtmlEmbed, RichText, Table};
use crate::presentation_ink::{DrawTool, InkColor, InkDeck, StrokeSize, paint_strokes};
use crate::store::image_path;
use fdl_core::editor::core::{ordered_marker, ordered_number};
use fdl_core::html_embed::PrepareError;
use fdl_core::slides::{
    Slide, SlideDeck, SlideHeader, SlideNoteEntry, build_presentation_note_blocks,
    collect_initial_folded, count_visible_unfolded_html, foldable_hidden_count,
    format_presentation_notes_markdown, is_html_body_visible_in_slide, slide_foldable_ids,
    slide_summary, visible_sibling_indices,
};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const MAX_SLIDE_PREVIEWS: usize = 64;
const PRES_ZOOM_MIN: f32 = 0.6;
const PRES_ZOOM_MAX: f32 = 2.0;
const PRES_ZOOM_STEP: f32 = 0.1;
const PRES_ZOOM_BADGE_SECS: f32 = 1.0;

fn step_presentation_zoom(cur: f32, up: Option<bool>) -> f32 {
    let next = match up {
        Some(true) => cur + PRES_ZOOM_STEP,
        Some(false) => cur - PRES_ZOOM_STEP,
        None => 1.0,
    };
    ((next * 10.).round() / 10.).clamp(PRES_ZOOM_MIN, PRES_ZOOM_MAX)
}

#[derive(Clone, Debug)]
pub enum PresentationEvent {
    Exit,
    AppendNotes {
        blocks: Vec<Block>,
        exit_after: bool,
    },
    SetHtmlCover {
        block_id: BlockId,
        selector: Option<String>,
        label: Option<String>,
    },
    ResizeHtml {
        block_id: BlockId,
        width: Option<Option<f32>>,
        height: Option<Option<f32>>,
    },
}

#[derive(Clone, Copy)]
struct SlideHtmlResizeDrag {
    block_id: BlockId,
    axis_x: bool,
    axis_y: bool,
    start_x: f32,
    start_y: f32,
    start_w: f32,
    start_h: f32,
    default_w: f32,
    max_w: f32,
    mul_x: f32,
    current_w: f32,
    current_h: f32,
}

#[derive(Clone, Debug)]
struct PresNote {
    id: u64,
    slide_index: usize,
    text: String,
    is_todo: bool,
    done: bool,
    saved: bool,
}

#[derive(Clone, Debug)]
enum SlidePreview {
    Pending,
    Ready(PathBuf),
    Error(String),
}

struct SlidePreviewJob {
    epoch: u64,
    block_id: BlockId,
    key: String,
    path: PathBuf,
    sha256: Arc<str>,
    html_bytes: Arc<[u8]>,
    selector: Option<String>,
    width: u32,
    height: u32,
    allow_scripts: bool,
    out_path: PathBuf,
}

struct SlideInteractive {
    epoch: u64,
    block_id: BlockId,
    path: PathBuf,
    selector: Option<String>,
    sha256: Arc<str>,
    allow_scripts: bool,
    bookmarks: Vec<HtmlBookmarkItem>,
    active_bookmark: Option<String>,
    sidebar_open: bool,
    view: Option<InteractiveView>,
    error: Option<String>,
}

struct SlideScriptConfirm {
    block_id: BlockId,
    path: PathBuf,
    name: String,
    sha256: String,
}

pub struct PresentationView {
    deck: SlideDeck,
    doc_blocks: Vec<Block>,
    current: usize,
    pub focus: FocusHandle,
    previews: RefCell<HashMap<String, SlidePreview>>,
    queue: RefCell<VecDeque<SlidePreviewJob>>,
    needed_keys: RefCell<HashSet<String>>,
    worker_running: bool,
    epoch: u64,
    active_html: Option<SlideInteractive>,
    html_resize: Option<SlideHtmlResizeDrag>,
    html_boxes: Rc<RefCell<HashMap<BlockId, Bounds<Pixels>>>>,
    slide_clip: Rc<RefCell<Option<Bounds<Pixels>>>>,
    script_confirm: Option<SlideScriptConfirm>,
    poll_running: bool,
    // Ink annotations (session-only, per-slide, anchored to slide-content coordinates).
    tool: DrawTool,
    highlighter_color: InkColor,
    pen_color: InkColor,
    stroke_size: StrokeSize,
    ink: InkDeck,
    erasing: bool,
    slide_origin: Rc<RefCell<Point<Pixels>>>,
    // Presentation notes drawer (write-back to source document via Workspace/Editor).
    notes_open: bool,
    notes_all_slides: bool,
    note_is_todo: bool,
    notes: Vec<PresNote>,
    next_note_id: u64,
    note_field: Entity<TextField>,
    _note_sub: Subscription,
    has_written_notes_header: bool,
    notes_status: Option<String>,
    exit_confirm: bool,
    // Session-only fold state (seeded from document's `b.folded`, never mutates source doc).
    folded: HashSet<BlockId>,
    // Session-only slide zoom scale (Ctrl+wheel, pinch, Ctrl+±/0).
    zoom: f32,
    zoom_acc: f32,
    zoom_badge: Option<(u32, web_time::Instant)>,
}

impl EventEmitter<PresentationEvent> for PresentationView {}

impl Focusable for PresentationView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PresentationView {
    pub fn new(doc: &Document, start_slide: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let deck = SlideDeck::from_document(doc);
        let folded = collect_initial_folded(&doc.blocks);
        let current = start_slide.min(deck.len().saturating_sub(1));
        let note_field = cx.new(|cx| {
            let mut f = TextField::new(
                crate::settings::tr("记录本页要点或待办… (Enter 添加，Shift+Enter 换行)", "Jot down a note or todo… (Enter to add, Shift+Enter newline)"),
                cx,
            );
            f.wrap = true;
            f.shift_newline = true;
            f.size = 13.;
            f.line_height = 20.;
            f
        });
        let note_sub = cx.subscribe_in(&note_field, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
            TextFieldEvent::Submit => {
                v.add_note_from_field(cx);
            }
            TextFieldEvent::Cancel => {
                v.notes_status = None;
                window.focus(&v.focus, cx);
                cx.notify();
            }
            _ => {}
        });
        Self {
            deck,
            doc_blocks: doc.blocks.clone(),
            current,
            focus: cx.focus_handle(),
            previews: RefCell::default(),
            queue: RefCell::default(),
            needed_keys: RefCell::default(),
            worker_running: false,
            epoch: 0,
            active_html: None,
            html_resize: None,
            html_boxes: Rc::default(),
            slide_clip: Rc::default(),
            script_confirm: None,
            poll_running: false,
            tool: DrawTool::Pointer,
            highlighter_color: InkColor::Yellow,
            pen_color: InkColor::Red,
            stroke_size: StrokeSize::Medium,
            ink: InkDeck::default(),
            erasing: false,
            slide_origin: Rc::new(RefCell::new(Point::default())),
            notes_open: false,
            notes_all_slides: false,
            note_is_todo: false,
            notes: Vec::new(),
            next_note_id: 1,
            note_field,
            _note_sub: note_sub,
            has_written_notes_header: false,
            notes_status: None,
            exit_confirm: false,
            folded,
            zoom: 1.0,
            zoom_acc: 0.0,
            zoom_badge: None,
        }
    }

    pub fn zoom_step(&mut self, up: Option<bool>, cx: &mut Context<Self>) {
        self.zoom = step_presentation_zoom(self.zoom, up);
        let pct = (self.zoom * 100.).round() as u32;
        self.zoom_badge = Some((pct, web_time::Instant::now()));
        cx.notify();
    }

    fn zoom_gesture(&mut self, amount: f32, cx: &mut Context<Self>) {
        if amount == 0. {
            return;
        }
        if amount.signum() != self.zoom_acc.signum() {
            self.zoom_acc = 0.;
        }
        self.zoom_acc += amount;
        while self.zoom_acc.abs() >= 1. {
            let up = self.zoom_acc > 0.;
            self.zoom_acc -= self.zoom_acc.signum();
            self.zoom_step(Some(up), cx);
        }
    }

    fn zoom_badge_el(&self, bottom_px: f32, right_px: f32, window: &mut Window) -> Option<AnyElement> {
        let (pct, t0) = self.zoom_badge.as_ref()?;
        let elapsed = t0.elapsed().as_secs_f32();
        if elapsed >= PRES_ZOOM_BADGE_SECS + 0.2 {
            return None;
        }
        window.request_animation_frame();
        let alpha = if elapsed > PRES_ZOOM_BADGE_SECS {
            (PRES_ZOOM_BADGE_SECS + 0.2 - elapsed) / 0.2
        } else {
            1.
        };
        Some(
            div()
                .absolute()
                .bottom(px(bottom_px))
                .right(px(right_px))
                .opacity(alpha)
                .child(Badge::new(format!("{pct}%")))
                .into_any_element(),
        )
    }

    fn is_folded(&self, id: BlockId) -> bool {
        self.folded.contains(&id)
    }

    fn sync_active_html_after_fold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active_id) = self.active_html.as_ref().map(|a| a.block_id) else {
            return;
        };
        let cur = self.current.min(self.deck.len().saturating_sub(1));
        if let Some(slide) = self.deck.slides.get(cur)
            && !is_html_body_visible_in_slide(slide, active_id, &self.folded)
        {
            self.close_webviews(window, cx);
        }
    }

    fn toggle_fold(&mut self, id: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.folded.remove(&id) {
            self.folded.insert(id);
        }
        self.sync_active_html_after_fold(window, cx);
        cx.notify();
    }

    fn slide_collapse_state(&self, slide: &Slide) -> (Option<BlockId>, Vec<BlockId>, Vec<BlockId>, bool) {
        let (header_id, body_ids) = slide_foldable_ids(slide);
        let targets: Vec<BlockId> = if !body_ids.is_empty() {
            body_ids.clone()
        } else if let Some(id) = header_id {
            vec![id]
        } else {
            Vec::new()
        };
        let header_collapsed = header_id.is_some_and(|id| self.folded.contains(&id));
        let all_collapsed = !targets.is_empty()
            && (header_collapsed || targets.iter().all(|id| self.folded.contains(id)));
        (header_id, body_ids, targets, all_collapsed)
    }

    fn toggle_slide_collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.current.min(self.deck.len().saturating_sub(1));
        let Some(slide) = self.deck.slides.get(cur) else {
            return;
        };
        let (header_id, body_ids, targets, all_collapsed) = self.slide_collapse_state(slide);
        if targets.is_empty() {
            return;
        }
        if all_collapsed {
            if let Some(id) = header_id {
                self.folded.remove(&id);
            }
            for id in &body_ids {
                self.folded.remove(id);
            }
        } else {
            for id in targets {
                self.folded.insert(id);
            }
        }
        self.sync_active_html_after_fold(window, cx);
        cx.notify();
    }

    fn render_fold_toggle(&self, id: BlockId, folded: bool, top_px: f32, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id((if folded { "pres-unfold" } else { "pres-fold" }, id.0))
            .mt(px(top_px))
            .size(px(22.))
            .flex_none()
            .rounded(px(crate::design::R - 2.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(folded, |d| d.bg(color::muted()))
            .hover(|s| s.bg(color::muted()))
            .child(icon(
                if folded { "triangle-right" } else { "triangle-down" },
                14.,
                if folded { Theme::primary() } else { color::muted_foreground() },
            ))
            .tip_above(
                if folded {
                    crate::settings::tr("展开内容", "Expand")
                } else {
                    crate::settings::tr("收起内容", "Collapse")
                },
                None,
            )
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                cx.stop_propagation();
                v.toggle_fold(id, window, cx);
            }))
            .into_any_element()
    }

    fn render_folded_pill(&self, id: BlockId, label: String, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(("pres-fold-pill", id.0))
            .flex_none()
            .px(px(8.))
            .py(px(2.))
            .rounded(px(crate::design::R - 2.))
            .border_1()
            .border_color(color::border())
            .bg(color::muted())
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(color::muted_foreground())
            .cursor_pointer()
            .hover(|s| s.text_color(Theme::text()).border_color(Theme::primary()))
            .child(label)
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                cx.stop_propagation();
                v.toggle_fold(id, window, cx);
            }))
            .into_any_element()
    }

    fn render_header_h1(&self, slide: &Slide, hdr: &SlideHeader, cx: &mut Context<Self>) -> AnyElement {
        let own_idx = hdr
            .block_id
            .and_then(|id| slide.blocks.iter().position(|b| b.id == id));
        let (own_id, hidden_count) = match own_idx {
            Some(idx) => (Some(slide.blocks[idx].id), foldable_hidden_count(&slide.blocks, idx)),
            None => (None, 0),
        };
        let is_primary = own_id.is_some() || (hdr.is_doc_title && slide.show_title);
        let folded = own_id.is_some_and(|id| self.is_folded(id));
        let can_fold = own_id.is_some() && hidden_count > 0;
        let z = self.zoom;
        let text_size = (if is_primary { 28. } else { 20. }) * z;
        let text_weight = if is_primary { FontWeight::BOLD } else { FontWeight::SEMIBOLD };
        let text_color = if is_primary { Theme::text() } else { color::muted_foreground() };
        let doc_icon = (hdr.is_doc_title && slide.show_title).then(|| self.deck.icon.clone()).flatten();

        let mut bar = div()
            .id("pres-top-left-h1")
            .w_full()
            .flex_none()
            .px(px(28.))
            .pt(px(if is_primary { 16. } else { 12. }))
            .pb(px(if is_primary { 12. } else { 10. }))
            .border_b_1()
            .border_color(color::border())
            .bg(Theme::bg_body())
            .flex()
            .items_center()
            .justify_start()
            .gap(px(10.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if let Some(id) = own_id.filter(|_| can_fold) {
            bar = bar.child(self.render_fold_toggle(id, folded, 0., cx));
        } else {
            bar = bar.child(
                div()
                    .w(px(if is_primary { 4. } else { 3. }))
                    .h(px((if is_primary { 24. } else { 18. }) * z))
                    .flex_none()
                    .rounded_full()
                    .bg(if is_primary { Theme::primary() } else { Theme::primary().opacity(0.6) }),
            );
        }

        if let Some(em) = doc_icon {
            bar = bar.child(div().text_size(px(26. * z)).flex_none().child(em));
        }

        bar = bar.child(
            div()
                .min_w_0()
                .child(self.render_rich_text(&hdr.text, text_size, text_weight, text_color)),
        );

        if let Some(id) = own_id.filter(|_| can_fold && folded) {
            let label = crate::localized_format!("已收起 {} 项", "{} hidden", hidden_count);
            bar = bar.child(self.render_folded_pill(id, label, cx));
        }

        bar.into_any_element()
    }

    fn current_color(&self) -> InkColor {
        match self.tool {
            DrawTool::Pen => self.pen_color,
            _ => self.highlighter_color,
        }
    }

    fn set_color(&mut self, color: InkColor, cx: &mut Context<Self>) {
        match self.tool {
            DrawTool::Pen => self.pen_color = color,
            _ => self.highlighter_color = color,
        }
        cx.notify();
    }

    fn set_tool(&mut self, tool: DrawTool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tool == tool {
            return;
        }
        self.ink.cancel_active();
        self.erasing = false;
        if tool != DrawTool::Pointer && self.active_html.is_some() {
            self.close_webviews(window, cx);
        }
        self.tool = tool;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn toggle_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notes_open = !self.notes_open;
        if self.notes_open {
            let f = self.note_field.read(cx).focus_handle(cx);
            window.focus(&f, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn add_note_from_field(&mut self, cx: &mut Context<Self>) -> bool {
        let raw = self.note_field.read(cx).text.clone();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return false;
        }
        let id = self.next_note_id;
        self.next_note_id += 1;
        self.notes.push(PresNote {
            id,
            slide_index: self.current,
            text: trimmed.to_string(),
            is_todo: self.note_is_todo,
            done: false,
            saved: false,
        });
        self.note_field.update(cx, |f, cx| f.set_text("", cx));
        self.notes_status = None;
        cx.notify();
        true
    }

    fn unsaved_note_count(&self, cx: &App) -> usize {
        let pending_field = usize::from(!self.note_field.read(cx).text.trim().is_empty());
        self.notes.iter().filter(|n| !n.saved).count() + pending_field
    }

    fn save_notes_to_doc(&mut self, exit_after: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.add_note_from_field(cx);
        let entries: Vec<SlideNoteEntry> = self
            .notes
            .iter()
            .filter(|n| !n.saved)
            .map(|n| SlideNoteEntry {
                slide_index: n.slide_index,
                text: n.text.clone(),
                is_todo: n.is_todo,
                done: n.done,
            })
            .collect();
        if entries.is_empty() {
            if exit_after {
                self.close_webviews(window, cx);
                cx.emit(PresentationEvent::Exit);
            }
            return;
        }
        let blocks = build_presentation_note_blocks(
            &self.deck,
            &entries,
            !self.has_written_notes_header,
            crate::settings::english(),
        );
        for n in &mut self.notes {
            if !n.saved {
                n.saved = true;
            }
        }
        self.has_written_notes_header = true;
        self.exit_confirm = false;
        self.notes_status = Some(crate::settings::tr("已写入原文档末尾", "Saved to document").to_string());
        if exit_after {
            self.close_webviews(window, cx);
        }
        cx.emit(PresentationEvent::AppendNotes { blocks, exit_after });
        cx.notify();
    }

    fn copy_notes_markdown(&mut self, cx: &mut Context<Self>) {
        self.add_note_from_field(cx);
        let entries: Vec<SlideNoteEntry> = self
            .notes
            .iter()
            .map(|n| SlideNoteEntry {
                slide_index: n.slide_index,
                text: n.text.clone(),
                is_todo: n.is_todo,
                done: n.done,
            })
            .collect();
        let md = format_presentation_notes_markdown(&self.deck, &entries, crate::settings::english());
        if md.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(md));
        self.notes_status = Some(crate::settings::tr("已复制为 Markdown", "Copied as Markdown").to_string());
        cx.notify();
    }

    fn request_exit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.unsaved_note_count(cx) > 0 {
            self.exit_confirm = true;
            self.close_webviews(window, cx);
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        self.close_webviews(window, cx);
        cx.emit(PresentationEvent::Exit);
    }

    fn slide_local_point(&self, pos: Point<Pixels>) -> [f32; 2] {
        let origin = *self.slide_origin.borrow();
        [f32::from(pos.x - origin.x), f32::from(pos.y - origin.y)]
    }

    fn begin_ink_pointer(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let pt = self.slide_local_point(pos);
        match self.tool {
            DrawTool::Highlighter | DrawTool::Pen => {
                self.ink.begin_stroke(self.current, self.tool, self.current_color(), self.stroke_size, pt);
                cx.notify();
            }
            DrawTool::Eraser => {
                self.erasing = true;
                if self.ink.erase_at(self.current, pt) {
                    cx.notify();
                }
            }
            DrawTool::Pointer => {}
        }
    }

    fn move_ink_pointer(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let pt = self.slide_local_point(pos);
        if self.ink.active.is_some() {
            if self.ink.extend_stroke(pt) {
                cx.notify();
            }
        } else if self.erasing && self.ink.erase_at(self.current, pt) {
            cx.notify();
        }
    }

    fn end_ink_pointer(&mut self, cx: &mut Context<Self>) {
        let mut changed = self.ink.finish_stroke();
        if self.erasing {
            self.erasing = false;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    fn update_embed_size_in_blocks(blocks: &mut [Block], target: BlockId, width: Option<Option<f32>>, height: Option<Option<f32>>) {
        for b in blocks {
            if b.id == target && let BlockKind::HtmlEmbed(h) = &mut b.kind {
                if let Some(w) = width { h.width = w; }
                if let Some(ht) = height { h.height = ht; }
            }
            Self::update_embed_size_in_blocks(&mut b.children, target, width, height);
        }
    }

    fn drag_html_resize(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(r) = self.html_resize.as_mut() else { return };
        if r.axis_x {
            let max_w = r.max_w.max(HtmlEmbed::MIN_WIDTH);
            r.current_w = (r.start_w + (x - r.start_x) * r.mul_x).clamp(HtmlEmbed::MIN_WIDTH, max_w);
        }
        if r.axis_y {
            r.current_h = (r.start_h + (y - r.start_y)).clamp(HtmlEmbed::MIN_HEIGHT, HtmlEmbed::MAX_HEIGHT);
        }
        cx.notify();
    }

    fn end_html_resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.html_resize.take() else { return };
        let z = self.zoom.max(0.1);
        let new_w = if r.axis_x && (r.current_w - r.start_w).abs() >= 2. {
            Some(if (r.current_w - r.default_w).abs() <= 6. {
                None
            } else {
                Some((r.current_w / z).clamp(HtmlEmbed::MIN_WIDTH, HtmlEmbed::MAX_WIDTH).round())
            })
        } else {
            None
        };
        let new_h = if r.axis_y && (r.current_h - r.start_h).abs() >= 2. {
            Some(Some((r.current_h / z).clamp(HtmlEmbed::MIN_HEIGHT, HtmlEmbed::MAX_HEIGHT).round()))
        } else {
            None
        };
        if new_w.is_none() && new_h.is_none() {
            cx.notify();
            window.refresh();
            return;
        }
        self.set_html_size(r.block_id, new_w, new_h, window, cx);
    }

    fn set_html_size(
        &mut self,
        block_id: BlockId,
        width: Option<Option<f32>>,
        height: Option<Option<f32>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for s in &mut self.deck.slides {
            Self::update_embed_size_in_blocks(&mut s.blocks, block_id, width, height);
        }
        Self::update_embed_size_in_blocks(&mut self.doc_blocks, block_id, width, height);
        cx.emit(PresentationEvent::ResizeHtml { block_id, width, height });
        cx.notify();
        window.refresh();
    }

    fn update_embed_in_blocks(blocks: &mut [Block], target: BlockId, sel: &Option<String>, lbl: &Option<String>) {
        for b in blocks {
            if b.id == target && let BlockKind::HtmlEmbed(h) = &mut b.kind {
                h.selector = sel.clone();
                h.label = lbl.clone();
            }
            Self::update_embed_in_blocks(&mut b.children, target, sel, lbl);
        }
    }

    fn toggle_html_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(active) = self.active_html.as_mut() {
            active.sidebar_open = !active.sidebar_open;
            cx.notify();
            window.refresh();
        }
    }

    fn jump_html_bookmark(&mut self, selector: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(active) = self.active_html.as_mut() {
            active.active_bookmark = selector.clone();
            if let Some(v) = &active.view {
                v.jump_to_bookmark(selector.as_deref());
                v.focus_webview();
            }
            cx.notify();
            window.refresh();
        }
    }

    fn pin_html_bookmark_as_cover(
        &mut self,
        block_id: BlockId,
        selector: Option<String>,
        label: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clean_sel = selector.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let clean_lbl = if clean_sel.is_some() {
            label.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
        } else {
            None
        };
        for s in &mut self.deck.slides {
            Self::update_embed_in_blocks(&mut s.blocks, block_id, &clean_sel, &clean_lbl);
        }
        Self::update_embed_in_blocks(&mut self.doc_blocks, block_id, &clean_sel, &clean_lbl);
        if let Some(active) = self.active_html.as_mut()
            && active.block_id == block_id
        {
            active.selector = clean_sel.clone();
            active.active_bookmark = clean_sel.clone();
            for item in &mut active.bookmarks {
                item.is_current_cover = item.selector == clean_sel;
                if item.is_current_cover {
                    item.pinned = true;
                }
            }
            if let Some(v) = &active.view {
                v.jump_to_bookmark(clean_sel.as_deref());
            }
        }
        self.invalidate_previews();
        cx.emit(PresentationEvent::SetHtmlCover { block_id, selector: clean_sel, label: clean_lbl });
        cx.notify();
        window.refresh();
    }

    fn bump_epoch_and_clear_queue(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.queue.borrow_mut().clear();
        // Cancelled jobs cannot complete their Pending entries when we return to this slide.
        self.previews.borrow_mut().retain(|_, st| matches!(st, SlidePreview::Ready(_)));
    }

    fn invalidate_previews(&mut self) {
        self.bump_epoch_and_clear_queue();
        self.previews.borrow_mut().clear();
    }

    pub fn close_webviews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bump_epoch_and_clear_queue();
        if let Some(mut active) = self.active_html.take() {
            let parent = crate::printing::parent_of(window);
            if let Some(mut v) = active.view.take() {
                v.close(parent);
            }
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub fn goto(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let next = idx.min(self.deck.len().saturating_sub(1));
        if next != self.current {
            self.ink.cancel_active();
            self.erasing = false;
            self.html_resize = None;
            self.close_webviews(window, cx);
            self.script_confirm = None;
            self.current = next;
            if !self.note_field.read(cx).focus_handle(cx).is_focused(window) {
                window.focus(&self.focus, cx);
            }
            cx.notify();
        }
    }

    pub fn next_slide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current + 1 < self.deck.len() {
            self.goto(self.current + 1, window, cx);
        }
    }

    pub fn prev_slide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current > 0 {
            self.goto(self.current - 1, window, cx);
        }
    }

    pub fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exit_confirm {
            self.exit_confirm = false;
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if self.script_confirm.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if self.note_field.read(cx).focus_handle(cx).is_focused(window) {
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if self.active_html.is_some() {
            self.close_webviews(window, cx);
            return;
        }
        if self.tool != DrawTool::Pointer {
            self.set_tool(DrawTool::Pointer, window, cx);
            return;
        }
        self.request_exit(window, cx);
    }

    fn activate_html(&mut self, id: BlockId, embed: HtmlEmbed, window: &mut Window, cx: &mut Context<Self>) {
        if !html_webview::runtime().available() {
            return;
        }
        if self.tool != DrawTool::Pointer {
            self.ink.cancel_active();
            self.erasing = false;
            self.tool = DrawTool::Pointer;
        }
        self.close_webviews(window, cx);
        let Some(path) = resolve_embed_path(&embed.src) else { return };
        let Ok(info) = html_webview::inspect_cached(&path, None) else { return };
        let raw_html = String::from_utf8_lossy(&info.bytes);
        let bookmarks = html_webview::collect_html_bookmarks(
            &self.doc_blocks,
            id,
            &path,
            embed.selector.as_deref(),
            embed.label.as_deref(),
            &raw_html,
        );
        let bookmark_selectors: Vec<String> = bookmarks.iter().filter_map(|b| b.selector.clone()).collect();
        let sidebar_open = false;
        let allow_scripts = html_webview::is_script_trusted(&path, &info.sha256);
        let parent_hwnd = crate::printing::parent_of(window);
        let epoch = self.epoch;
        let sha256 = info.sha256.clone();
        self.active_html = Some(SlideInteractive {
            epoch,
            block_id: id,
            path: path.clone(),
            selector: embed.selector.clone(),
            sha256: sha256.clone(),
            allow_scripts,
            bookmarks,
            active_bookmark: embed.selector.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
            sidebar_open,
            view: None,
            error: None,
        });
        cx.notify();

        let selector = embed.selector.clone();
        let bytes = info.bytes;
        let check_path = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = InteractiveView::open(parent_hwnd, bytes, bookmark_selectors, selector, allow_scripts, true, cx).await;
            let _ = this.update_in(cx, |v, window, cx| {
                let trust_ok = !allow_scripts || html_webview::is_script_trusted(&check_path, &sha256);
                let same = v.epoch == epoch
                    && trust_ok
                    && v.active_html.as_ref().is_some_and(|a| {
                        a.epoch == epoch && a.block_id == id && a.sha256 == sha256 && a.allow_scripts == allow_scripts
                    });
                if !same {
                    if let Ok(mut wv) = res { wv.close(parent_hwnd); }
                    return;
                }
                match res {
                    Ok(wv) => {
                        if let (Some(content), Some(clip)) = (
                            v.html_boxes.borrow().get(&id).copied(),
                            *v.slide_clip.borrow(),
                        ) {
                            wv.sync_bounds(content, clip, window.scale_factor(), true);
                            wv.focus_webview();
                        }
                        if let Some(a) = v.active_html.as_mut() {
                            a.view = Some(wv);
                        }
                    }
                    Err(err) => {
                        if let Some(a) = v.active_html.as_mut() {
                            a.error = Some(err);
                        }
                    }
                }
                v.sync_webviews(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_webviews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.worker_running {
            let cur_epoch = self.epoch;
            let next_job = {
                let needed = self.needed_keys.borrow();
                let mut q = self.queue.borrow_mut();
                let mut map = self.previews.borrow_mut();
                let mut picked = None;
                while let Some(job) = q.pop_front() {
                    if job.epoch != cur_epoch
                        || (!needed.is_empty() && !needed.contains(&job.key))
                        || (job.allow_scripts && !html_webview::is_script_trusted(&job.path, &job.sha256))
                    {
                        if matches!(map.get(&job.key), Some(SlidePreview::Pending)) {
                            map.remove(&job.key);
                        }
                        continue;
                    }
                    picked = Some(job);
                    break;
                }
                picked
            };
            if let Some(job) = next_job {
                self.worker_running = true;
                cx.spawn_in(window, async move |this, cx| {
                    let res = html_webview::render_preview(
                        job.html_bytes,
                        job.selector,
                        job.width,
                        job.height,
                        job.allow_scripts,
                        true,
                        job.out_path,
                        cx,
                    )
                    .await;
                    let _ = this.update_in(cx, |v, window, cx| {
                        v.worker_running = false;
                        let trust_ok = !job.allow_scripts || html_webview::is_script_trusted(&job.path, &job.sha256);
                        if job.epoch == v.epoch && trust_ok {
                            let st = match res {
                                Ok(p) => SlidePreview::Ready(p),
                                Err(e) => SlidePreview::Error(e),
                            };
                            let mut map = v.previews.borrow_mut();
                            if map.len() >= MAX_SLIDE_PREVIEWS { map.clear(); }
                            map.insert(job.key, st);
                        }
                        v.sync_webviews(window, cx);
                        cx.notify();
                        window.refresh();
                    });
                })
                .detach();
            }
        }

        let occluded = self.script_confirm.is_some() || self.exit_confirm || self.html_resize.is_some();
        let mut close_active = false;
        if let Some(active) = &self.active_html {
            if active.allow_scripts && !html_webview::is_script_trusted(&active.path, &active.sha256) {
                close_active = true;
            } else {
                match html_webview::inspect_cached(&active.path, None) {
                    Ok(info) if info.sha256 == active.sha256 => {}
                    _ => close_active = true,
                }
            }
            if !close_active && let Some(view) = &active.view {
                if view.take_escape_requested() {
                    close_active = true;
                } else if occluded {
                    view.hide();
                } else if let (Some(content), Some(clip)) = (
                    self.html_boxes.borrow().get(&active.block_id).copied(),
                    *self.slide_clip.borrow(),
                ) {
                    view.sync_bounds(content, clip, window.scale_factor(), true);
                } else {
                    view.hide();
                }
            }
        }
        if close_active {
            self.close_webviews(window, cx);
        }

        let live = self.active_html.as_ref().is_some_and(|a| a.view.is_some());
        if live && !self.poll_running {
            self.poll_running = true;
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(45)).await;
                    let keep = this
                        .update_in(cx, |v, window, cx| {
                            let Some(active) = &v.active_html else {
                                v.poll_running = false;
                                return false;
                            };
                            if active.view.as_ref().is_some_and(|wv| wv.take_escape_requested()) {
                                v.close_webviews(window, cx);
                                v.poll_running = false;
                                return false;
                            }
                            active.view.is_some()
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn render_rich_text(&self, rt: &RichText, size_px: f32, weight: FontWeight, ink: Hsla) -> AnyElement {
        if rt.text.is_empty() {
            return div().h(px(size_px * 1.4)).into_any_element();
        }
        let mut text = String::new();
        let mut runs = vec![];
        for (range, m) in rt.spans() {
            let seg = &rt.text[range];
            let shown = if let Some(eq) = m.inline.as_ref().and_then(|i| i.equation()) {
                eq.to_string()
            } else if let Some(l) = m.inline.as_ref().and_then(|i| i.doc_link()) {
                l.title.clone()
            } else if let Some(f) = m.inline.as_ref().and_then(|i| i.file()) {
                f.name.clone()
            } else {
                seg.replace('\u{fffc}', "")
            };
            if shown.is_empty() {
                continue;
            }
            let mut f = font(if m.code { theme::MONO_FONT } else { theme::body_font() });
            f.weight = if m.bold { FontWeight::BOLD } else { weight };
            if m.italic {
                f.style = FontStyle::Italic;
            }
            let color = m
                .text_color
                .as_ref()
                .and_then(|c| theme::text_color(&c.0))
                .or_else(|| m.link.as_ref().map(|_| Theme::primary()))
                .unwrap_or(ink);
            let bg = m
                .bg_color
                .as_ref()
                .and_then(|c| theme::bg_color(&c.0))
                .or_else(|| m.code.then(Theme::code_bg));
            runs.push(TextRun {
                len: shown.len(),
                font: f,
                color,
                background_color: bg,
                underline: (m.underline || m.link.is_some()).then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: m.strike.then(|| StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
            });
            text.push_str(&shown);
        }
        div()
            .text_size(px(size_px))
            .line_height(px(size_px * 1.5))
            .text_color(ink)
            .child(StyledText::new(text).with_runs(runs))
            .into_any_element()
    }

    fn render_table(&self, id: BlockId, t: &Table, avail_h: f32) -> AnyElement {
        let z = self.zoom;
        let max_h = (avail_h * 0.68 * z).clamp(220., 1200.);
        let mut rows_el = div().flex().flex_col().w_full();
        for (r, row) in t.rows.iter().enumerate() {
            let is_hdr = r < t.header_rows;
            let mut row_el = div()
                .flex()
                .w_full()
                .border_b_1()
                .border_color(color::border())
                .when(is_hdr, |d| d.bg(color::muted()));
            for (c, cell) in row.iter().enumerate() {
                if cell.is_covered() {
                    continue;
                }
                let cell_hdr = is_hdr || (t.header_col && c == 0);
                let w = t.col_widths.get(c).copied().unwrap_or(140.).max(90.) * z;
                let mut col = div()
                    .min_w(px(w))
                    .flex_1()
                    .px(px(12. * z))
                    .py(px(8. * z))
                    .border_r_1()
                    .border_color(color::border())
                    .flex()
                    .flex_col()
                    .gap(px(4. * z));
                for cb in &cell.blocks {
                    col = col.child(self.render_rich_text(
                        &cb.text,
                        15. * z,
                        if cell_hdr { FontWeight::SEMIBOLD } else { FontWeight::NORMAL },
                        Theme::text(),
                    ));
                }
                row_el = row_el.child(col);
            }
            rows_el = rows_el.child(row_el);
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when_some(t.caption.as_ref().filter(|c| !c.is_empty()), |d, cap| {
                d.child(div().text_size(px(14. * z)).text_color(color::muted_foreground()).child(cap.clone()))
            })
            .child(
                div()
                    .id(("pres-table", id.0))
                    .w_full()
                    .max_h(px(max_h))
                    .rounded(px(crate::design::R))
                    .border_1()
                    .border_color(color::border())
                    .overflow_scroll()
                    .child(rows_el),
            )
            .into_any_element()
    }

    fn render_html_block(&self, b: &Block, h: &HtmlEmbed, avail_w: f32, avail_h: f32, cx: &mut Context<Self>) -> AnyElement {
        let id = b.id;
        let z = self.zoom;
        let is_folded = self.is_folded(id);
        let max_w = avail_w.clamp(HtmlEmbed::MIN_WIDTH, HtmlEmbed::MAX_WIDTH);
        let drag = self.html_resize.filter(|r| r.block_id == id);
        let base_w = h.width.map(|w| w * z).unwrap_or(avail_w);
        let base_h = h.height.unwrap_or(avail_h) * z;
        let frame_w = drag
            .map(|r| r.current_w)
            .unwrap_or(base_w)
            .clamp(HtmlEmbed::MIN_WIDTH, max_w);
        let frame_h = drag
            .map(|r| r.current_h)
            .unwrap_or(base_h)
            .clamp(HtmlEmbed::MIN_HEIGHT, HtmlEmbed::MAX_HEIGHT);
        let mul_x = if b.align == crate::model::Align::Center { 2. } else { 1. };
        let path = resolve_embed_path(&h.src);
        let inspected = path
            .as_deref()
            .map(|p| html_webview::inspect_cached(p, h.selector.as_deref()));
        let (cached, sel_err) = match inspected {
            Some(Ok(info)) => {
                let err = info.selector_err.clone();
                (Some(info), err)
            }
            Some(Err(err)) => (None, Some(err)),
            None => (None, None),
        };
        let sha256 = cached.as_ref().map(|c| c.sha256.clone());
        let has_scripts = cached.as_ref().is_some_and(|c| c.has_scripts);
        let scripts_allowed = match (&path, &sha256) {
            (Some(p), Some(sha)) => html_webview::is_script_trusted(p, sha),
            _ => false,
        };
        let is_active = !is_folded && self.active_html.as_ref().is_some_and(|a| a.block_id == id);

        let preview_state = if let (Some(p), Some(info), None) = (&path, &cached, &sel_err)
            && html_webview::runtime().available()
            && !is_active
            && !is_folded
        {
            let key = html_webview::cache_key(
                p,
                &info.sha256,
                h.selector.as_deref(),
                frame_w.round().max(280.) as u32,
                frame_h.round().max(240.) as u32,
                scripts_allowed,
                true,
            );
            self.needed_keys.borrow_mut().insert(key.clone());
            let existing = self.previews.borrow().get(&key).cloned();
            match existing {
                Some(st) => Some(st),
                None => {
                    if let Some(png) = html_webview::existing_preview(&key, p, info, h.selector.as_deref(), scripts_allowed) {
                        let st = SlidePreview::Ready(png);
                        let mut map = self.previews.borrow_mut();
                        if map.len() >= MAX_SLIDE_PREVIEWS { map.clear(); }
                        map.insert(key, st.clone());
                        Some(st)
                    } else {
                        let mut q = self.queue.borrow_mut();
                        let mut map = self.previews.borrow_mut();
                        q.retain(|j| {
                            let drop_it = j.block_id == id || j.key == key;
                            if drop_it && matches!(map.get(&j.key), Some(SlidePreview::Pending)) {
                                map.remove(&j.key);
                            }
                            !drop_it
                        });
                        if map.len() >= MAX_SLIDE_PREVIEWS { map.clear(); }
                        map.insert(key.clone(), SlidePreview::Pending);
                        drop(map);
                        q.push_back(SlidePreviewJob {
                            epoch: self.epoch,
                            block_id: id,
                            key: key.clone(),
                            path: p.clone(),
                            sha256: info.sha256.clone(),
                            html_bytes: info.bytes.clone(),
                            selector: h.selector.clone(),
                            width: frame_w.round().max(280.) as u32,
                            height: frame_h.round().max(240.) as u32,
                            allow_scripts: scripts_allowed,
                            out_path: html_webview::cached_preview_path(&key),
                        });
                        Some(SlidePreview::Pending)
                    }
                }
            }
        } else {
            None
        };

        let boxes = self.html_boxes.clone();
        let recorder = canvas(move |bounds, _, _| { boxes.borrow_mut().insert(id, bounds); }, |_, _, _, _| {})
            .absolute()
            .inset_0();
        let can_interact = path.is_some() && cached.is_some() && html_webview::runtime().available();
        let sidebar_open = self.active_html.as_ref().is_some_and(|a| a.block_id == id && a.sidebar_open);
        let embed_clone = h.clone();
        let embed_clone2 = h.clone();
        let p_for_js = path.clone();
        let sha_for_js = sha256.clone();
        let name_for_js = h.name.clone();
        let header_title = h.header_title();
        let sel_parts = h.selector.as_deref().map(fdl_core::html_embed::split_selector_list).unwrap_or_default();
        let sel_badge = match sel_parts.len() {
            0 => None,
            1 if sel_parts[0] != header_title => Some(sel_parts[0].clone()),
            1 => None,
            n => Some(crate::localized_format!("{} 个选区", "{} regions", n)),
        };

        let bar = div()
            .w_full()
            .px(px(12.))
            .py(px(6.))
            .when(!is_folded, |d| d.border_b_1().border_color(color::border()))
            .bg(color::muted())
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .child(self.render_fold_toggle(id, is_folded, 0., cx))
                    .when(is_active, |d| {
                        d.child(
                            Button::ghost(("pres-html-bm", id.0))
                                .sized(ButtonSize::Xs)
                                .icon("sidebar")
                                .selected(sidebar_open)
                                .tip_above(
                                    if sidebar_open {
                                        crate::settings::tr("收起书签栏", "Hide bookmarks")
                                    } else {
                                        crate::settings::tr("展开书签栏", "Show bookmarks")
                                    },
                                    None,
                                )
                                .on_click(cx.listener(|v, _, window, cx| {
                                    v.toggle_html_sidebar(window, cx);
                                })),
                        )
                    })
                    .child(icon("braces", 14., Theme::primary()))
                    .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(Theme::text()).child(header_title))
                    .when_some(sel_badge, |d, s| d.child(Badge::outline(s)))
                    .when(drag.is_some(), |d| d.child(Badge::primary(format!("{:.0} × {:.0}", frame_w, frame_h))))
                    .when(is_folded, |d| d.child(self.render_folded_pill(id, crate::settings::tr("已收起", "Collapsed").to_string(), cx)))
                    .when(has_scripts, |d| {
                        let lbl = if scripts_allowed {
                            crate::settings::tr("受限脚本已授权", "Restricted scripts on")
                        } else {
                            crate::settings::tr("无脚本", "Scripts off")
                        };
                        d.child(if scripts_allowed { Badge::primary(lbl) } else { Badge::new(lbl) })
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(!is_folded && can_interact && has_scripts && p_for_js.is_some() && sha_for_js.is_some(), |r| {
                        let p = p_for_js.unwrap();
                        let sha = sha_for_js.unwrap().to_string();
                        if scripts_allowed {
                            r.child(Button::ghost(("pres-js-off", id.0)).sized(ButtonSize::Xs).label(crate::settings::tr("禁用脚本", "Disable JS")).on_click(cx.listener(move |v, _, window, cx| {
                                html_webview::set_script_trusted(&p, &sha, false);
                                v.invalidate_previews();
                                if v.active_html.as_ref().is_some_and(|a| a.path == p || a.allow_scripts) {
                                    v.close_webviews(window, cx);
                                } else {
                                    window.focus(&v.focus, cx);
                                }
                                cx.notify();
                            })))
                        } else {
                            r.child(Button::ghost(("pres-js-on", id.0)).sized(ButtonSize::Xs).label(crate::settings::tr("允许脚本", "Allow JS")).on_click(cx.listener(move |v, _, _, cx| {
                                v.script_confirm = Some(SlideScriptConfirm { block_id: id, path: p.clone(), name: name_for_js.clone(), sha256: sha.clone() });
                                cx.notify();
                            })))
                        }
                    })
                    .when(!is_folded && can_interact, |r| {
                        if is_active {
                            r.child(Button::primary(("pres-html-done", id.0)).sized(ButtonSize::Xs).label(crate::settings::tr("退出交互 (Esc)", "Done (Esc)")).on_click(cx.listener(|v, _, window, cx| {
                                v.close_webviews(window, cx);
                            })))
                        } else {
                            r.child(Button::outline(("pres-html-live", id.0)).sized(ButtonSize::Xs).label(crate::settings::tr("交互", "Interact")).on_click(cx.listener(move |v, _, window, cx| {
                                v.activate_html(id, embed_clone.clone(), window, cx);
                            })))
                        }
                    }),
            );

        let body: AnyElement = if path.is_none() {
            div().size_full().flex().items_center().justify_center().px(px(20.)).text_color(Theme::danger()).text_size(px(14.))
                .child(crate::settings::tr("HTML 附件不可用或不在当前笔记库受管理附件目录内", "HTML attachment is unavailable or outside this library's managed .assets directory"))
                .into_any_element()
        } else if is_active {
            let err = self.active_html.as_ref().and_then(|a| a.error.clone());
            div().size_full().flex().items_center().justify_center().text_size(px(13.)).text_color(if err.is_some() { Theme::danger() } else { color::muted_foreground() })
                .child(if drag.is_some() {
                    crate::localized_format!("调整尺寸中… {:.0} × {:.0}", "Resizing… {:.0} × {:.0}", frame_w, frame_h)
                } else {
                    err.unwrap_or_else(|| crate::settings::tr("交互网页已启用 · 按 Esc 返回放映", "Interactive HTML active · Press Esc to return to slides").into())
                })
                .into_any_element()
        } else if let Some(err) = &sel_err {
            let msg = match err {
                PrepareError::SelectorNotFound(s) => crate::localized_format!("未找到选区「{}」——已阻止回退展示整份报告", "Selector \"{}\" not found — blocked fallback to full report", s),
                PrepareError::InvalidSelector(s) => crate::localized_format!("CSS 选择器无效：「{}」", "Invalid CSS selector: \"{}\"", s),
                PrepareError::SourceTooLarge(_) => crate::settings::tr("HTML 附件超过 16 MB 安全大小限制", "HTML attachment exceeds the 16 MB safety limit").into(),
                PrepareError::NestingTooDeep(max) => crate::localized_format!("HTML 嵌套层级超过安全上限（{} 层）", "HTML nesting depth exceeds safety limit ({})", max),
                PrepareError::EmptySource => crate::settings::tr("HTML 附件内容为空或无法读取", "HTML attachment is empty or unreadable").into(),
            };
            div().size_full().flex().items_center().justify_center().px(px(20.)).text_color(Theme::danger()).text_size(px(14.))
                .child(msg)
                .into_any_element()
        } else {
            match preview_state {
                Some(SlidePreview::Ready(png)) => div()
                    .id(("pres-html-click", id.0))
                    .size_full()
                    .cursor_pointer()
                    .child(img(png).w_full().h_full().object_fit(ObjectFit::Contain))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                        if v.tool != DrawTool::Pointer {
                            return;
                        }
                        cx.stop_propagation();
                        v.activate_html(id, embed_clone2.clone(), window, cx);
                    }))
                    .into_any_element(),
                Some(SlidePreview::Error(err)) => html_webview::static_view(id.0, path.as_deref().unwrap(), cached.as_ref().unwrap(), h.selector.as_deref(), Some(err)),
                Some(SlidePreview::Pending) => div().size_full().flex().items_center().justify_center().text_color(color::muted_foreground()).text_size(px(13.)).child(crate::settings::tr("正在渲染静态预览…", "Rendering static preview…")).into_any_element(),
                None => html_webview::static_view(id.0, path.as_deref().unwrap(), cached.as_ref().unwrap(), h.selector.as_deref(), None),
            }
        };

        let bookmark_sidebar = if is_active
            && let Some(active) = self.active_html.as_ref().filter(|a| a.block_id == id && a.sidebar_open)
        {
            let sw = if frame_w < 480. { 164. } else { 210. };
            Some(html_webview::render_bookmark_sidebar(
                "pres-bm-sidebar",
                id,
                sw,
                &active.bookmarks,
                active.active_bookmark.as_deref(),
                |v: &mut PresentationView, window, cx| v.toggle_html_sidebar(window, cx),
                |v: &mut PresentationView, sel, window, cx| v.jump_html_bookmark(sel, window, cx),
                move |v: &mut PresentationView, sel, lbl, window, cx| v.pin_html_bookmark_as_cover(id, sel, lbl, window, cx),
                cx,
            ))
        } else {
            None
        };

        let right_resize_edge = (!is_folded).then(|| {
            div()
                .id(("pres-html-resize-w", id.0))
                .flex_none()
                .w(px(7.))
                .h_full()
                .border_l_1()
                .border_color(color::border().opacity(0.45))
                .bg(color::muted().opacity(0.35))
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorStyle::ResizeLeftRight)
                .hover(|s| s.bg(theme::ca(crate::theme::craft::N1000, 0.08)))
                .child(div().w(px(2.5)).h(px(28.)).rounded_full().bg(color::border()))
                .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    if ev.click_count >= 2 {
                        v.set_html_size(id, Some(None), None, window, cx);
                        return;
                    }
                    v.html_resize = Some(SlideHtmlResizeDrag {
                        block_id: id,
                        axis_x: true,
                        axis_y: false,
                        start_x: f32::from(ev.position.x),
                        start_y: f32::from(ev.position.y),
                        start_w: frame_w,
                        start_h: frame_h,
                        default_w: avail_w,
                        max_w,
                        mul_x,
                        current_w: frame_w,
                        current_h: frame_h,
                    });
                    cx.notify();
                }))
        });

        let resize_bar = (!is_folded).then(|| {
            div()
                .w_full()
                .h(px(10.))
                .flex()
                .items_center()
                .border_t_1()
                .border_color(color::border())
                .bg(color::muted())
                .child(
                    div()
                        .id(("pres-html-resize-h", id.0))
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::ResizeUpDown)
                        .child(div().w(px(36.)).h(px(3.)).rounded_full().bg(color::border()))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            if ev.click_count >= 2 {
                                v.set_html_size(id, None, Some(None), window, cx);
                                return;
                            }
                            v.html_resize = Some(SlideHtmlResizeDrag {
                                block_id: id,
                                axis_x: false,
                                axis_y: true,
                                start_x: f32::from(ev.position.x),
                                start_y: f32::from(ev.position.y),
                                start_w: frame_w,
                                start_h: frame_h,
                                default_w: avail_w,
                                max_w,
                                mul_x,
                                current_w: frame_w,
                                current_h: frame_h,
                            });
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id(("pres-html-resize-c", id.0))
                        .w(px(16.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::ResizeUpLeftDownRight)
                        .hover(|s| s.bg(theme::ca(crate::theme::craft::N1000, 0.08)))
                        .child(div().size(px(5.)).rounded(px(1.5)).bg(Theme::primary()))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            if ev.click_count >= 2 {
                                v.set_html_size(id, Some(None), Some(None), window, cx);
                                return;
                            }
                            v.html_resize = Some(SlideHtmlResizeDrag {
                                block_id: id,
                                axis_x: true,
                                axis_y: true,
                                start_x: f32::from(ev.position.x),
                                start_y: f32::from(ev.position.y),
                                start_w: frame_w,
                                start_h: frame_h,
                                default_w: avail_w,
                                max_w,
                                mul_x,
                                current_w: frame_w,
                                current_h: frame_h,
                            });
                            cx.notify();
                        })),
                )
        });

        let card = div()
            .relative()
            .flex_none()
            .w(px(frame_w))
            .rounded(px(crate::design::R))
            .border_1()
            .border_color(if is_active || drag.is_some() { Theme::primary() } else { color::border() })
            .bg(Theme::bg_body())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(bar)
            .when(!is_folded, |d| {
                d.child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(frame_h))
                        .overflow_hidden()
                        .flex()
                        .flex_row()
                        .children(bookmark_sidebar)
                        .child(div().relative().flex_1().min_w_0().h_full().overflow_hidden().child(body).child(recorder))
                        .children(right_resize_edge),
                )
            })
            .children(resize_bar)
            .when(drag.is_some(), |d| {
                let (a, b) = (cx.weak_entity(), cx.weak_entity());
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = a.update(cx, |v, cx| v.drag_html_resize(f32::from(ev.position.x), f32::from(ev.position.y), cx));
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = b.update(cx, |v, cx| v.end_html_resize(window, cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            });
        div()
            .w_full()
            .flex()
            .map(|d| match b.align {
                crate::model::Align::Left | crate::model::Align::Justify => d.justify_start(),
                crate::model::Align::Center => d.justify_center(),
                crate::model::Align::Right => d.justify_end(),
            })
            .child(card)
            .into_any_element()
    }

    fn block_summary_text(blocks: &[Block]) -> String {
        for b in blocks {
            let t = b.text.text.trim();
            if !t.is_empty() {
                return t.lines().next().unwrap_or(t).to_string();
            }
            let sub = Self::block_summary_text(&b.children);
            if !sub.is_empty() {
                return sub;
            }
        }
        String::new()
    }

    fn render_block(&self, (siblings, index): (&[Block], usize), depth: usize, avail_w: f32, avail_h: f32, html_h: f32, cx: &mut Context<Self>) -> AnyElement {
        if depth > 12 {
            return div().into_any_element();
        }
        let b = &siblings[index];
        let z = self.zoom;
        let is_folded = self.is_folded(b.id);
        let hidden_count = foldable_hidden_count(siblings, index);
        let has_kids = !b.children.is_empty();
        let mut node = match &b.kind {
            BlockKind::Text => {
                if has_kids {
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .child(self.render_fold_toggle(b.id, is_folded, 4. * z, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(8.))
                                .child(self.render_rich_text(&b.text, 20. * z, FontWeight::NORMAL, Theme::text()))
                                .when(is_folded, |d| {
                                    d.child(self.render_folded_pill(
                                        b.id,
                                        crate::localized_format!("已收起 {} 项", "{} hidden", hidden_count),
                                        cx,
                                    ))
                                }),
                        )
                } else {
                    div().child(self.render_rich_text(&b.text, 20. * z, FontWeight::NORMAL, Theme::text()))
                }
            }
            BlockKind::Heading { level, .. } => {
                let sz: f32 = match level {
                    1 => 36.,
                    2 => 28.,
                    3 => 23.,
                    _ => 20.,
                } * z;
                let toggle_top = ((sz * 1.5 - 22.) * 0.5).max(0.);
                let heading_text = self.render_rich_text(&b.text, sz, FontWeight::BOLD, Theme::text());
                if hidden_count > 0 {
                    div()
                        .pt(px(if *level <= 2 { 6. } else { 2. }))
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(self.render_fold_toggle(b.id, is_folded, toggle_top, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(10.))
                                .child(heading_text)
                                .when(is_folded, |d| {
                                    d.child(self.render_folded_pill(
                                        b.id,
                                        crate::localized_format!("已收起 {} 项", "{} hidden", hidden_count),
                                        cx,
                                    ))
                                }),
                        )
                } else {
                    div().pt(px(if *level <= 2 { 6. } else { 2. })).child(heading_text)
                }
            }
            BlockKind::Bullet => div()
                .flex()
                .items_start()
                .gap(px(8.))
                .when(has_kids, |d| d.child(self.render_fold_toggle(b.id, is_folded, 3. * z, cx)))
                .child(div().mt(px(11. * z)).size(px((7. * z).clamp(5., 12.))).rounded_full().bg(Theme::primary()).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(self.render_rich_text(&b.text, 19. * z, FontWeight::NORMAL, Theme::text()))
                        .when(has_kids && is_folded, |d| {
                            d.child(self.render_folded_pill(
                                b.id,
                                crate::localized_format!("已收起 {} 项", "{} hidden", hidden_count),
                                cx,
                            ))
                        }),
                ),
            BlockKind::Ordered { .. } => div()
                .flex()
                .items_start()
                .gap(px(8.))
                .when(has_kids, |d| d.child(self.render_fold_toggle(b.id, is_folded, 3. * z, cx)))
                .child(div().text_size(px(19. * z)).line_height(px(28.5 * z)).font_weight(FontWeight::MEDIUM).text_color(Theme::primary()).child(ordered_marker(ordered_number(siblings, index), depth)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(self.render_rich_text(&b.text, 19. * z, FontWeight::NORMAL, Theme::text()))
                        .when(has_kids && is_folded, |d| {
                            d.child(self.render_folded_pill(
                                b.id,
                                crate::localized_format!("已收起 {} 项", "{} hidden", hidden_count),
                                cx,
                            ))
                        }),
                ),
            BlockKind::Todo { done } => div()
                .flex()
                .items_start()
                .gap(px(8.))
                .when(has_kids, |d| d.child(self.render_fold_toggle(b.id, is_folded, 3. * z, cx)))
                .child(div().mt(px(5. * z)).size(px((18. * z).clamp(14., 28.))).rounded(px(4.)).border_1().border_color(if *done { Theme::primary() } else { color::border() }).when(*done, |d| d.bg(Theme::primary())).flex().items_center().justify_center().when(*done, |d| d.child(icon("check", (12. * z).clamp(10., 18.), gpui::white()))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(self.render_rich_text(&b.text, 19. * z, FontWeight::NORMAL, if *done { color::muted_foreground() } else { Theme::text() }))
                        .when(has_kids && is_folded, |d| {
                            d.child(self.render_folded_pill(
                                b.id,
                                crate::localized_format!("已收起 {} 项", "{} hidden", hidden_count),
                                cx,
                            ))
                        }),
                ),
            BlockKind::Code { lang, caption, max_rows, .. } => {
                let id = b.id;
                let line_count = b.text.text.lines().count().max(1);
                let lang_label = if lang.trim().is_empty() { "Code".to_string() } else { lang.clone() };
                let header = div()
                    .id(("pres-code-hdr", id.0))
                    .w_full()
                    .px(px(12.))
                    .py(px(6.))
                    .when(!is_folded, |d| d.border_b_1().border_color(color::border()))
                    .bg(color::muted())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                        cx.stop_propagation();
                        v.toggle_fold(id, window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(self.render_fold_toggle(id, is_folded, 0., cx))
                            .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(Theme::text()).child(lang_label))
                            .when_some(caption.as_ref().filter(|c| !c.trim().is_empty()), |d, cap| {
                                d.child(div().text_size(px(12.5)).text_color(color::muted_foreground()).child(cap.clone()))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(color::muted_foreground())
                                    .child(crate::localized_format!("{} 行", "{} lines", line_count)),
                            )
                            .when(is_folded, |d| d.child(Badge::outline(crate::settings::tr("已收起", "Collapsed")))),
                    );
                let mut card = div()
                    .w_full()
                    .rounded(px(crate::design::R))
                    .border_1()
                    .border_color(color::border())
                    .bg(Theme::code_bg())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(header);
                if !is_folded {
                    let spans = crate::highlight::spans(lang, &b.text.text);
                    let mut code_runs = vec![];
                    let mut pos = 0;
                    for (r, c, italic) in spans {
                        if r.start > pos {
                            code_runs.push(TextRun { len: r.start - pos, font: font(theme::MONO_FONT), color: Theme::text_code(), background_color: None, underline: None, strikethrough: None });
                        }
                        let mut f = font(theme::MONO_FONT);
                        if italic { f.style = FontStyle::Italic; }
                        code_runs.push(TextRun { len: r.len(), font: f, color: c, background_color: None, underline: None, strikethrough: None });
                        pos = r.end;
                    }
                    if pos < b.text.text.len() {
                        code_runs.push(TextRun { len: b.text.text.len() - pos, font: font(theme::MONO_FONT), color: Theme::text_code(), background_color: None, underline: None, strikethrough: None });
                    }
                    let default_max = (avail_h * 0.65 * z).max(200.);
                    let line_h = 23. * z;
                    let pad = 16. * z;
                    let max_h = match crate::model::normalize_code_max_rows(*max_rows) {
                        Some(rows) => (f32::from(rows) * line_h + pad * 2.).min(default_max),
                        None => default_max,
                    };
                    card = card.child(
                        div()
                            .id(("pres-code", id.0))
                            .w_full()
                            .max_h(px(max_h))
                            .p(px(pad))
                            .overflow_scroll()
                            .font_family(theme::MONO_FONT)
                            .text_size(px(15. * z))
                            .line_height(px(line_h))
                            .child(if b.text.text.is_empty() { StyledText::new(" ") } else { StyledText::new(b.text.text.clone()).with_runs(code_runs) }),
                    );
                }
                return card.into_any_element();
            }
            BlockKind::Quote => {
                let mut body = div().flex_1().min_w_0().flex().flex_col().gap(px(8.));
                if has_kids && is_folded {
                    let sum = Self::block_summary_text(&b.children);
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.))
                            .when(!sum.is_empty(), |d| {
                                d.child(div().text_size(px(17.)).text_color(color::muted_foreground()).child(sum))
                            })
                            .child(self.render_folded_pill(
                                b.id,
                                crate::localized_format!("已收起 {} 项", "{} hidden", hidden_count),
                                cx,
                            )),
                    );
                } else {
                    for i in visible_sibling_indices(&b.children, &self.folded) {
                        body = body.child(self.render_block((&b.children, i), depth + 1, avail_w - 48., avail_h, html_h, cx));
                    }
                }
                return div()
                    .pl(px(14.))
                    .py(px(4.))
                    .border_l_4()
                    .border_color(Theme::primary())
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .when(has_kids, |d| d.child(self.render_fold_toggle(b.id, is_folded, 2., cx)))
                    .child(body)
                    .into_any_element();
            }
            BlockKind::Callout { emoji, bg, border, .. } => {
                let fill = bg.as_ref().and_then(|c| theme::callout_bg(&c.0)).unwrap_or_else(color::muted);
                let rim = border.as_ref().and_then(|c| theme::callout_border(&c.0)).unwrap_or_else(color::border);
                let mut col = div().flex_1().min_w_0().flex().flex_col().gap(px(6.));
                if has_kids && is_folded {
                    let sum = Self::block_summary_text(&b.children);
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.))
                            .when(!sum.is_empty(), |d| {
                                d.child(div().text_size(px(17.)).font_weight(FontWeight::MEDIUM).text_color(Theme::text()).child(sum))
                            })
                            .child(self.render_folded_pill(
                                b.id,
                                crate::localized_format!("已收起 {} 项", "{} hidden", hidden_count),
                                cx,
                            )),
                    );
                } else {
                    for i in visible_sibling_indices(&b.children, &self.folded) {
                        col = col.child(self.render_block((&b.children, i), depth + 1, avail_w - 76., avail_h, html_h, cx));
                    }
                }
                return div()
                    .w_full()
                    .p(px(14.))
                    .rounded(px(crate::design::R))
                    .border_1()
                    .border_color(rim)
                    .bg(fill)
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .when(has_kids, |d| d.child(self.render_fold_toggle(b.id, is_folded, 4., cx)))
                    .child(div().text_size(px(22.)).child(emoji.clone()))
                    .child(col)
                    .into_any_element();
            }
            BlockKind::Divider | BlockKind::SlideBreak => div().w_full().my(px(8.)).h(px(1.)).bg(color::border()),
            BlockKind::Image { src, caption, .. } => {
                let max_h = (avail_h * 0.72 * z).clamp(180., 1200.);
                let media = match image_path(src).filter(|p| p.is_file()) {
                    Some(p) => div().w_full().max_h(px(max_h)).flex().justify_center()
                        .child(img(p).max_h(px(max_h)).max_w_full().object_fit(ObjectFit::Contain))
                        .into_any_element(),
                    None => div().py(px(20.)).text_size(px(14. * z)).text_color(color::muted_foreground()).child(crate::settings::tr("图片不可用", "Image unavailable")).into_any_element(),
                };
                div().w_full().flex().flex_col().items_center().gap(px(8.))
                    .child(media)
                    .when_some(caption.as_ref().filter(|c| !c.is_empty()), |d, cap| {
                        d.child(div().text_size(px(14. * z)).text_color(color::muted_foreground()).child(cap.clone()))
                    })
            }
            BlockKind::Table(t) => return self.render_table(b.id, t, avail_h),
            BlockKind::HtmlEmbed(h) => return self.render_html_block(b, h, avail_w, html_h, cx),
            BlockKind::Grid => {
                let mut row = div().w_full().flex().gap(px(20.));
                let ncols = b.children.len().max(1) as f32;
                for col in &b.children {
                    let mut cdiv = div().flex_1().min_w_0().flex().flex_col().gap(px(10.));
                    for i in visible_sibling_indices(&col.children, &self.folded) {
                        cdiv = cdiv.child(self.render_block((&col.children, i), depth + 1, avail_w / ncols, avail_h, html_h, cx));
                    }
                    row = row.child(cdiv);
                }
                return row.into_any_element();
            }
            BlockKind::Column { .. } => {
                let mut col = div().flex().flex_col().gap(px(10.));
                for i in visible_sibling_indices(&b.children, &self.folded) {
                    col = col.child(self.render_block((&b.children, i), depth + 1, avail_w, avail_h, html_h, cx));
                }
                return col.into_any_element();
            }
            BlockKind::File(f) => div().px(px(14.)).py(px(10.)).rounded(px(crate::design::R)).border_1().border_color(color::border()).bg(color::muted()).flex().items_center().gap(px(8.))
                .child(icon("paperclip", 16. * z, Theme::icon()))
                .child(div().text_size(px(15. * z)).child(f.name.clone())),
            BlockKind::DataTable(t) => {
                let grid = fdl_core::table::block_grid(&crate::store::Store::active_dir(), t);
                let max_h = (avail_h * 0.65 * z).clamp(220., 1200.);
                let mut rows_el = div().flex().flex_col().w_full();
                for (i, row) in grid.iter().enumerate() {
                    let mut r_el = div().flex().w_full().border_b_1().border_color(color::border()).when(i == 0, |d| d.bg(color::muted()));
                    for cell in row {
                        r_el = r_el.child(div().min_w(px(110. * z)).flex_1().px(px(10. * z)).py(px(6. * z)).border_r_1().border_color(color::border()).text_size(px(14. * z)).child(cell.clone()));
                    }
                    rows_el = rows_el.child(r_el);
                }
                return div().id(("pres-dt", b.id.0)).w_full().max_h(px(max_h)).rounded(px(crate::design::R)).border_1().border_color(color::border()).overflow_scroll().child(rows_el).into_any_element();
            }
            BlockKind::Board(bd) => {
                let board = bd.clone();
                let h = (bd.height * z).clamp(180., (avail_h * 0.72 * z).max(240.));
                div().w_full().h(px(h)).rounded(px(crate::design::R)).border_1().border_color(color::border()).bg(crate::board::render::canvas_color(bd)).overflow_hidden()
                    .child(canvas(|_, _, _| {}, move |bounds, _, window, cx| crate::board::render::paint_card(&board, bounds, window, cx)).size_full())
            }
            BlockKind::Countdown(_) | BlockKind::SubPageList | BlockKind::Raw { .. } => div(),
        };
        if has_kids && !b.kind.is_container() && !is_folded {
            let mut kids = div().pl(px(28. * z)).mt(px(6. * z)).flex().flex_col().gap(px(8. * z));
            for i in visible_sibling_indices(&b.children, &self.folded) {
                kids = kids.child(self.render_block((&b.children, i), depth + 1, (avail_w - 28.).max(200.), avail_h, html_h, cx));
            }
            node = div().flex().flex_col().child(node).child(kids);
        }
        node.into_any_element()
    }

    fn render_slide(&self, slide: &Slide, avail_w: f32, avail_h: f32, cx: &mut Context<Self>) -> AnyElement {
        let promoted_h1_id = slide.header_h1.as_ref().and_then(|h| h.block_id);
        let promoted_h1_idx = promoted_h1_id
            .and_then(|id| slide.blocks.iter().position(|b| b.id == id));
        let title_shown_in_header = slide.header_h1.as_ref().is_some_and(|h| {
            h.is_doc_title || (self.deck.icon.is_none() && h.text.text.trim() == self.deck.title.text.trim())
        });
        let show_doc_title = slide.show_title && !self.deck.title.is_empty() && !title_shown_in_header;

        let visible_indices = visible_sibling_indices(&slide.blocks, &self.folded);
        let html_count = count_visible_unfolded_html(slide, &self.folded);
        let visible_body_count = visible_indices
            .iter()
            .filter(|&&i| Some(i) != promoted_h1_idx)
            .count();
        let non_html_count = visible_body_count.saturating_sub(html_count);
        let reserved_for_text = (non_html_count as f32 * 44.).min(avail_h * 0.38) + if show_doc_title { 72. } else { 0. };
        let html_h = if html_count > 0 {
            ((avail_h - reserved_for_text - 64.) / html_count as f32).clamp(340., 800.)
        } else {
            460.
        };

        let z = self.zoom;
        let mut col = div()
            .relative()
            .w_full()
            .max_w(px(1400.))
            .min_h(px(avail_h))
            .mx_auto()
            .px(px(48.))
            .py(px(if slide.header_h1.is_some() { 24. } else { 36. }))
            .flex()
            .flex_col()
            .gap(px(16. * z));

        if show_doc_title {
            col = col.child(
                div()
                    .pb(px(12. * z))
                    .border_b_1()
                    .border_color(color::border())
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when_some(self.deck.icon.clone(), |d, em| d.child(div().text_size(px(34. * z)).child(em)))
                    .child(self.render_rich_text(&self.deck.title, 40. * z, FontWeight::BOLD, Theme::text())),
            );
        }

        let content_w = avail_w.min(1304.);
        let mut rendered_body = 0usize;
        let mut promoted_folded_info: Option<(BlockId, usize)> = None;
        for i in visible_indices {
            if let Some(h1_idx) = promoted_h1_idx {
                if i < h1_idx {
                    let b = &slide.blocks[i];
                    if matches!(b.kind, BlockKind::Text) && b.text.text.trim().is_empty() && b.children.is_empty() {
                        continue;
                    }
                }
                if i == h1_idx {
                    let h1 = &slide.blocks[i];
                    if self.is_folded(h1.id) {
                        let cnt = foldable_hidden_count(&slide.blocks, i);
                        if cnt > 0 {
                            promoted_folded_info = Some((h1.id, cnt));
                        }
                    } else if !h1.children.is_empty() {
                        for ci in visible_sibling_indices(&h1.children, &self.folded) {
                            col = col.child(self.render_block((&h1.children, ci), 0, content_w, avail_h, html_h, cx));
                            rendered_body += 1;
                        }
                    }
                    continue;
                }
            }
            col = col.child(self.render_block((&slide.blocks, i), 0, content_w, avail_h, html_h, cx));
            rendered_body += 1;
        }

        if rendered_body == 0 {
            if let Some((h1_id, cnt)) = promoted_folded_info {
                col = col.child(
                    div()
                        .py(px(36.))
                        .flex()
                        .justify_center()
                        .child(self.render_folded_pill(
                            h1_id,
                            crate::localized_format!("本节已收起 {} 项 · 点击展开", "{} items collapsed · Click to expand", cnt),
                            cx,
                        )),
                );
            } else if !show_doc_title && slide.header_h1.is_none() {
                col = col.child(
                    div()
                        .py(px(48.))
                        .text_center()
                        .text_size(px(18.))
                        .text_color(color::muted_foreground())
                        .child(crate::settings::tr("（空白页）", "(Empty slide)")),
                );
            }
        }

        let origin_ref = self.slide_origin.clone();
        let strokes = self.ink.strokes(slide.index).to_vec();
        let active_stroke = self.ink.active_for(slide.index).cloned();
        let ink_canvas = canvas(
            move |bounds, _, _| {
                *origin_ref.borrow_mut() = bounds.origin;
            },
            move |bounds, _, window, _| {
                paint_strokes(&strokes, active_stroke.as_ref(), bounds.origin, window);
            },
        )
        .absolute()
        .inset_0();
        col = col.child(ink_canvas);

        if self.tool != DrawTool::Pointer {
            let draw_cursor = match self.tool {
                DrawTool::Eraser => CursorStyle::PointingHand,
                _ => CursorStyle::Crosshair,
            };
            let dragging = self.ink.active.is_some() || self.erasing;
            let overlay = div()
                .id("pres-ink-overlay")
                .absolute()
                .inset_0()
                .cursor(draw_cursor)
                .on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    window.focus(&v.focus, cx);
                    v.begin_ink_pointer(ev.position, cx);
                }))
                .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, _, cx| {
                    if v.ink.active.is_some() || v.erasing {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            v.move_ink_pointer(ev.position, cx);
                        } else {
                            v.end_ink_pointer(cx);
                        }
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, cx| {
                    v.end_ink_pointer(cx);
                }))
                .when(dragging, |d| {
                    let (mv, up) = (cx.weak_entity(), cx.weak_entity());
                    d.child(
                        canvas(
                            |_, _, _| {},
                            move |_, _, window, _| {
                                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                    if phase == DispatchPhase::Capture {
                                        let _ = mv.update(cx, |v, cx| {
                                            if ev.pressed_button == Some(MouseButton::Left) {
                                                v.move_ink_pointer(ev.position, cx);
                                            } else {
                                                v.end_ink_pointer(cx);
                                            }
                                        });
                                    }
                                });
                                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                    if phase == DispatchPhase::Capture {
                                        let _ = up.update(cx, |v, cx| v.end_ink_pointer(cx));
                                    }
                                });
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                });
            col = col.child(overlay);
        }

        col.into_any_element()
    }

    fn render_notes_drawer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let cur = self.current;
        let total = self.deck.len().max(1);
        let summary = slide_summary(&self.deck, cur);
        let unsaved = self.unsaved_note_count(cx);
        let total_notes = self.notes.len();
        let field_focused = self.note_field.read(cx).focus_handle(cx).is_focused(window);
        let visible_notes: Vec<PresNote> = self
            .notes
            .iter()
            .filter(|n| self.notes_all_slides || n.slide_index == cur)
            .cloned()
            .collect();

        let mut list = div()
            .id("pres-notes-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(14.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.));

        if visible_notes.is_empty() {
            list = list.child(
                div()
                    .py(px(28.))
                    .px(px(12.))
                    .text_center()
                    .text_size(px(12.5))
                    .text_color(color::muted_foreground())
                    .child(if self.notes_all_slides {
                        crate::settings::tr("尚未记录任何演示笔记", "No presentation notes yet")
                    } else {
                        crate::settings::tr("本页暂无笔记，在下方输入后按 Enter 快速添加", "No notes on this slide yet — type below and press Enter")
                    }),
            );
        } else {
            for note in visible_notes {
                let nid = note.id;
                let slide_no = note.slide_index + 1;
                let slide_idx = note.slide_index;
                list = list.child(
                    div()
                        .id(("pres-note-row", nid))
                        .w_full()
                        .p(px(10.))
                        .rounded(px(crate::design::R))
                        .border_1()
                        .border_color(color::border())
                        .bg(color::card())
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            Button::ghost(("pres-note-jump", nid))
                                                .sized(ButtonSize::Xs)
                                                .label(format!("P{slide_no}"))
                                                .on_click(cx.listener(move |v, _, window, cx| {
                                                    v.goto(slide_idx, window, cx);
                                                })),
                                        )
                                        .when(note.saved, |d| d.child(Badge::new(crate::settings::tr("已写入", "Saved"))))
                                        .when(!note.saved, |d| d.child(Badge::outline(crate::settings::tr("待写入", "Unsaved")))),
                                )
                                .child(
                                    Button::ghost(("pres-note-del", nid))
                                        .sized(ButtonSize::Xs)
                                        .icon("x")
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            v.notes.retain(|n| n.id != nid);
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(8.))
                                .child(if note.is_todo {
                                    div()
                                        .id(("pres-note-chk", nid))
                                        .mt(px(2.))
                                        .size(px(16.))
                                        .flex_none()
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(if note.done { Theme::primary() } else { color::border() })
                                        .when(note.done, |d| d.bg(Theme::primary()))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .when(note.done, |d| d.child(icon("check", 11., gpui::white())))
                                        .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Some(n) = v.notes.iter_mut().find(|n| n.id == nid) {
                                                n.done = !n.done;
                                                n.saved = false;
                                                cx.notify();
                                            }
                                        }))
                                        .into_any_element()
                                } else {
                                    div().mt(px(7.)).size(px(5.)).rounded_full().bg(Theme::primary()).flex_none().into_any_element()
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(13.))
                                        .line_height(px(19.))
                                        .text_color(if note.is_todo && note.done { color::muted_foreground() } else { Theme::text() })
                                        .child(note.text),
                                ),
                        ),
                );
            }
        }

        div()
            .id("pres-notes-drawer")
            .w(px(340.))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(color::border())
            .bg(Theme::bg_body())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(color::border())
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icon("sticky-note", 15., Theme::primary()))
                                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(crate::settings::tr("演示笔记", "Slide Notes")))
                                    .child(Badge::outline(format!("{} / {}", cur + 1, total))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        Button::ghost("pres-notes-scope")
                                            .sized(ButtonSize::Xs)
                                            .selected(self.notes_all_slides)
                                            .label(if self.notes_all_slides {
                                                crate::settings::tr("全部页", "All slides")
                                            } else {
                                                crate::settings::tr("仅本页", "This slide")
                                            })
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.notes_all_slides = !v.notes_all_slides;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::ghost("pres-notes-close")
                                            .sized(ButtonSize::Xs)
                                            .icon("x")
                                            .on_click(cx.listener(|v, _, window, cx| {
                                                v.toggle_notes(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(summary, |d, sum| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(color::muted_foreground())
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(sum),
                        )
                    }),
            )
            .child(list)
            .child(
                div()
                    .p(px(12.))
                    .border_t_1()
                    .border_color(color::border())
                    .bg(color::muted())
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        Toggle::new("pres-note-bullet")
                                            .sized(ToggleSize::Sm)
                                            .pressed(!self.note_is_todo)
                                            .icon("list")
                                            .label(crate::settings::tr("要点", "Bullet"))
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.note_is_todo = false;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Toggle::new("pres-note-todo")
                                            .sized(ToggleSize::Sm)
                                            .pressed(self.note_is_todo)
                                            .icon("list-todo")
                                            .label(crate::settings::tr("待办", "Todo"))
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.note_is_todo = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                Button::primary("pres-note-add")
                                    .sized(ButtonSize::Xs)
                                    .label(crate::settings::tr("添加", "Add"))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.add_note_from_field(cx);
                                    })),
                            ),
                    )
                    .child(
                        Textarea::new("pres-note-textarea")
                            .focused(field_focused)
                            .min_h(px(72.))
                            .max_h(px(140.))
                            .overflow_y_scroll()
                            .child(self.note_field.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(color::muted_foreground())
                                    .child(if let Some(msg) = &self.notes_status {
                                        msg.clone()
                                    } else if unsaved > 0 {
                                        crate::localized_format!("{} 条待写入原文档", "{} unsaved", unsaved)
                                    } else if total_notes > 0 {
                                        crate::settings::tr("全部已写入原文档", "All notes saved").to_string()
                                    } else {
                                        crate::settings::tr("按页分组写入原文档末尾", "Appends grouped by slide").to_string()
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        Button::ghost("pres-notes-copy")
                                            .sized(ButtonSize::Xs)
                                            .disabled(total_notes == 0 && unsaved == 0)
                                            .label(crate::settings::tr("复制", "Copy"))
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.copy_notes_markdown(cx);
                                            })),
                                    )
                                    .child(
                                        Button::primary("pres-notes-save")
                                            .sized(ButtonSize::Xs)
                                            .disabled(unsaved == 0)
                                            .label(crate::settings::tr("写入原文档", "Save to Doc"))
                                            .on_click(cx.listener(|v, _, window, cx| {
                                                v.save_notes_to_doc(false, window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for PresentationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.html_boxes.borrow_mut().clear();
        self.needed_keys.borrow_mut().clear();

        let vp = window.viewport_size();
        let hud_h = 54.;
        let drawer_w = if self.notes_open { 340. } else { 0. };
        let total = self.deck.len().max(1);
        let cur = self.current.min(total - 1);
        let slide = self.deck.slides[cur].clone();
        let header_h = match &slide.header_h1 {
            Some(h) if h.block_id.is_some() || (h.is_doc_title && slide.show_title) => 68.,
            Some(_) => 52.,
            None => 0.,
        };
        let avail_w = (f32::from(vp.width) - drawer_w - 96.).max(360.);
        let avail_h = (f32::from(vp.height) - hud_h - header_h - 32.).max(260.);
        let (_, _, collapse_targets, all_collapsed) = self.slide_collapse_state(&slide);
        let has_foldable = !collapse_targets.is_empty();
        let clip_ref = self.slide_clip.clone();
        let title_str = crate::model::display_title(&self.deck.title.text);
        let active_is_html = self.active_html.is_some();
        let tool = self.tool;
        let cur_color = self.current_color();
        let can_undo = self.ink.can_undo(cur);
        let has_ink = self.ink.has_strokes(cur);
        let note_count = self.notes.len();
        let unsaved_notes = self.unsaved_note_count(cx);

        // Build slide elements FIRST so static HTML previews are enqueued, then
        // immediately pump the worker on this frame (zero idle hang).
        let header_h1_el = slide
            .header_h1
            .as_ref()
            .map(|hdr| self.render_header_h1(&slide, hdr, cx));
        let slide_el = self.render_slide(&slide, avail_w, avail_h, cx);
        let notes_drawer = self.notes_open.then(|| self.render_notes_drawer(window, cx));
        self.sync_webviews(window, cx);

        let entity = cx.entity();
        let stage_clip_zoom = self.slide_clip.clone();
        let zoom_badge = self.zoom_badge_el(hud_h + 14., drawer_w + 20., window);
        let zoom_pct = (self.zoom * 100.).round() as u32;
        let zoom_modified = (self.zoom - 1.0).abs() > 0.001;
        let sync_canvas = canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                entity.update(cx, |v, cx| v.sync_webviews(window, cx));
                let e_scroll = entity.clone();
                let clip_scroll = stage_clip_zoom.clone();
                window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !ev.modifiers.control || ev.modifiers.alt {
                        return;
                    }
                    let steps = crate::zoom::wheel_zoom_steps(ev.delta);
                    if steps == 0. {
                        return;
                    }
                    let over_stage = clip_scroll.borrow().is_none_or(|b| b.contains(&ev.position));
                    if !over_stage {
                        return;
                    }
                    let blocked = {
                        let v = e_scroll.read(cx);
                        v.script_confirm.is_some() || v.exit_confirm
                    };
                    if blocked {
                        return;
                    }
                    cx.stop_propagation();
                    window.prevent_default();
                    e_scroll.update(cx, |v, cx| v.zoom_gesture(steps, cx));
                });
                const PINCH_STEP: f32 = 0.08;
                let e_pinch = entity.clone();
                let clip_pinch = stage_clip_zoom.clone();
                window.on_mouse_event(move |ev: &PinchEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if !clip_pinch.borrow().is_none_or(|b| b.contains(&ev.position)) {
                        return;
                    }
                    let blocked = {
                        let v = e_pinch.read(cx);
                        v.script_confirm.is_some() || v.exit_confirm
                    };
                    if blocked {
                        return;
                    }
                    cx.stop_propagation();
                    e_pinch.update(cx, |v, cx| v.zoom_gesture(ev.delta / PINCH_STEP, cx));
                });
            },
        )
        .absolute()
        .inset_0();

        let script_modal = self.script_confirm.as_ref().map(|m| {
            let hash_short = &m.sha256[..m.sha256.len().min(12)];
            let block_id = m.block_id;
            let p = m.path.clone();
            let sha = m.sha256.clone();
            fn find_embed(blocks: &[Block], id: BlockId) -> Option<HtmlEmbed> {
                for b in blocks {
                    if b.id == id && let BlockKind::HtmlEmbed(h) = &b.kind {
                        return Some(h.clone());
                    }
                    if let Some(found) = find_embed(&b.children, id) {
                        return Some(found);
                    }
                }
                None
            }
            let embed = find_embed(&slide.blocks, block_id);
            scrim()
                .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        cx.stop_propagation();
                        window.prevent_default();
                        v.handle_escape(window, cx);
                    }
                }))
                .child(
                    Dialog::alert("pres-script-confirm")
                        .w(px(460.))
                        .title(crate::settings::tr("允许此 HTML 附件运行受限脚本？", "Allow restricted scripts for this HTML attachment?"))
                        .description(crate::localized_format!(
                            "文件：{}（内容指纹 {}…）\n仅对当前精确内容生效，内容变更后自动撤回；仍禁止联网、外部导航、弹窗、下载与本地文件读取。",
                            "File: {} (hash {}…)\nTrust applies only to this exact content and resets if modified. Network, navigation, popups, downloads, and local file access remain blocked.",
                            m.name,
                            hash_short
                        ))
                        .footer(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(Button::outline("pres-js-no").label(crate::settings::tr("取消", "Cancel")).on_click(cx.listener(|v, _, window, cx| {
                                    v.script_confirm = None;
                                    window.focus(&v.focus, cx);
                                    cx.notify();
                                })))
                                .child(Button::primary("pres-js-yes").label(crate::settings::tr("允许受限脚本", "Allow Restricted Scripts")).on_click(cx.listener(move |v, _, window, cx| {
                                    v.script_confirm = None;
                                    html_webview::set_script_trusted(&p, &sha, true);
                                    v.invalidate_previews();
                                    if let Some(h) = embed.clone() {
                                        v.activate_html(block_id, h, window, cx);
                                    } else {
                                        window.focus(&v.focus, cx);
                                    }
                                    cx.notify();
                                }))),
                        ),
                )
        });

        let exit_modal = self.exit_confirm.then(|| {
            scrim()
                .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        cx.stop_propagation();
                        window.prevent_default();
                        v.handle_escape(window, cx);
                    }
                }))
                .child(
                    Dialog::alert("pres-exit-confirm")
                        .w(px(440.))
                        .title(crate::settings::tr("有尚未写入原文档的演示笔记", "Unsaved presentation notes"))
                        .description(crate::localized_format!(
                            "本次演示记录了 {} 条待保存笔记。是否在退出演示前按页写入当前文档末尾？",
                            "You have {} unsaved presentation note(s). Append them grouped by slide to the end of this note before exiting?",
                            unsaved_notes
                        ))
                        .footer(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(Button::ghost("pres-exit-cancel").label(crate::settings::tr("继续演示", "Stay")).on_click(cx.listener(|v, _, window, cx| {
                                    v.exit_confirm = false;
                                    window.focus(&v.focus, cx);
                                    cx.notify();
                                })))
                                .child(Button::outline("pres-exit-discard").label(crate::settings::tr("丢弃并退出", "Discard & Exit")).on_click(cx.listener(|v, _, window, cx| {
                                    v.exit_confirm = false;
                                    v.close_webviews(window, cx);
                                    cx.emit(PresentationEvent::Exit);
                                })))
                                .child(Button::primary("pres-exit-save").label(crate::settings::tr("写入并退出", "Save & Exit")).on_click(cx.listener(|v, _, window, cx| {
                                    v.save_notes_to_doc(true, window, cx);
                                }))),
                        ),
                )
        });

        let color_bar = (matches!(tool, DrawTool::Highlighter | DrawTool::Pen)).then(|| {
            let mut row = div().flex().items_center().gap(px(4.));
            for c in InkColor::ALL {
                let active = c == cur_color;
                row = row.child(
                    div()
                        .id(("pres-ink-color", c as usize))
                        .size(px(22.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .border_2()
                        .border_color(if active { Theme::primary() } else { gpui::transparent_black() })
                        .tip_above(c.label(), None)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            v.set_color(c, cx);
                        }))
                        .child(div().size(px(14.)).rounded_full().bg(c.swatch()).border_1().border_color(color::border())),
                );
            }
            row = row.child(Separator::new().vertical().h(px(16.)).mx(px(2.)));
            for sz in StrokeSize::ALL {
                let active = sz == self.stroke_size;
                row = row.child(
                    Button::ghost(("pres-ink-sz", sz as usize))
                        .sized(ButtonSize::Xs)
                        .selected(active)
                        .label(sz.label())
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.stroke_size = sz;
                            cx.notify();
                        })),
                );
            }
            row
        });

        div()
            .id("presentation-root")
            .key_context("Presentation")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(Theme::bg_body())
            .text_color(Theme::text())
            .font_family(theme::ui_family())
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                let typing = v.note_field.read(cx).focus_handle(cx).is_focused(window);
                let modal = v.script_confirm.is_some() || v.exit_confirm;
                let cmd = ev.keystroke.modifiers.secondary(cx);
                let key = ev.keystroke.key.as_str();
                if key == "escape" {
                    cx.stop_propagation();
                    window.prevent_default();
                    v.handle_escape(window, cx);
                    return;
                }
                if typing || modal {
                    return;
                }
                if cmd && key == "z" && !v.active_html.is_some() {
                    if v.ink.undo(v.current) {
                        cx.stop_propagation();
                        window.prevent_default();
                        cx.notify();
                    }
                    return;
                }
                if ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform || ev.keystroke.modifiers.alt {
                    return;
                }
                match key {
                    "right" | "down" | "pagedown" | "space" if v.active_html.is_none() => {
                        cx.stop_propagation();
                        window.prevent_default();
                        v.next_slide(window, cx);
                    }
                    "left" | "up" | "pageup" | "backspace" if v.active_html.is_none() => {
                        cx.stop_propagation();
                        window.prevent_default();
                        v.prev_slide(window, cx);
                    }
                    "home" if v.active_html.is_none() => {
                        cx.stop_propagation();
                        v.goto(0, window, cx);
                    }
                    "end" if v.active_html.is_none() => {
                        cx.stop_propagation();
                        let last = v.deck.len().saturating_sub(1);
                        v.goto(last, window, cx);
                    }
                    "v" | "1" => {
                        cx.stop_propagation();
                        v.set_tool(DrawTool::Pointer, window, cx);
                    }
                    "h" | "2" => {
                        cx.stop_propagation();
                        v.set_tool(DrawTool::Highlighter, window, cx);
                    }
                    "p" | "3" => {
                        cx.stop_propagation();
                        v.set_tool(DrawTool::Pen, window, cx);
                    }
                    "e" | "4" => {
                        cx.stop_propagation();
                        v.set_tool(DrawTool::Eraser, window, cx);
                    }
                    "n" => {
                        cx.stop_propagation();
                        v.toggle_notes(window, cx);
                    }
                    "c" if v.active_html.is_none() => {
                        cx.stop_propagation();
                        v.toggle_slide_collapse(window, cx);
                    }
                    _ => {}
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|v, _, window, cx| {
                if v.active_html.is_some() {
                    v.close_webviews(window, cx);
                } else {
                    window.focus(&v.focus, cx);
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .children(header_h1_el)
                            .child(
                                div()
                                    .id("presentation-stage")
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .w_full()
                                    .overflow_y_scroll()
                                    .child(slide_el)
                                    .child(
                                        canvas(move |b, _, _| { *clip_ref.borrow_mut() = Some(b); }, |_, _, _, _| {})
                                            .absolute()
                                            .inset_0(),
                                    ),
                            ),
                    )
                    .children(notes_drawer),
            )
            .child(sync_canvas)
            .child(
                div()
                    .h(px(hud_h))
                    .flex_none()
                    .w_full()
                    .px(px(16.))
                    .border_t_1()
                    .border_color(color::border())
                    .bg(color::muted())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(div().max_w(px(190.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(title_str))
                            .child(Button::ghost("pres-restart").sized(ButtonSize::Xs).label(crate::settings::tr("从头", "Start")).on_click(cx.listener(|v, _, window, cx| {
                                v.goto(0, window, cx);
                            })))
                            .child(Separator::new().vertical().h(px(18.)))
                            .child(Button::outline("pres-prev").sized(ButtonSize::Xs).disabled(cur == 0).icon("chevron-left").on_click(cx.listener(|v, _, window, cx| {
                                v.prev_slide(window, cx);
                            })))
                            .child(Badge::primary(format!("{} / {}", cur + 1, total)))
                            .child(Button::outline("pres-next").sized(ButtonSize::Xs).disabled(cur + 1 >= total).icon("chevron-right").on_click(cx.listener(|v, _, window, cx| {
                                v.next_slide(window, cx);
                            }))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                Toggle::new("pres-tool-ptr")
                                    .sized(ToggleSize::Sm)
                                    .pressed(tool == DrawTool::Pointer)
                                    .icon("pointer")
                                    .tip_above(crate::settings::tr("指针 (V)", "Pointer (V)"), None)
                                    .on_click(cx.listener(|v, _, window, cx| v.set_tool(DrawTool::Pointer, window, cx))),
                            )
                            .child(
                                Toggle::new("pres-tool-hi")
                                    .sized(ToggleSize::Sm)
                                    .pressed(tool == DrawTool::Highlighter)
                                    .icon("palette")
                                    .label(crate::settings::tr("荧光笔", "Highlight"))
                                    .tip_above(crate::settings::tr("荧光笔 (H)", "Highlighter (H)"), None)
                                    .on_click(cx.listener(|v, _, window, cx| v.set_tool(DrawTool::Highlighter, window, cx))),
                            )
                            .child(
                                Toggle::new("pres-tool-pen")
                                    .sized(ToggleSize::Sm)
                                    .pressed(tool == DrawTool::Pen)
                                    .icon("pen-line")
                                    .label(crate::settings::tr("标注笔", "Pen"))
                                    .tip_above(crate::settings::tr("标注笔 (P)", "Pen (P)"), None)
                                    .on_click(cx.listener(|v, _, window, cx| v.set_tool(DrawTool::Pen, window, cx))),
                            )
                            .child(
                                Toggle::new("pres-tool-eraser")
                                    .sized(ToggleSize::Sm)
                                    .pressed(tool == DrawTool::Eraser)
                                    .icon("eraser")
                                    .tip_above(crate::settings::tr("橡皮擦 (E)", "Eraser (E)"), None)
                                    .on_click(cx.listener(|v, _, window, cx| v.set_tool(DrawTool::Eraser, window, cx))),
                            )
                            .children(color_bar)
                            .when(can_undo || has_ink, |d| d.child(Separator::new().vertical().h(px(16.)).mx(px(2.))))
                            .when(can_undo, |d| {
                                d.child(
                                    Button::ghost("pres-ink-undo")
                                        .sized(ButtonSize::Xs)
                                        .icon("arrow-undo")
                                        .tip_above(crate::settings::tr("撤销笔迹 (Ctrl+Z)", "Undo stroke (Ctrl+Z)"), None)
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            if v.ink.undo(v.current) {
                                                cx.notify();
                                            }
                                        })),
                                )
                            })
                            .when(has_ink, |d| {
                                d.child(
                                    Button::ghost("pres-ink-clear")
                                        .sized(ButtonSize::Xs)
                                        .icon("bin")
                                        .tip_above(crate::settings::tr("清空本页笔迹", "Clear slide ink"), None)
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            if v.ink.clear_slide(v.current) {
                                                cx.notify();
                                            }
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when(zoom_modified, |d| {
                                d.child(
                                    Button::ghost("pres-zoom-reset")
                                        .sized(ButtonSize::Xs)
                                        .label(format!("{zoom_pct}%"))
                                        .tip_above(crate::settings::tr("重置缩放 (Ctrl+0)", "Reset zoom (Ctrl+0)"), None)
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.zoom_step(None, cx);
                                        })),
                                )
                            })
                            .when(has_foldable, |d| {
                                d.child(
                                    Button::ghost("pres-collapse-all")
                                        .sized(ButtonSize::Xs)
                                        .icon("chevrons-up-down")
                                        .selected(all_collapsed)
                                        .label(if all_collapsed {
                                            crate::settings::tr("展开内容", "Expand")
                                        } else {
                                            crate::settings::tr("收起内容", "Collapse")
                                        })
                                        .tip_above(
                                            if all_collapsed {
                                                crate::settings::tr("展开本页内容 (C)", "Expand slide content (C)")
                                            } else {
                                                crate::settings::tr("收起本页内容 (C)", "Collapse slide content (C)")
                                            },
                                            None,
                                        )
                                        .on_click(cx.listener(|v, _, window, cx| {
                                            v.toggle_slide_collapse(window, cx);
                                        })),
                                )
                            })
                            .child(
                                Toggle::new("pres-notes-btn")
                                    .sized(ToggleSize::Sm)
                                    .outline()
                                    .pressed(self.notes_open)
                                    .icon("sticky-note")
                                    .label(if note_count > 0 {
                                        format!("{} ({})", crate::settings::tr("笔记", "Notes"), note_count)
                                    } else {
                                        crate::settings::tr("笔记", "Notes").to_string()
                                    })
                                    .tip_above(crate::settings::tr("开关演示笔记 (N)", "Toggle slide notes (N)"), None)
                                    .on_click(cx.listener(|v, _, window, cx| {
                                        v.toggle_notes(window, cx);
                                    })),
                            )
                            .when(active_is_html, |d| {
                                d.child(Button::outline("pres-leave-html").sized(ButtonSize::Xs).label(crate::settings::tr("退出网页交互", "Leave HTML")).on_click(cx.listener(|v, _, window, cx| {
                                    v.close_webviews(window, cx);
                                })))
                            })
                            .child(Button::outline("pres-exit").sized(ButtonSize::Xs).label(crate::settings::tr("退出 (Esc)", "Exit (Esc)")).on_click(cx.listener(|v, _, window, cx| {
                                v.request_exit(window, cx);
                            }))),
                    ),
            )
            .children(zoom_badge)
            .children(script_modal)
            .children(exit_modal)
    }
}

#[cfg(test)]
mod tests {
    use super::{PRES_ZOOM_MAX, PRES_ZOOM_MIN, step_presentation_zoom};

    #[test]
    fn presentation_zoom_steps_clamp_and_reset() {
        assert_eq!(step_presentation_zoom(1.0, Some(true)), 1.1);
        assert_eq!(step_presentation_zoom(1.0, Some(false)), 0.9);
        assert_eq!(step_presentation_zoom(PRES_ZOOM_MAX, Some(true)), PRES_ZOOM_MAX);
        assert_eq!(step_presentation_zoom(PRES_ZOOM_MIN, Some(false)), PRES_ZOOM_MIN);
        assert_eq!(step_presentation_zoom(1.5, None), 1.0);
    }
}

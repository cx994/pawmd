//! Independent Floating Desktop Sticky Card (`StickyCardView`):
//! one transparent borderless `WindowKind::PopUp` floating card per desktop-pinned
//! document, rendering light rich text (headings, paragraphs, bullet/ordered lists,
//! interactive to-do checkboxes, quotes, dividers, compact code snippets, and common
//! inline marks) while keeping heavy blocks (tables, boards, databases, images) as
//! lightweight click-to-open placeholders.

use crate::design::{
    Button, ButtonSize, Checkbox, Field, FieldSize, MenuItem, MenuLabel, MenuSeparator, Separator, alpha, chip, color, icon, shadow,
};
use crate::input::{TextField, TextFieldEvent};
use crate::reminder_service;
use crate::settings::tr;
use crate::sticky_store::{self, MAX_CARD_H, MAX_CARD_W, MIN_CARD_H, MIN_CARD_W};
use crate::ui::{TipExt, TitleBarExt};
use fdl_core::model::{Block, BlockKind, Document, InlineKind, InlineReminder, RichText};
use gpui::{prelude::FluentBuilder, *};
use std::ops::Range;
use std::time::Duration;

pub const CARD_GUTTER_X: f32 = 16.;
pub const CARD_GUTTER_TOP: f32 = 12.;
pub const CARD_GUTTER_BOT: f32 = 22.;
const COLLAPSED_H: f32 = 42.;

#[derive(Clone, Debug, PartialEq)]
pub enum CardRowKind {
    Heading(u8),
    Paragraph,
    Bullet,
    Ordered(String),
    Todo { done: bool, reminder: Option<InlineReminder> },
    Quote,
    Code { lang: String },
    Divider,
    Placeholder { icon: &'static str, label: String },
}

#[derive(Clone, Debug)]
pub struct CardRow {
    pub depth: usize,
    pub pin: String,
    pub kind: CardRowKind,
    pub text: RichText,
}

/// Flatten a document's block tree into lightweight rows for a desktop sticky card.
/// Preserves list/todo nesting up to depth 3 and collapses heavy blocks into compact chips.
pub fn flatten_card_blocks(doc: &Document) -> Vec<CardRow> {
    let mut out = Vec::new();
    flatten_slice(doc, &doc.blocks, 0, &mut out);
    out
}

fn flatten_slice(doc: &Document, blocks: &[Block], depth: usize, out: &mut Vec<CardRow>) {
    let mut ord_counter: u32 = 0;
    for b in blocks {
        if !matches!(b.kind, BlockKind::Ordered { .. }) {
            ord_counter = 0;
        }
        let pin = fdl_core::block_ref::pin_of(doc, b.id).unwrap_or_default();
        match &b.kind {
            BlockKind::Text => {
                if !b.text.text.trim().is_empty() {
                    out.push(CardRow { depth, pin, kind: CardRowKind::Paragraph, text: b.text.clone() });
                }
                if depth < 3 && !b.children.is_empty() {
                    flatten_slice(doc, &b.children, depth + 1, out);
                }
            }
            BlockKind::Heading { level, .. } => {
                if !b.text.text.trim().is_empty() {
                    out.push(CardRow { depth, pin, kind: CardRowKind::Heading(*level), text: b.text.clone() });
                }
                if depth < 3 && !b.children.is_empty() {
                    flatten_slice(doc, &b.children, depth, out);
                }
            }
            BlockKind::Bullet => {
                if !b.text.text.trim().is_empty() || !b.children.is_empty() {
                    out.push(CardRow { depth, pin, kind: CardRowKind::Bullet, text: b.text.clone() });
                }
                if depth < 3 && !b.children.is_empty() {
                    flatten_slice(doc, &b.children, depth + 1, out);
                }
            }
            BlockKind::Ordered { seq } => {
                ord_counter = seq.unwrap_or(ord_counter + 1);
                let marker = format!("{ord_counter}.");
                if !b.text.text.trim().is_empty() || !b.children.is_empty() {
                    out.push(CardRow { depth, pin, kind: CardRowKind::Ordered(marker), text: b.text.clone() });
                }
                if depth < 3 && !b.children.is_empty() {
                    flatten_slice(doc, &b.children, depth + 1, out);
                }
            }
            BlockKind::Todo { done } => {
                let reminder = b.text.runs.iter().find_map(|r| {
                    r.marks.inline.as_ref().and_then(|i| i.reminder().copied())
                });
                if !b.text.text.trim().is_empty() || reminder.is_some() {
                    out.push(CardRow {
                        depth,
                        pin,
                        kind: CardRowKind::Todo { done: *done, reminder },
                        text: b.text.clone(),
                    });
                }
                if depth < 3 && !b.children.is_empty() {
                    flatten_slice(doc, &b.children, depth + 1, out);
                }
            }
            BlockKind::Quote => {
                for child in &b.children {
                    if !child.text.text.trim().is_empty() {
                        let cpin = fdl_core::block_ref::pin_of(doc, child.id).unwrap_or_default();
                        out.push(CardRow { depth, pin: cpin, kind: CardRowKind::Quote, text: child.text.clone() });
                    }
                }
            }
            BlockKind::Callout { emoji, .. } => {
                let first_text = b.children.first().map(|c| c.text.text.replace('\u{fffc}', "")).unwrap_or_default();
                let preview = first_text.trim();
                let label = if preview.is_empty() {
                    format!("{emoji} {}", tr("高亮块", "Callout"))
                } else {
                    format!("{emoji} {preview}")
                };
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Quote,
                    text: RichText::plain(label),
                });
            }
            BlockKind::Code { lang, .. } => {
                let snippet: String = b.text.text.lines().take(4).collect::<Vec<_>>().join("\n");
                if !snippet.trim().is_empty() {
                    out.push(CardRow {
                        depth,
                        pin,
                        kind: CardRowKind::Code { lang: lang.clone() },
                        text: RichText::plain(snippet),
                    });
                }
            }
            BlockKind::Divider => {
                out.push(CardRow { depth, pin, kind: CardRowKind::Divider, text: RichText::default() });
            }
            BlockKind::Image { caption, .. } => {
                let label = caption.as_deref().filter(|s| !s.trim().is_empty())
                    .map(|c| format!("{} · {c}", tr("图片", "Image")))
                    .unwrap_or_else(|| tr("图片（在主窗查看）", "Image (open in PawMD)").to_string());
                out.push(CardRow { depth, pin, kind: CardRowKind::Placeholder { icon: "frame", label }, text: RichText::default() });
            }
            BlockKind::Table(_) => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "doc-table", label: tr("表格（在主窗编辑）", "Table (open in PawMD)").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::Board(_) => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "whiteboard", label: tr("画板（在主窗查看）", "Whiteboard (open in PawMD)").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::DataTable(_) => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "doc-table", label: tr("数据表（在主窗查看）", "Database (open in PawMD)").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::File(f) => {
                let label = if f.name.trim().is_empty() {
                    tr("附件（在主窗查看）", "Attachment (open in PawMD)").to_string()
                } else {
                    f.name.clone()
                };
                out.push(CardRow { depth, pin, kind: CardRowKind::Placeholder { icon: "ft-attach", label }, text: RichText::default() });
            }
            BlockKind::Countdown(_) => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "ft-date", label: tr("倒计时（在主窗查看）", "Countdown (open in PawMD)").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::Grid | BlockKind::Column { .. } => {
                if depth < 3 {
                    flatten_slice(doc, &b.children, depth, out);
                }
            }
            BlockKind::SubPageList => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "folder", label: tr("子页面列表", "Subpages").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::Raw { tag, .. } => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "doc-blocks", label: format!("<{tag}>") },
                    text: RichText::default(),
                });
            }
        }
    }
}

/// Convert `RichText` into plain text + GPUI `HighlightStyle` spans for light inline formatting
/// (bold, italic, underline, strikethrough, inline code, links), cleanly skipping inline objects.
pub fn build_light_highlights(rt: &RichText, muted_done: bool, dark: bool) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let mut text = String::new();
    let mut spans: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let code_bg: Hsla = rgb(if dark { 0x353535 } else { 0xeeeeec }).into();
    let link_fg: Hsla = rgb(if dark { 0x60a5fa } else { 0x2563eb }).into();

    for (range, marks) in rt.spans() {
        let raw = &rt.text[range];
        if let Some(inline) = &marks.inline {
            match &inline.kind {
                InlineKind::Reminder(_) => continue,
                InlineKind::DocLink(l) => {
                    let start = text.len();
                    let label = if l.title.trim().is_empty() { tr("文档", "Doc") } else { l.title.trim() };
                    text.push_str(label);
                    let end = text.len();
                    if end > start {
                        spans.push((start..end, HighlightStyle { color: Some(link_fg), ..Default::default() }));
                    }
                    continue;
                }
                InlineKind::Equation(_) => {
                    let start = text.len();
                    text.push_str("[fx]");
                    let end = text.len();
                    spans.push((start..end, HighlightStyle { background_color: Some(code_bg), ..Default::default() }));
                    continue;
                }
                InlineKind::Footnote(id) => {
                    text.push_str(&format!("[^{id}]"));
                    continue;
                }
                InlineKind::Button(btn) => {
                    if !btn.text.is_empty() {
                        text.push_str(&btn.text);
                    }
                    continue;
                }
                InlineKind::File(f) => {
                    if !f.name.is_empty() {
                        text.push_str(&f.name);
                    }
                    continue;
                }
                InlineKind::Other { .. } => continue,
            }
        }
        let clean = raw.replace('\u{fffc}', "");
        if clean.is_empty() { continue; }
        let start = text.len();
        text.push_str(&clean);
        let end = text.len();

        let has_style = marks.bold || marks.italic || marks.underline || marks.strike || marks.code || marks.link.is_some();
        if has_style {
            let mut hs = HighlightStyle::default();
            if marks.bold { hs.font_weight = Some(FontWeight::SEMIBOLD); }
            if marks.italic { hs.font_style = Some(FontStyle::Italic); }
            if marks.underline || marks.link.is_some() {
                hs.underline = Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false });
            }
            if marks.strike || muted_done {
                hs.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: None });
            }
            if marks.code {
                hs.background_color = Some(code_bg);
            }
            if marks.link.is_some() && !muted_done {
                hs.color = Some(link_fg);
            }
            spans.push((start..end, hs));
        }
    }

    let trimmed = text.trim();
    if trimmed.len() == text.len() {
        return (text, spans);
    }
    // Trim leading/trailing whitespace while keeping highlight byte offsets aligned.
    let lead = text.len() - text.trim_start().len();
    let trail_end = lead + trimmed.len();
    let adj = spans
        .into_iter()
        .filter_map(|(r, s)| {
            let a = r.start.max(lead).min(trail_end) - lead;
            let b = r.end.max(lead).min(trail_end) - lead;
            (a < b).then_some((a..b, s))
        })
        .collect();
    (trimmed.to_string(), adj)
}

#[derive(Clone)]
enum CardUndo {
    CheckTodo { block_ref: String, prev_done: bool },
    DeleteBlock { block: Block },
}

struct ResizeDrag {
    start_cursor: Point<Pixels>,
    start_card_size: [f32; 2],
    window_origin: Point<Pixels>,
}

pub struct StickyCardView {
    pub doc_id: String,
    card_w: f32,
    card_h: f32,
    opacity: u8,
    on_top: bool,
    collapsed: bool,
    menu_open: bool,
    todo_input_mode: bool,
    suppress_bounds_until: Option<web_time::Instant>,
    resize: Option<ResizeDrag>,
    undo: Option<(String, CardUndo, u64)>,
    undo_gen: u64,
    input: Entity<TextField>,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

pub fn outer_window_bounds(card_bounds: [f32; 4], collapsed: bool) -> Bounds<Pixels> {
    let h = if collapsed { COLLAPSED_H } else { card_bounds[3] };
    Bounds {
        origin: point(px((card_bounds[0] - CARD_GUTTER_X).round()), px((card_bounds[1] - CARD_GUTTER_TOP).round())),
        size: size(px((card_bounds[2] + CARD_GUTTER_X * 2.).round()), px((h + CARD_GUTTER_TOP + CARD_GUTTER_BOT).round())),
    }
}

impl StickyCardView {
    pub fn new(doc_id: String, card_bounds: [f32; 4], opacity: u8, on_top: bool, collapsed: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::on_top::make_borderless_transparent(window);
        let win_bounds = outer_window_bounds(card_bounds, collapsed);
        crate::on_top::set_bounds(window, win_bounds.origin, win_bounds.size);
        crate::on_top::set(window, on_top);

        let input = cx.new(|cx| {
            let mut f = TextField::new(tr("追加一行，或 - [ ] 待办…", "Jot a line, or - [ ] todo…"), cx);
            f.size = 12.5;
            f.line_height = 19.;
            f
        });

        let s1 = cx.subscribe_in(&input, window, |v, field, ev: &TextFieldEvent, _, cx| {
            if matches!(ev, TextFieldEvent::Submit) {
                v.submit_line(field, cx);
            } else if matches!(ev, TextFieldEvent::Changed) {
                cx.notify();
            }
        });
        let s2 = cx.observe_window_bounds(window, |v, window, cx| {
            v.on_bounds_changed(window, cx);
        });
        let s3 = cx.observe_window_activation(window, |v, window, cx| {
            if !window.is_window_active() && v.menu_open {
                v.menu_open = false;
                cx.notify();
            }
        });

        let did_close = doc_id.clone();
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            if let Some(view) = entity.upgrade() {
                view.update(cx, |v, cx| v.persist_geometry(window, cx));
            }
            crate::sticky_note::forget_card_handle(&did_close, cx);
            true
        });

        Self {
            doc_id,
            card_w: card_bounds[2],
            card_h: card_bounds[3],
            opacity: opacity.clamp(55, 100),
            on_top,
            collapsed,
            menu_open: false,
            todo_input_mode: false,
            suppress_bounds_until: Some(web_time::Instant::now() + Duration::from_millis(350)),
            resize: None,
            undo: None,
            undo_gen: 0,
            input,
            scroll: ScrollHandle::new(),
            _subs: vec![s1, s2, s3],
        }
    }

    fn persist_geometry(&self, window: &Window, cx: &mut App) {
        let Some(b) = crate::on_top::window_rect(window) else { return };
        let x = f32::from(b.origin.x) + CARD_GUTTER_X;
        let y = f32::from(b.origin.y) + CARD_GUTTER_TOP;
        if !x.is_finite() || !y.is_finite() { return; }
        let doc_id = self.doc_id.clone();
        let (w, h, opacity, on_top, collapsed) = (self.card_w, self.card_h, self.opacity, self.on_top, self.collapsed);
        sticky_store::mutate(cx, |s| {
            if let Some(p) = s.get_pinned_mut(&doc_id) {
                p.bounds = Some([x.round(), y.round(), w.round(), h.round()]);
                p.opacity = opacity;
                p.on_top = on_top;
                p.collapsed = collapsed;
            }
        });
    }

    fn on_bounds_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.resize.is_some() || self.suppress_bounds_until.is_some_and(|t| web_time::Instant::now() < t) {
            return;
        }
        self.persist_geometry(window, cx);
    }

    fn apply_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = crate::on_top::window_rect(window).unwrap_or(Bounds {
            origin: point(px(120.), px(100.)),
            size: size(px(self.card_w + CARD_GUTTER_X * 2.), px(self.card_h + CARD_GUTTER_TOP + CARD_GUTTER_BOT)),
        });
        let h = if self.collapsed { COLLAPSED_H } else { self.card_h };
        let target_size = size(
            px((self.card_w + CARD_GUTTER_X * 2.).round()),
            px((h + CARD_GUTTER_TOP + CARD_GUTTER_BOT).round()),
        );
        self.suppress_bounds_until = Some(web_time::Instant::now() + Duration::from_millis(260));
        crate::on_top::set_bounds(window, cur.origin, target_size);
        self.persist_geometry(window, cx);
    }

    fn toggle_collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.collapsed = !self.collapsed;
        self.menu_open = false;
        self.apply_size(window, cx);
        cx.notify();
    }

    fn toggle_on_top(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_top = !self.on_top;
        crate::on_top::set(window, self.on_top);
        self.persist_geometry(window, cx);
        cx.notify();
    }

    fn set_opacity(&mut self, percent: u8, window: &mut Window, cx: &mut Context<Self>) {
        self.opacity = percent.clamp(55, 100);
        self.persist_geometry(window, cx);
        cx.notify();
    }

    fn trigger_undo(&mut self, label: &str, action: CardUndo, window: &mut Window, cx: &mut Context<Self>) {
        self.undo_gen = self.undo_gen.wrapping_add(1);
        let seq = self.undo_gen;
        self.undo = Some((label.to_string(), action, seq));
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |v, cx| {
                if v.undo.as_ref().is_some_and(|u| u.2 == seq) {
                    v.undo = None;
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    fn run_undo(&mut self, cx: &mut Context<Self>) {
        let Some((_, action, _)) = self.undo.take() else { return };
        let doc_id = self.doc_id.clone();
        cx.defer(move |cx| match action {
            CardUndo::CheckTodo { block_ref, prev_done } => {
                let _ = reminder_service::toggle_todo(&doc_id, &block_ref, prev_done, cx);
            }
            CardUndo::DeleteBlock { block } => {
                let _ = reminder_service::restore_todo(&doc_id, block, cx);
            }
        });
        cx.notify();
    }

    fn submit_line(&mut self, field: &Entity<TextField>, cx: &mut Context<Self>) {
        let raw = field.read(cx).text.trim().to_string();
        if raw.is_empty() { return; }
        field.update(cx, |f, cx| f.set_text("", cx));
        let doc_id = self.doc_id.clone();
        let as_todo = self.todo_input_mode;
        cx.defer(move |cx| {
            if as_todo && !raw.starts_with("- [") && !raw.starts_with("* [") {
                let now_ms = crate::time::now_ms() as i64;
                let (clean, rem) = fdl_core::tasks::extract_natural_reminder(&raw, now_ms);
                if let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() {
                    let _ = store.with(Some(&doc_id), |s| fdl_core::tasks::store_append_todo(s, &doc_id, &clean, rem));
                    sticky_store::sync_doc_to_workspaces(&doc_id, cx);
                    reminder_service::poke(cx);
                    crate::sticky_note::refresh(cx);
                }
            } else {
                let _ = sticky_store::append_line_to_doc(&doc_id, &raw, cx);
            }
        });
    }

    fn load_content(&self, cx: &App) -> (String, Option<String>, bool, Vec<CardRow>) {
        let Some(store) = cx.try_global::<crate::shared_store::SharedStore>() else {
            return (tr("便签", "Sticky").to_string(), None, false, vec![]);
        };
        let entries = store.listed_rows();
        let entry = entries.iter().find(|e| e.id == self.doc_id && e.meta.folder.is_none());
        let Some(entry) = entry else {
            return (tr("文档已移除", "Document removed").to_string(), None, false, vec![]);
        };
        let title = fdl_core::model::display_title(&entry.title);
        let sticky_folder = sticky_store::state(cx).folder_id;
        let source = sticky_store::external_source_label(&entries, entry, &sticky_folder);
        let is_doc = entry.meta.kind.is_doc();
        let rows = if is_doc {
            store.with(Some(&self.doc_id), |s| s.load(&self.doc_id))
                .ok()
                .map(|doc| flatten_card_blocks(&doc))
                .unwrap_or_default()
        } else {
            let label = match entry.meta.kind {
                crate::store::DocKind::Board => tr("画板文件（点击在主窗打开）", "Whiteboard file (open in PawMD)"),
                crate::store::DocKind::Table => tr("数据表文件（点击在主窗打开）", "Database file (open in PawMD)"),
                crate::store::DocKind::Doc => "",
            };
            vec![CardRow {
                depth: 0,
                pin: String::new(),
                kind: CardRowKind::Placeholder { icon: "doc", label: label.to_string() },
                text: RichText::default(),
            }]
        };
        (title, source, is_doc, rows)
    }
}

impl Render for StickyCardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = crate::theme::dark();
        let now_ms = crate::time::now_ms() as i64;
        let surface_alpha = (f32::from(self.opacity) / 100.).clamp(0.55, 1.);
        let (title, source_label, can_append, rows) = self.load_content(cx);
        let is_default = sticky_store::state(cx).default_doc_id == self.doc_id;
        let (rose_bg, rose_fg) = chip::colors(4);

        let doc_open = self.doc_id.clone();
        let doc_unpin = self.doc_id.clone();
        let doc_unpin_menu = self.doc_id.clone();
        let doc_open_menu = self.doc_id.clone();
        let doc_set_default = self.doc_id.clone();

        let header = div()
            .h(px(40.))
            .pl(px(12.))
            .pr(px(8.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .title_bar()
                    .child(icon("sticky-note", 14., color::muted_foreground()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color::foreground())
                            .child(title.clone()),
                    )
                    .when(is_default, |d| {
                        let (sky_bg, sky_fg) = chip::colors(8);
                        d.child(
                            div()
                                .flex_none()
                                .h(px(18.))
                                .px(px(5.))
                                .rounded(px(5.))
                                .bg(sky_bg)
                                .flex()
                                .items_center()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(sky_fg)
                                .child(tr("速记", "Quick")),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .no_drag()
                    .flex()
                    .items_center()
                    .gap(px(1.))
                    .child(
                        Button::ghost("sc-fold")
                            .sized(ButtonSize::Xs)
                            .icon(if self.collapsed { "chevron-right" } else { "chevron-down" })
                            .tip(if self.collapsed { tr("展开便签", "Expand") } else { tr("折叠为标题条", "Shade card") }, None)
                            .on_click(cx.listener(|v, _, window, cx| v.toggle_collapse(window, cx))),
                    )
                    .child(
                        Button::ghost("sc-ontop")
                            .sized(ButtonSize::Xs)
                            .icon("layer-front")
                            .selected(self.on_top)
                            .tip(if self.on_top { tr("已置顶（点击取消置顶）", "Always on top (click to disable)") } else { tr("窗口保持在最前", "Keep on top") }, None)
                            .on_click(cx.listener(|v, _, window, cx| v.toggle_on_top(window, cx))),
                    )
                    .child(
                        Button::ghost("sc-more")
                            .sized(ButtonSize::Xs)
                            .icon("ellipsis")
                            .selected(self.menu_open)
                            .tip(tr("更多设置", "More options"), None)
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.menu_open = !v.menu_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::ghost("sc-unpin")
                            .sized(ButtonSize::Xs)
                            .icon("x")
                            .tip(tr("取消贴到桌面（保留文件）", "Unpin from desktop (keeps file)"), None)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let id = doc_unpin.clone();
                                cx.defer(move |cx| crate::sticky_note::unpin_from_desktop(&id, cx));
                            })),
                    ),
            );

        let more_menu = self.menu_open.then(|| {
            let menu_bg: Hsla = rgb(if dark { 0x333333 } else { 0xffffff }).into();
            let op_track_bg: Hsla = rgb(if dark { 0x262626 } else { 0xf2f2f0 }).into();
            let op_active_bg: Hsla = rgb(if dark { 0x474747 } else { 0xffffff }).into();
            let op_btn = |val: u8, id: &'static str| {
                let on = match val {
                    100 => self.opacity >= 95,
                    90 => (85..=94).contains(&self.opacity),
                    80 => (72..=84).contains(&self.opacity),
                    _ => self.opacity < 72,
                };
                div()
                    .id(id)
                    .flex_1()
                    .h(px(24.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                    .text_color(if on { color::foreground() } else { color::muted_foreground() })
                    .when(on, |d| d.bg(op_active_bg).shadow(shadow::frame()))
                    .child(format!("{val}%"))
                    .on_click(cx.listener(move |v, _, window, cx| v.set_opacity(val, window, cx)))
            };

            div()
                .id("sc-more-popover")
                .absolute()
                .top(px(38.))
                .right(px(8.))
                .w(px(210.))
                .p(px(4.))
                .rounded(px(10.))
                .bg(menu_bg)
                .shadow(shadow::popover())
                .occlude()
                .flex()
                .flex_col()
                .child(MenuLabel::new(tr("窗口不透明度", "Window opacity")))
                .child(
                    div()
                        .mx(px(4.))
                        .mb(px(4.))
                        .h(px(28.))
                        .p(px(2.))
                        .rounded(px(8.))
                        .bg(op_track_bg)
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(op_btn(100, "sc-op-100"))
                        .child(op_btn(90, "sc-op-90"))
                        .child(op_btn(80, "sc-op-80"))
                        .child(op_btn(65, "sc-op-65")),
                )
                .child(MenuSeparator::new())
                .child(
                    MenuItem::new("sc-m-open")
                        .icon("doc")
                        .label(tr("在主窗中打开", "Open in PawMD"))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.menu_open = false;
                            let id = doc_open_menu.clone();
                            cx.defer(move |cx| reminder_service::jump_to_item(id, String::new(), cx));
                        })),
                )
                .child(
                    MenuItem::new("sc-m-default")
                        .icon("star")
                        .label(tr("设为 Alt+Q 速记默认", "Set as Alt+Q default"))
                        .checked(is_default)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.menu_open = false;
                            let id = doc_set_default.clone();
                            cx.defer(move |cx| {
                                sticky_store::set_default_sticky_doc(&id, cx);
                                crate::sticky_note::refresh(cx);
                            });
                        })),
                )
                .child(MenuSeparator::new())
                .child(
                    MenuItem::new("sc-m-unpin")
                        .icon("pin-off")
                        .label(tr("取消贴到桌面", "Unpin from desktop"))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.menu_open = false;
                            let id = doc_unpin_menu.clone();
                            cx.defer(move |cx| crate::sticky_note::unpin_from_desktop(&id, cx));
                        })),
                )
        });

        let body_el: Option<AnyElement> = (!self.collapsed).then(|| {
            let mut list = div().flex().flex_col().gap(px(4.)).px(px(10.)).pt(px(4.)).pb(px(10.));
            if let Some(src) = source_label {
                list = list.child(
                    div()
                        .px(px(6.))
                        .pb(px(2.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.))
                        .text_color(color::muted_foreground())
                        .child(icon("folder", 11., color::muted_foreground()))
                        .child(src),
                );
            }

            if rows.is_empty() {
                list = list.child(
                    div()
                        .py(px(28.))
                        .px(px(12.))
                        .text_center()
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .text_color(color::muted_foreground())
                        .child(tr("在下方快速记一行，支持 - 列表与 - [ ] 待办", "Jot a line below — supports - lists and - [ ] todos")),
                );
            } else {
                for (ix, row) in rows.into_iter().enumerate() {
                    let indent = (row.depth.min(3) as f32) * 14.;
                    let group_name = SharedString::from(format!("sc-r-{ix}"));
                    let pin_del = row.pin.clone();
                    let doc_id_row = self.doc_id.clone();

                    let del_btn = (!pin_del.is_empty() && can_append).then(|| {
                        let d_id = doc_id_row.clone();
                        let p_ref = pin_del.clone();
                        Button::ghost(("sc-del", ix))
                            .sized(ButtonSize::Xs)
                            .icon("x")
                            .invisible()
                            .group_hover(group_name.clone(), |s| s.visible())
                            .tip(tr("删除此行", "Delete line"), None)
                            .on_click(cx.listener(move |v, _, window, cx| {
                                if let Ok(removed) = reminder_service::delete_todo(&d_id, &p_ref, cx) {
                                    v.trigger_undo(tr("已删除", "Deleted"), CardUndo::DeleteBlock { block: removed }, window, cx);
                                }
                            }))
                    });

                    let row_el: AnyElement = match row.kind {
                        CardRowKind::Divider => div().py(px(4.)).child(Separator::new()).into_any_element(),
                        CardRowKind::Placeholder { icon: ic, label } => {
                            let d_jump = doc_id_row.clone();
                            let p_jump = row.pin.clone();
                            div()
                                .id(("sc-ph", ix))
                                .ml(px(indent))
                                .px(px(8.))
                                .py(px(5.))
                                .rounded(px(7.))
                                .bg(color::muted())
                                .hover(|s| s.bg(color::accent_hover()))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(12.))
                                .text_color(color::muted_foreground())
                                .child(icon(ic, 13., color::muted_foreground()))
                                .child(div().flex_1().min_w_0().truncate().child(label))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let d = d_jump.clone();
                                    let p = p_jump.clone();
                                    cx.defer(move |cx| reminder_service::jump_to_item(d, p, cx));
                                }))
                                .into_any_element()
                        }
                        CardRowKind::Code { lang } => {
                            let code_bg: Hsla = rgb(if dark { 0x1c1c1c } else { 0xf4f4f2 }).into();
                            div()
                                .id(("sc-code", ix))
                                .ml(px(indent))
                                .px(px(8.))
                                .py(px(6.))
                                .rounded(px(7.))
                                .bg(code_bg)
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .when(!lang.is_empty(), |d| {
                                    d.child(div().text_size(px(10.5)).text_color(color::muted_foreground()).child(lang))
                                })
                                .child(
                                    div()
                                        .font_family(crate::theme::MONO_FONT)
                                        .text_size(px(11.5))
                                        .line_height(px(16.5))
                                        .text_color(color::foreground())
                                        .child(row.text.text),
                                )
                                .into_any_element()
                        }
                        CardRowKind::Todo { done, reminder } => {
                            let (txt, hl) = build_light_highlights(&row.text, done, dark);
                            let d_chk = doc_id_row.clone();
                            let p_chk = row.pin.clone();
                            let time_chip = (!done).then_some(reminder).flatten().map(|r| {
                                let (lbl, overdue) = crate::sticky_note::compact_time_label_pub(r.expire, r.whole_day, now_ms);
                                if overdue {
                                    div()
                                        .flex_none()
                                        .h(px(18.))
                                        .px(px(6.))
                                        .rounded_full()
                                        .bg(rose_bg)
                                        .flex()
                                        .items_center()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rose_fg)
                                        .child(lbl)
                                } else {
                                    div()
                                        .flex_none()
                                        .text_size(px(11.))
                                        .text_color(color::muted_foreground())
                                        .child(lbl)
                                }
                            });
                            div()
                                .id(("sc-row", ix))
                                .group(group_name.clone())
                                .ml(px(indent))
                                .px(px(6.))
                                .py(px(4.))
                                .rounded(px(7.))
                                .hover(|s| s.bg(color::accent_hover()))
                                .flex()
                                .items_start()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .id(("sc-chk", ix))
                                        .pt(px(2.))
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                                            cx.stop_propagation();
                                            if p_chk.is_empty() { return; }
                                            let next = !done;
                                            if let Ok(res) = reminder_service::toggle_todo(&d_chk, &p_chk, next, cx) {
                                                let lbl = if res.done { tr("已勾完", "Done") } else { tr("已取消", "Unchecked") };
                                                v.trigger_undo(lbl, CardUndo::CheckTodo { block_ref: res.new_ref, prev_done: done }, window, cx);
                                            }
                                        }))
                                        .child(Checkbox::new(done)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(13.))
                                        .line_height(px(19.5))
                                        .text_color(if done { color::muted_foreground() } else { color::foreground() })
                                        .when(done, |d| d.line_through())
                                        .child(StyledText::new(if txt.is_empty() { tr("（空）", "(Empty)").to_string() } else { txt }).with_highlights(hl)),
                                )
                                .children(time_chip)
                                .children(del_btn)
                                .into_any_element()
                        }
                        CardRowKind::Bullet => {
                            let (txt, hl) = build_light_highlights(&row.text, false, dark);
                            let bullet = if row.depth % 2 == 0 { "•" } else { "◦" };
                            div()
                                .id(("sc-row", ix))
                                .group(group_name.clone())
                                .ml(px(indent))
                                .px(px(6.))
                                .py(px(3.))
                                .rounded(px(7.))
                                .hover(|s| s.bg(color::accent_hover()))
                                .flex()
                                .items_start()
                                .gap(px(7.))
                                .child(div().w(px(12.)).flex_none().text_center().text_size(px(13.)).line_height(px(19.5)).text_color(color::muted_foreground()).child(bullet))
                                .child(div().flex_1().min_w_0().text_size(px(13.)).line_height(px(19.5)).text_color(color::foreground()).child(StyledText::new(txt).with_highlights(hl)))
                                .children(del_btn)
                                .into_any_element()
                        }
                        CardRowKind::Ordered(marker) => {
                            let (txt, hl) = build_light_highlights(&row.text, false, dark);
                            div()
                                .id(("sc-row", ix))
                                .group(group_name.clone())
                                .ml(px(indent))
                                .px(px(6.))
                                .py(px(3.))
                                .rounded(px(7.))
                                .hover(|s| s.bg(color::accent_hover()))
                                .flex()
                                .items_start()
                                .gap(px(6.))
                                .child(div().min_w(px(16.)).flex_none().text_size(px(12.)).line_height(px(19.5)).text_color(color::muted_foreground()).child(marker))
                                .child(div().flex_1().min_w_0().text_size(px(13.)).line_height(px(19.5)).text_color(color::foreground()).child(StyledText::new(txt).with_highlights(hl)))
                                .children(del_btn)
                                .into_any_element()
                        }
                        CardRowKind::Heading(level) => {
                            let (txt, hl) = build_light_highlights(&row.text, false, dark);
                            let sz = match level { 1 => 15., 2 => 14., _ => 13.5 };
                            div()
                                .id(("sc-row", ix))
                                .group(group_name.clone())
                                .pt(px(if ix == 0 { 2. } else { 6. }))
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(7.))
                                .hover(|s| s.bg(color::accent_hover()))
                                .flex()
                                .items_start()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(sz))
                                        .line_height(px(sz + 6.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color::foreground())
                                        .child(StyledText::new(txt).with_highlights(hl)),
                                )
                                .children(del_btn)
                                .into_any_element()
                        }
                        CardRowKind::Quote => {
                            let (txt, hl) = build_light_highlights(&row.text, false, dark);
                            div()
                                .id(("sc-row", ix))
                                .group(group_name.clone())
                                .ml(px(indent))
                                .pl(px(9.))
                                .pr(px(6.))
                                .py(px(3.))
                                .border_l_2()
                                .border_color(color::border())
                                .flex()
                                .items_start()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.5))
                                        .line_height(px(18.5))
                                        .text_color(color::muted_foreground())
                                        .child(StyledText::new(txt).with_highlights(hl)),
                                )
                                .children(del_btn)
                                .into_any_element()
                        }
                        CardRowKind::Paragraph => {
                            let (txt, hl) = build_light_highlights(&row.text, false, dark);
                            div()
                                .id(("sc-row", ix))
                                .group(group_name.clone())
                                .ml(px(indent))
                                .px(px(6.))
                                .py(px(3.))
                                .rounded(px(7.))
                                .hover(|s| s.bg(color::accent_hover()))
                                .flex()
                                .items_start()
                                .gap(px(6.))
                                .child(div().flex_1().min_w_0().text_size(px(13.)).line_height(px(19.5)).text_color(color::foreground()).child(StyledText::new(txt).with_highlights(hl)))
                                .children(del_btn)
                                .into_any_element()
                        }
                    };
                    list = list.child(row_el);
                }
            }

            let focused = self.input.read(cx).is_focused(window);
            let has_text = !self.input.read(cx).text.trim().is_empty();
            let undo_bar = self.undo.as_ref().map(|(lbl, _, _)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(11.5))
                    .text_color(color::muted_foreground())
                    .child(lbl.clone())
                    .child(
                        Button::secondary("sc-undo")
                            .sized(ButtonSize::Xs)
                            .label(tr("撤销", "Undo"))
                            .on_click(cx.listener(|v, _, _, cx| v.run_undo(cx))),
                    )
            });

            let resize_grip = div()
                .id("sc-resize-grip")
                .size(px(16.))
                .flex_none()
                .cursor_nwse_resize()
                .flex()
                .items_end()
                .justify_end()
                .p(px(3.))
                .on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, window, _| {
                    if let Some(rect) = crate::on_top::window_rect(window) {
                        v.resize = Some(ResizeDrag {
                            start_cursor: ev.position,
                            start_card_size: [v.card_w, v.card_h],
                            window_origin: rect.origin,
                        });
                    }
                }))
                .child(div().size(px(6.)).border_r_2().border_b_2().border_color(color::border()).rounded_br(px(2.)));

            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(Separator::new())
                .child(
                    div()
                        .id("sc-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(list)
                        .child(crate::design::scroll::bar("sc-scroll", &self.scroll, 0.)),
                )
                .when(can_append, |d| {
                    d.child(
                        div().px(px(8.)).pt(px(4.)).pb(px(6.)).flex_none().child(
                            Field::new("sc-input-field")
                                .sized(FieldSize::Sm)
                                .focused(focused)
                                .pl(px(4.))
                                .pr(px(4.))
                                .gap(px(4.))
                                .child(
                                    Button::ghost("sc-todo-mode")
                                        .sized(ButtonSize::Xs)
                                        .icon("list-todo")
                                        .selected(self.todo_input_mode)
                                        .tip(
                                            if self.todo_input_mode {
                                                tr("待办模式已开启（回车自动添加待办，支持 18:30 时间）", "To-do mode on (Enter adds a to-do with time parsing)")
                                            } else {
                                                tr("切换为待办快速添加模式", "Toggle quick to-do mode")
                                            },
                                            None,
                                        )
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.todo_input_mode = !v.todo_input_mode;
                                            let ph = if v.todo_input_mode {
                                                tr("添加待办，如 18:30 发周报…", "Add to-do, e.g. 18:30 send report…")
                                            } else {
                                                tr("追加一行，或 - [ ] 待办…", "Jot a line, or - [ ] todo…")
                                            };
                                            v.input.update(cx, |f, cx| f.set_placeholder(ph, cx));
                                            cx.notify();
                                        })),
                                )
                                .child(div().flex_1().min_w_0().child(self.input.clone()))
                                .child(
                                    Button::primary("sc-add")
                                        .sized(ButtonSize::Xs)
                                        .disabled(!has_text)
                                        .label(tr("记录", "Add"))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            let f = v.input.clone();
                                            v.submit_line(&f, cx);
                                        })),
                                ),
                        ),
                    )
                })
                .child(Separator::new())
                .child(
                    div()
                        .h(px(30.))
                        .pl(px(10.))
                        .pr(px(4.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            Button::ghost("sc-open-main")
                                .sized(ButtonSize::Xs)
                                .label(tr("在主窗打开 ↗", "Open in PawMD ↗"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let id = doc_open.clone();
                                    cx.defer(move |cx| reminder_service::jump_to_item(id, String::new(), cx));
                                })),
                        )
                        .children(undo_bar)
                        .child(resize_grip),
                )
                .into_any_element()
        });

        let card_h = if self.collapsed { COLLAPSED_H } else { self.card_h };
        let card = div()
            .id("sc-card-face")
            .relative()
            .w(px(self.card_w))
            .h(px(card_h))
            .rounded(px(14.))
            .bg(alpha(color::popover(), surface_alpha))
            .shadow(shadow::popover())
            .overflow_hidden()
            .flex()
            .flex_col()
            .text_color(color::foreground())
            .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| {
                if v.menu_open {
                    v.menu_open = false;
                    cx.notify();
                }
            }))
            .child(header)
            .children(body_el)
            .children(more_menu);

        div()
            .size_full()
            .pt(px(CARD_GUTTER_TOP))
            .pb(px(CARD_GUTTER_BOT))
            .px(px(CARD_GUTTER_X))
            .flex()
            .items_start()
            .justify_start()
            .font_family(crate::theme::ui_family())
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, window, cx| {
                if let Some(drag) = &v.resize {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        v.resize = None;
                        v.persist_geometry(window, cx);
                        return;
                    }
                    let dx = f32::from(ev.position.x - drag.start_cursor.x);
                    let dy = f32::from(ev.position.y - drag.start_cursor.y);
                    v.card_w = (drag.start_card_size[0] + dx).clamp(MIN_CARD_W, MAX_CARD_W).round();
                    v.card_h = (drag.start_card_size[1] + dy).clamp(MIN_CARD_H, MAX_CARD_H).round();
                    let target_size = size(
                        px((v.card_w + CARD_GUTTER_X * 2.).round()),
                        px((v.card_h + CARD_GUTTER_TOP + CARD_GUTTER_BOT).round()),
                    );
                    v.suppress_bounds_until = Some(web_time::Instant::now() + Duration::from_millis(120));
                    crate::on_top::set_bounds(window, drag.window_origin, target_size);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, window, cx| {
                if v.resize.take().is_some() {
                    v.persist_geometry(window, cx);
                    cx.notify();
                }
            }))
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::{CardRowKind, build_light_highlights, flatten_card_blocks};
    use fdl_core::model::{Block, BlockKind, Document, Marks, RichText, Table};

    #[test]
    fn flatten_card_blocks_handles_lists_todos_and_heavy_placeholders() {
        let mut bullet = Block::new(BlockKind::Bullet, RichText::plain("父项"));
        bullet.children.push(Block::new(BlockKind::Todo { done: true }, RichText::plain("子待办")));
        let doc = Document {
            title: RichText::plain("测试便签"),
            blocks: vec![
                Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("今日重点")),
                bullet,
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("第一步")),
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("第二步")),
                Block::new(BlockKind::Table(Table { col_widths: vec![100.], header_rows: 1, header_col: false, caption: None, rows: vec![] }), RichText::default()),
            ],
            ..Default::default()
        };

        let rows = flatten_card_blocks(&doc);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].kind, CardRowKind::Heading(2));
        assert_eq!(rows[1].kind, CardRowKind::Bullet);
        assert_eq!(rows[1].depth, 0);
        assert!(matches!(rows[2].kind, CardRowKind::Todo { done: true, .. }));
        assert_eq!(rows[2].depth, 1);
        assert_eq!(rows[3].kind, CardRowKind::Ordered("1.".into()));
        assert_eq!(rows[4].kind, CardRowKind::Ordered("2.".into()));
        assert!(matches!(rows[5].kind, CardRowKind::Placeholder { icon: "doc-table", .. }));
    }

    #[test]
    fn light_highlights_preserve_bold_and_code_offsets() {
        let mut rt = RichText::default();
        rt.push("  ", Marks::default());
        rt.push("重要", Marks { bold: true, ..Default::default() });
        rt.push(" ", Marks::default());
        rt.push("code()", Marks { code: true, ..Default::default() });
        let (txt, spans) = build_light_highlights(&rt, false, false);
        assert_eq!(txt, "重要 code()");
        assert_eq!(spans.len(), 2);
        assert_eq!(&txt[spans[0].0.clone()], "重要");
        assert!(spans[0].1.font_weight.is_some());
        assert_eq!(&txt[spans[1].0.clone()], "code()");
        assert!(spans[1].1.background_color.is_some());
    }
}

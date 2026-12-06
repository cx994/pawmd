//! Desktop Sticky Note Floating Edge-Docking Capsule:
//! single-window 3-state floating utility (`WindowKind::PopUp` + `WindowBackgroundAppearance::Transparent`)
//! aligned with PawMD's shadcn Nova + Vega + affectUI 0.5pt ring design system:
//! 1. Edge-Docked Half-Capsule (right/left, 36px tall, shrinks to 42px quiet bookmark when clear)
//! 2. Free-Floating Full Pill (248×36px when detached from screen edges)
//! 3. Expanded Working Card (332×396px, hover-peek or pinned, Todos + local `.md` Note stream,
//!    opacity presets, dock switcher, and in-card 1-click Undo)

use crate::design::{
    Button, ButtonSize, Checkbox, Field, FieldSize, MenuItem, MenuLabel, MenuSeparator, Separator, alpha, chip, color, icon, shadow,
};
use crate::input::{TextField, TextFieldEvent};
use crate::reminder_service;
use crate::settings::tr;
use crate::todos_view::{TodoFilter, filter_items};
use crate::ui::{TipExt, TitleBarExt};
use fdl_core::model::{Block, TodoReminderItem};
use fdl_core::tasks::{self, HOUR_MS, MINUTE_MS};
use gpui::{prelude::FluentBuilder, *};
use std::time::Duration;

const PILL_H: f32 = 36.;
const PILL_FLOAT_W: f32 = 248.;
const QUIET_BOOKMARK_W: f32 = 42.;
const CARD_W: f32 = 332.;
const CARD_H: f32 = 396.;
const CARD_EDGE_GAP: f32 = 10.;
const GUTTER_X: f32 = 16.;
const GUTTER_TOP: f32 = 12.;
const GUTTER_BOT: f32 = 24.;
const SNAP_THRESHOLD: f32 = 28.;

struct StickyHandle(Option<WindowHandle<StickyNoteView>>);
impl Global for StickyHandle {}

#[derive(Default)]
struct DesktopStickyHandles(std::collections::HashMap<String, WindowHandle<crate::sticky_card::StickyCardView>>);
impl Global for DesktopStickyHandles {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSide {
    Right,
    Left,
    Float,
}

impl DockSide {
    pub fn from_pref(s: &str) -> Self {
        match s {
            "left" => Self::Left,
            "float" => Self::Float,
            _ => Self::Right,
        }
    }
    pub fn as_pref(self) -> &'static str {
        match self {
            Self::Right => "right",
            Self::Left => "left",
            Self::Float => "float",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Todos,
    Note,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PillTone {
    Overdue,
    Due,
    Receipt,
    Clear,
}

#[derive(Clone)]
enum UndoAction {
    CheckTodo { doc_id: String, block_ref: String },
    DeleteTodo { doc_id: String, block: Block },
}

pub struct StickyNoteView {
    mode: Mode,
    dock: DockSide,
    collapsed: bool,
    pinned: bool,
    hover_peek: bool,
    hovered: bool,
    hover_gen: u64,
    snap_gen: u64,
    suppress_bounds_until: Option<web_time::Instant>,
    on_top: bool,
    opacity: u8,
    show_done: bool,
    menu_open: bool,
    edge_y: f32,
    float_x: Option<f32>,
    receipt: Option<(String, u64)>,
    receipt_gen: u64,
    undo: Option<(String, UndoAction, u64)>,
    undo_gen: u64,
    input: Entity<TextField>,
    note_input: Entity<TextField>,
    scroll: ScrollHandle,
    note_scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

/// Ensure the default quick-capture `.md` sticky note document exists inside `便签/`
/// (running the one-time legacy root `桌面便签.md` migration when needed).
pub fn ensure_sticky_note_doc(cx: &mut App) -> anyhow::Result<String> {
    crate::sticky_store::ensure_default_sticky_doc(cx)
}

/// Append a plain line (or `- [ ]` todo line) to the bound default quick-capture sticky note.
pub fn append_sticky_line(line: &str, cx: &mut App) -> anyhow::Result<()> {
    let line = line.trim();
    if line.is_empty() { return Ok(()); }
    let doc_id = ensure_sticky_note_doc(cx)?;
    crate::sticky_store::append_line_to_doc(&doc_id, line, cx)
}

fn notify_workspaces(cx: &mut App) {
    for handle in cx.windows() {
        if let Some(ws) = handle.downcast::<crate::app::Workspace>() {
            let _ = ws.update(cx, |_, _, cx| cx.notify());
        }
    }
}

pub fn compact_time_label_pub(expire_ms: i64, whole_day: bool, now_ms: i64) -> (String, bool) {
    compact_time_label(expire_ms, whole_day, now_ms)
}

/// Compact overdue / upcoming summary text for the collapsed capsule.
fn compact_time_label(expire_ms: i64, whole_day: bool, now_ms: i64) -> (String, bool) {
    let diff = now_ms - expire_ms;
    if diff > 0 {
        let label = if diff < HOUR_MS {
            let m = (diff / MINUTE_MS).max(1);
            crate::localized_format!("已逾期 {m}m", "Overdue {m}m")
        } else if diff < tasks::DAY_MS {
            let h = diff / HOUR_MS;
            crate::localized_format!("已逾期 {h}h", "Overdue {h}h")
        } else {
            let d = diff / tasks::DAY_MS;
            crate::localized_format!("已逾期 {d}d", "Overdue {d}d")
        };
        return (label, true);
    }
    let today = tasks::local_day(now_ms);
    let day = tasks::local_day(expire_ms);
    if whole_day {
        let label = if day <= today {
            tr("今天", "Today").to_string()
        } else if day == today + 1 {
            tr("明天", "Tomorrow").to_string()
        } else {
            crate::editor::reminder::time_string(expire_ms, false, now_ms)
        };
        return (label, false);
    }
    let (_, _, _, h, m) = crate::time::civil(expire_ms.max(0) as u64 / 1000);
    let label = if day <= today {
        format!("{h:02}:{m:02}")
    } else if day == today + 1 {
        crate::localized_format!("明天 {h:02}:{m:02}", "Tom {h:02}:{m:02}")
    } else {
        crate::editor::reminder::time_string(expire_ms, true, now_ms)
    };
    (label, false)
}

/// Compute `(tone, summary_text, active_count, quiet_bookmark, capsule_inner_width)` from live tasks.
fn capsule_summary(items: &[TodoReminderItem], dock: DockSide, receipt: Option<&str>, now_ms: i64) -> (PillTone, String, usize, bool, f32) {
    let active: Vec<&TodoReminderItem> = items.iter().filter(|it| !it.done).collect();
    let count = active.len();
    if let Some(msg) = receipt {
        let chars = msg.chars().count() as f32;
        let w = (chars * 12.5 + 58.).clamp(146., 224.);
        return (PillTone::Receipt, msg.to_string(), count, false, w);
    }
    if count == 0 {
        if dock != DockSide::Float {
            return (PillTone::Clear, String::new(), 0, true, QUIET_BOOKMARK_W);
        }
        return (PillTone::Clear, tr("待办已清空", "All clear").to_string(), 0, false, 132.);
    }
    let mut sorted = active;
    sorted.sort_by_key(|it| it.reminder.map_or(i64::MAX, |r| r.expire));
    let first = sorted[0];
    if let Some(r) = first.reminder {
        let (time_text, overdue) = compact_time_label(r.expire, r.whole_day, now_ms);
        let tone = if overdue { PillTone::Overdue } else { PillTone::Due };
        if dock == DockSide::Float {
            let line = if first.text.is_empty() { time_text } else { format!("{time_text} · {}", first.text) };
            return (tone, line, count, false, PILL_FLOAT_W);
        }
        let w = if overdue { 142. } else if time_text.chars().count() > 5 { 138. } else { 116. };
        return (tone, time_text, count, false, w);
    }
    if dock == DockSide::Float {
        let text = if first.text.is_empty() { tr("待办", "Todos").to_string() } else { first.text.clone() };
        (PillTone::Due, text, count, false, PILL_FLOAT_W)
    } else {
        (PillTone::Due, tr("待办", "Todos").to_string(), count, false, 118.)
    }
}

fn dot_colors(tone: PillTone) -> (Hsla, Option<Hsla>) {
    let dark = crate::theme::dark();
    match tone {
        PillTone::Overdue => (color::destructive(), Some(color::destructive_soft())),
        PillTone::Due => (color::warning(), None),
        PillTone::Receipt => (
            rgb(if dark { 0x4ade80 } else { 0x15803d }).into(),
            Some(alpha(rgb(if dark { 0x14532d } else { 0xdcfce7 }).into(), if dark { 0.55 } else { 1. })),
        ),
        PillTone::Clear => (rgb(if dark { 0x787878 } else { 0x8a8a8a }).into(), None),
    }
}

/// Reusable 1:1 pill renderer (shared between the live Sticky Capsule window and the 组件库 gallery).
pub fn render_capsule_pill(
    id: impl Into<ElementId>,
    dock: DockSide,
    tone: PillTone,
    summary: &str,
    count: usize,
    quiet_bookmark: bool,
    inner_w: f32,
    surface_alpha: f32,
) -> Stateful<Div> {
    let dark = crate::theme::dark();
    let (dot_fg, dot_halo) = dot_colors(tone);
    let count_bg: Hsla = rgb(if dark { 0x383838 } else { 0xededeb }).into();
    let count_fg: Hsla = rgb(if dark { 0xdcdcdc } else { 0x404040 }).into();
    let surface = alpha(color::popover(), surface_alpha);

    let dot = div()
        .size(px(7.))
        .flex_none()
        .rounded_full()
        .bg(dot_fg)
        .when_some(dot_halo, |d, halo| d.shadow(vec![shadow::ring(halo, 3.)]));

    let mut pill = div()
        .id(id)
        .flex_none()
        .w(px(inner_w))
        .h(px(PILL_H))
        .bg(surface)
        .shadow(shadow::toast())
        .flex()
        .items_center()
        .cursor_pointer();

    pill = match dock {
        DockSide::Right => pill.rounded_tl(px(18.)).rounded_bl(px(18.)),
        DockSide::Left => pill.rounded_tr(px(18.)).rounded_br(px(18.)),
        DockSide::Float => pill.rounded(px(18.)),
    };

    if quiet_bookmark {
        return pill.justify_center().child(dot);
    }

    let badge = div()
        .min_w(px(20.))
        .h(px(20.))
        .px(px(6.))
        .flex_none()
        .rounded_full()
        .bg(count_bg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(count_fg)
        .child(count.to_string());

    let label = div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color::foreground())
        .child(summary.to_string());

    match dock {
        DockSide::Left => pill
            .pl(px(10.))
            .pr(px(13.))
            .justify_between()
            .gap(px(8.))
            .child(badge)
            .child(div().flex_1().min_w_0().flex().items_center().justify_end().gap(px(7.)).child(label).child(dot)),
        DockSide::Right | DockSide::Float => pill
            .pl(px(13.))
            .pr(px(10.))
            .justify_between()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().flex().items_center().gap(px(7.)).child(dot).child(label))
            .child(badge),
    }
}

fn compute_window_bounds(
    dock: DockSide,
    expanded: bool,
    pill_w: f32,
    edge_y: f32,
    float_x: Option<f32>,
    area: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let (win_w, win_h) = if expanded {
        let w = match dock {
            DockSide::Right | DockSide::Left => CARD_W + GUTTER_X + CARD_EDGE_GAP,
            DockSide::Float => CARD_W + GUTTER_X * 2.,
        };
        (w, CARD_H + GUTTER_TOP + GUTTER_BOT)
    } else {
        let w = match dock {
            DockSide::Right | DockSide::Left => pill_w + GUTTER_X,
            DockSide::Float => pill_w + GUTTER_X * 2.,
        };
        (w, PILL_H + GUTTER_TOP + GUTTER_BOT)
    };

    let ax = f32::from(area.origin.x);
    let ay = f32::from(area.origin.y);
    let ar = f32::from(area.right());
    let ab = f32::from(area.bottom());

    let x = match dock {
        DockSide::Right => (ar - win_w).max(ax),
        DockSide::Left => ax,
        DockSide::Float => {
            let def = (ar - win_w - 28.).max(ax + 16.);
            float_x.unwrap_or(def).clamp(ax, (ar - win_w).max(ax))
        }
    };
    let y = edge_y.clamp(ay, (ab - win_h).max(ay));
    Bounds {
        origin: point(px(x.round()), px(y.round())),
        size: size(px(win_w.round()), px(win_h.round())),
    }
}

impl StickyNoteView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let p = crate::settings::prefs();
        let mode = if p.sticky_mode == "note" { Mode::Note } else { Mode::Todos };
        let dock = DockSide::from_pref(&p.sticky_dock);
        let on_top = p.sticky_on_top;
        let opacity = p.sticky_opacity.clamp(55, 100);
        let collapsed = p.sticky_collapsed;
        let pinned = if collapsed { false } else { p.sticky_pinned || dock == DockSide::Float };
        let edge_y = if p.sticky_y.is_finite() && p.sticky_y >= 0. {
            p.sticky_y
        } else {
            p.sticky_bounds.map_or(120., |b| b[1].max(0.))
        };
        let float_x = p.sticky_bounds.map(|b| b[0]);

        crate::on_top::make_borderless_transparent(window);
        crate::on_top::set(window, on_top);

        let area = window
            .display(cx)
            .or_else(|| cx.primary_display())
            .map(|d| d.visible_bounds())
            .unwrap_or_else(|| Bounds { origin: point(px(0.), px(0.)), size: size(px(1440.), px(900.)) });
        let now_ms = crate::time::now_ms() as i64;
        let all = reminder_service::all_items(cx);
        let (_, _, _, _, pill_w) = capsule_summary(&all, dock, None, now_ms);
        let initial = compute_window_bounds(dock, !collapsed, pill_w, edge_y, float_x, area);
        crate::on_top::set_bounds(window, initial.origin, initial.size);

        let input = cx.new(|cx| {
            let mut f = TextField::new(tr("添加待办，如 17:30 合并补丁…", "Add to-do, e.g. 17:30 merge patch…"), cx);
            f.size = 13.;
            f.line_height = 20.;
            f
        });
        let note_input = cx.new(|cx| {
            let mut f = TextField::new(tr("随手记一行到默认便签…", "Jot a line to default sticky…"), cx);
            f.size = 13.;
            f.line_height = 20.;
            f
        });

        let s1 = cx.subscribe_in(&input, window, |v, field, ev: &TextFieldEvent, _, cx| {
            if matches!(ev, TextFieldEvent::Submit) {
                v.submit_todo(field, cx);
            } else if matches!(ev, TextFieldEvent::Changed) {
                cx.notify();
            }
        });
        let s2 = cx.subscribe_in(&note_input, window, |v, field, ev: &TextFieldEvent, _, cx| {
            if matches!(ev, TextFieldEvent::Submit) {
                v.submit_note(field, cx);
            } else if matches!(ev, TextFieldEvent::Changed) {
                cx.notify();
            }
        });
        let s3 = cx.observe_window_bounds(window, |v, window, cx| {
            v.on_window_bounds_changed(window, cx);
        });
        let s4 = cx.observe_window_activation(window, |v, window, cx| {
            if !window.is_window_active() && v.menu_open {
                v.menu_open = false;
                cx.notify();
            }
        });

        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            if let Some(view) = entity.upgrade() {
                view.read(cx).save_prefs(window);
            }
            cx.set_global(StickyHandle(None));
            true
        });

        Self {
            mode,
            dock,
            collapsed,
            pinned,
            hover_peek: false,
            hovered: false,
            hover_gen: 0,
            snap_gen: 0,
            suppress_bounds_until: Some(web_time::Instant::now() + Duration::from_millis(350)),
            on_top,
            opacity,
            show_done: false,
            menu_open: false,
            edge_y,
            float_x,
            receipt: None,
            receipt_gen: 0,
            undo: None,
            undo_gen: 0,
            input,
            note_input,
            scroll: ScrollHandle::new(),
            note_scroll: ScrollHandle::new(),
            _subs: vec![s1, s2, s3, s4],
        }
    }

    fn is_expanded(&self) -> bool {
        !self.collapsed || self.hover_peek
    }

    fn save_prefs(&self, window: &Window) {
        let mut p = crate::settings::prefs();
        if let Some(b) = crate::on_top::window_rect(window) {
            let x = f32::from(b.origin.x);
            let y = f32::from(b.origin.y);
            if x.is_finite() && y.is_finite() {
                p.sticky_bounds = Some([x, y, CARD_W, CARD_H]);
            }
        }
        p.sticky_y = self.edge_y;
        p.sticky_dock = self.dock.as_pref().into();
        p.sticky_collapsed = self.collapsed;
        p.sticky_pinned = self.pinned;
        p.sticky_on_top = self.on_top;
        p.sticky_opacity = self.opacity;
        p.sticky_mode = match self.mode { Mode::Todos => "todos".into(), Mode::Note => "note".into() };
        let _ = crate::settings::save(&p);
    }

    fn display_area(&self, window: &Window, cx: &App) -> Bounds<Pixels> {
        window
            .display(cx)
            .or_else(|| cx.primary_display())
            .map(|d| d.visible_bounds())
            .unwrap_or_else(|| Bounds { origin: point(px(0.), px(0.)), size: size(px(1440.), px(900.)) })
    }

    fn apply_geometry(&mut self, window: &mut Window, cx: &App) {
        let now_ms = crate::time::now_ms() as i64;
        let all = reminder_service::all_items(cx);
        let (_, _, _, _, pill_w) = capsule_summary(&all, self.dock, self.receipt.as_ref().map(|r| r.0.as_str()), now_ms);
        let area = self.display_area(window, cx);
        let target = compute_window_bounds(self.dock, self.is_expanded(), pill_w, self.edge_y, self.float_x, area);
        self.suppress_bounds_until = Some(web_time::Instant::now() + Duration::from_millis(260));
        crate::on_top::set_bounds(window, target.origin, target.size);
    }

    fn on_window_bounds_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.suppress_bounds_until.is_some_and(|t| web_time::Instant::now() < t) {
            return;
        }
        let Some(b) = crate::on_top::window_rect(window) else { return };
        let area = self.display_area(window, cx);
        let x = f32::from(b.origin.x);
        let y = f32::from(b.origin.y);
        let w = f32::from(b.size.width);
        if !x.is_finite() || !y.is_finite() || w < 30. { return; }

        self.edge_y = y.clamp(f32::from(area.origin.y), (f32::from(area.bottom()) - f32::from(b.size.height)).max(f32::from(area.origin.y)));
        self.float_x = Some(x);

        let left_gap = (x - f32::from(area.origin.x)).abs();
        let right_gap = (f32::from(area.right()) - (x + w)).abs();
        let next_dock = if left_gap <= SNAP_THRESHOLD {
            DockSide::Left
        } else if right_gap <= SNAP_THRESHOLD {
            DockSide::Right
        } else {
            DockSide::Float
        };

        self.snap_gen = self.snap_gen.wrapping_add(1);
        let seq = self.snap_gen;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(180)).await;
            let _ = this.update_in(cx, |v, window, cx| {
                if v.snap_gen != seq { return; }
                let changed = v.dock != next_dock;
                v.dock = next_dock;
                if next_dock != DockSide::Float {
                    v.apply_geometry(window, cx);
                }
                v.save_prefs(window);
                if changed { cx.notify(); }
            });
        }).detach();
    }

    fn on_hover_changed(&mut self, hovered: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.hovered = hovered;
        self.hover_gen = self.hover_gen.wrapping_add(1);
        let seq = self.hover_gen;
        if hovered {
            if self.collapsed && !self.hover_peek && self.dock != DockSide::Float {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(140)).await;
                    let _ = this.update_in(cx, |v, window, cx| {
                        if v.hover_gen == seq && v.hovered && v.collapsed && !v.hover_peek && v.dock != DockSide::Float {
                            v.hover_peek = true;
                            v.apply_geometry(window, cx);
                            cx.notify();
                        }
                    });
                }).detach();
            }
        } else if !self.pinned && (self.hover_peek || !self.collapsed) && !self.menu_open {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(220)).await;
                let _ = this.update_in(cx, |v, window, cx| {
                    let typing = v.input.read(cx).is_focused(window) || v.note_input.read(cx).is_focused(window);
                    if v.hover_gen == seq && !v.hovered && !v.pinned && !v.menu_open && !typing {
                        v.collapsed = true;
                        v.hover_peek = false;
                        v.apply_geometry(window, cx);
                        cx.notify();
                    }
                });
            }).detach();
        }
    }

    fn expand_and_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.receipt = None;
        self.collapsed = false;
        self.pinned = true;
        self.hover_peek = false;
        self.apply_geometry(window, cx);
        self.save_prefs(window);
        cx.notify();
    }

    fn fold_to_capsule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = false;
        self.collapsed = true;
        self.pinned = false;
        self.hover_peek = false;
        self.apply_geometry(window, cx);
        self.save_prefs(window);
        cx.notify();
    }

    fn toggle_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        if self.pinned {
            self.collapsed = false;
            self.hover_peek = false;
        }
        self.save_prefs(window);
        cx.notify();
    }

    fn set_dock(&mut self, dock: DockSide, window: &mut Window, cx: &mut Context<Self>) {
        self.dock = dock;
        self.menu_open = false;
        if dock == DockSide::Float && self.float_x.is_none() {
            let area = self.display_area(window, cx);
            self.float_x = Some((f32::from(area.origin.x) + (f32::from(area.size.width) - CARD_W) / 2.).round());
        }
        self.apply_geometry(window, cx);
        self.save_prefs(window);
        cx.notify();
    }

    fn set_opacity(&mut self, percent: u8, window: &mut Window, cx: &mut Context<Self>) {
        self.opacity = percent.clamp(55, 100);
        self.save_prefs(window);
        cx.notify();
    }

    fn toggle_on_top(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_top = !self.on_top;
        crate::on_top::set(window, self.on_top);
        self.save_prefs(window);
        cx.notify();
    }

    fn set_mode(&mut self, mode: Mode, window: &Window, cx: &mut Context<Self>) {
        self.mode = mode;
        self.menu_open = false;
        self.save_prefs(window);
        cx.notify();
    }

    fn trigger_undo(&mut self, label: &str, action: UndoAction, window: &mut Window, cx: &mut Context<Self>) {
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
        cx.defer(move |cx| match action {
            UndoAction::CheckTodo { doc_id, block_ref } => {
                let _ = reminder_service::toggle_todo(&doc_id, &block_ref, false, cx);
            }
            UndoAction::DeleteTodo { doc_id, block } => {
                let _ = reminder_service::restore_todo(&doc_id, block, cx);
            }
        });
        cx.notify();
    }

    fn flash_receipt(&mut self, msg: String, window: &mut Window, cx: &mut Context<Self>) {
        self.receipt_gen = self.receipt_gen.wrapping_add(1);
        let seq = self.receipt_gen;
        self.receipt = Some((msg, seq));
        if !self.is_expanded() {
            self.apply_geometry(window, cx);
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(2600)).await;
            let _ = this.update_in(cx, |v, window, cx| {
                if v.receipt.as_ref().is_some_and(|r| r.1 == seq) {
                    v.receipt = None;
                    if !v.is_expanded() {
                        v.apply_geometry(window, cx);
                    }
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    fn submit_todo(&mut self, field: &Entity<TextField>, cx: &mut Context<Self>) {
        let text = field.read(cx).text.clone();
        if text.trim().is_empty() { return; }
        field.update(cx, |f, cx| f.set_text("", cx));
        cx.defer(move |cx| { let _ = reminder_service::quick_add_todo(&text, cx); });
    }

    fn submit_note(&mut self, field: &Entity<TextField>, cx: &mut Context<Self>) {
        let text = field.read(cx).text.clone();
        if text.trim().is_empty() { return; }
        field.update(cx, |f, cx| f.set_text("", cx));
        cx.defer(move |cx| { let _ = append_sticky_line(&text, cx); });
    }
}

/// Toggle the desktop sticky capsule window open or closed.
pub fn toggle(cx: &mut App) {
    if let Some(handle) = cx.try_global::<StickyHandle>().and_then(|h| h.0) {
        let closed = handle.update(cx, |v, window, _| {
            v.save_prefs(window);
            window.remove_window();
            true
        }).unwrap_or(false);
        cx.set_global(StickyHandle(None));
        if closed { return; }
    }
    open(cx);
}

/// Open (or bring to front) the desktop sticky capsule window.
pub fn open(cx: &mut App) {
    if crate::devtools::scripted() { return; }
    if let Some(handle) = cx.try_global::<StickyHandle>().and_then(|h| h.0)
        && handle.update(cx, |v, window, cx| {
            if v.collapsed {
                v.expand_and_pin(window, cx);
            }
            window.activate_window();
            cx.notify();
        }).is_ok()
    {
        cx.activate(true);
        return;
    }

    let p = crate::settings::prefs();
    let dock = DockSide::from_pref(&p.sticky_dock);
    let collapsed = p.sticky_collapsed;
    let edge_y = if p.sticky_y.is_finite() && p.sticky_y >= 0. {
        p.sticky_y
    } else {
        p.sticky_bounds.map_or(120., |b| b[1].max(0.))
    };
    let float_x = p.sticky_bounds.map(|b| b[0]);
    let now_ms = crate::time::now_ms() as i64;
    let all = reminder_service::all_items(cx);
    let (_, _, _, _, pill_w) = capsule_summary(&all, dock, None, now_ms);
    let area = cx.primary_display()
        .map(|d| d.visible_bounds())
        .unwrap_or_else(|| Bounds { origin: point(px(0.), px(0.)), size: size(px(1440.), px(900.)) });
    let bounds = compute_window_bounds(dock, !collapsed, pill_w, edge_y, float_x, area);

    let res = cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::PopUp,
        app_id: Some(crate::APP_ID.into()),
        window_decorations: Some(WindowDecorations::Client),
        titlebar: None,
        is_resizable: false,
        is_minimizable: false,
        app_owns_titlebar_drag: true,
        focus: !collapsed,
        ..Default::default()
    }, |window, cx| cx.new(|cx| StickyNoteView::new(window, cx)));

    if let Ok(handle) = res {
        cx.set_global(StickyHandle(Some(handle)));
    }
}

/// Flash a transient 2.6s green-dot receipt in the sticky capsule after Quick Capture submits.
pub fn show_receipt(text: String, cx: &mut App) {
    if let Some(handle) = cx.try_global::<StickyHandle>().and_then(|h| h.0) {
        let _ = handle.update(cx, |v, window, cx| v.flash_receipt(text, window, cx));
    }
}

/// Refresh the sticky capsule and all open independent desktop sticky cards.
pub fn refresh(cx: &mut App) {
    // Prune any pinned doc IDs that were deleted from the library and close their floating cards.
    if let Some(store) = cx.try_global::<crate::shared_store::SharedStore>() {
        let entries = store.listed_rows();
        let removed = crate::sticky_store::mutate(cx, |s| s.prune_missing(&entries));
        for id in removed {
            close_card_window(&id, cx);
        }
    }

    if let Some(handles) = cx.try_global::<DesktopStickyHandles>().map(|h| h.0.values().copied().collect::<Vec<_>>()) {
        for h in handles {
            let _ = h.update(cx, |_, _, cx| cx.notify());
        }
    }

    if let Some(handle) = cx.try_global::<StickyHandle>().and_then(|h| h.0) {
        let p = crate::settings::prefs();
        let _ = handle.update(cx, |v, window, cx| {
            let mut geom_changed = false;
            let pref_dock = DockSide::from_pref(&p.sticky_dock);
            if v.dock != pref_dock {
                v.dock = pref_dock;
                geom_changed = true;
            }
            if v.opacity != p.sticky_opacity.clamp(55, 100) {
                v.opacity = p.sticky_opacity.clamp(55, 100);
            }
            if v.on_top != p.sticky_on_top {
                v.on_top = p.sticky_on_top;
                crate::on_top::set(window, v.on_top);
            }
            if geom_changed || !v.is_expanded() {
                v.apply_geometry(window, cx);
            }
            cx.notify();
        });
    }
}

/// Auto-open sticky capsule (if enabled) and restore pinned desktop sticky cards on startup.
pub fn maybe_auto_open(cx: &mut App) {
    crate::sticky_store::init(cx);
    if crate::devtools::scripted() { return; }
    if crate::settings::prefs().sticky_auto_open {
        open(cx);
    }
    restore_pinned_stickies(cx);
}

pub fn is_pinned_to_desktop(doc_id: &str, cx: &App) -> bool {
    crate::sticky_store::state(cx).is_pinned(doc_id)
}

pub fn desktop_stickies_hidden(cx: &App) -> bool {
    crate::sticky_store::state(cx).desktop_hidden
}

pub fn forget_card_handle(doc_id: &str, cx: &mut App) {
    if cx.has_global::<DesktopStickyHandles>() {
        cx.global_mut::<DesktopStickyHandles>().0.remove(doc_id);
    }
}

fn close_card_window(doc_id: &str, cx: &mut App) {
    if !cx.has_global::<DesktopStickyHandles>() { return; }
    if let Some(handle) = cx.global_mut::<DesktopStickyHandles>().0.remove(doc_id) {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

fn open_card_window(doc_id: String, focus: bool, cx: &mut App) {
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return; }
    if !cx.has_global::<DesktopStickyHandles>() {
        cx.set_global(DesktopStickyHandles::default());
    }
    if let Some(handle) = cx.global::<DesktopStickyHandles>().0.get(&doc_id).copied() {
        let ok = handle.update(cx, |_, window, cx| {
            if focus {
                window.activate_window();
            }
            cx.notify();
        }).is_ok();
        if ok {
            if focus { cx.activate(true); }
            return;
        }
        cx.global_mut::<DesktopStickyHandles>().0.remove(&doc_id);
    }

    let area = cx.primary_display()
        .map(|d| d.visible_bounds())
        .unwrap_or_else(|| Bounds { origin: point(px(0.), px(0.)), size: size(px(1440.), px(900.)) });
    let (card_bounds, opacity, on_top, collapsed) = {
        let st = crate::sticky_store::state(cx);
        let rec = st.get_pinned(&doc_id).cloned().unwrap_or_default();
        let bounds = match rec.bounds {
            Some(b) => crate::sticky_store::clamp_card_bounds(b, area),
            None => {
                let b = crate::sticky_store::next_cascade_bounds(&st.pinned, area);
                let did = doc_id.clone();
                crate::sticky_store::mutate(cx, |s| {
                    if let Some(p) = s.get_pinned_mut(&did) { p.bounds = Some(b); }
                });
                b
            }
        };
        (bounds, rec.opacity, rec.on_top, rec.collapsed)
    };
    let win_bounds = crate::sticky_card::outer_window_bounds(card_bounds, collapsed);
    let did = doc_id.clone();
    let res = cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(win_bounds)),
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::PopUp,
        app_id: Some(crate::APP_ID.into()),
        window_decorations: Some(WindowDecorations::Client),
        titlebar: None,
        is_resizable: false,
        is_minimizable: false,
        app_owns_titlebar_drag: true,
        focus,
        ..Default::default()
    }, |window, cx| cx.new(|cx| crate::sticky_card::StickyCardView::new(did, card_bounds, opacity, on_top, collapsed, window, cx)));

    if let Ok(handle) = res {
        cx.global_mut::<DesktopStickyHandles>().0.insert(doc_id, handle);
        if focus { cx.activate(true); }
    }
}

/// Pin `doc_id` to the desktop and open its independent floating card window.
pub fn pin_to_desktop(doc_id: String, cx: &mut App) {
    let p = crate::settings::prefs();
    let was_hidden = crate::sticky_store::state(cx).desktop_hidden;
    crate::sticky_store::mutate(cx, |s| {
        s.pin(doc_id.clone(), p.sticky_opacity, p.sticky_on_top);
        s.desktop_hidden = false;
    });
    if was_hidden {
        restore_pinned_stickies(cx);
    }
    open_card_window(doc_id, true, cx);
    notify_workspaces(cx);
    refresh(cx);
}

/// Unpin `doc_id` from the desktop (closes its floating window, keeps the file safely on disk).
pub fn unpin_from_desktop(doc_id: &str, cx: &mut App) {
    crate::sticky_store::mutate(cx, |s| { s.unpin(doc_id); });
    close_card_window(doc_id, cx);
    notify_workspaces(cx);
    refresh(cx);
}

/// Toggle whether `doc_id` is pinned to the desktop; returns the new pinned state.
pub fn toggle_pin_to_desktop(doc_id: String, cx: &mut App) -> bool {
    if is_pinned_to_desktop(&doc_id, cx) {
        unpin_from_desktop(&doc_id, cx);
        false
    } else {
        pin_to_desktop(doc_id, cx);
        true
    }
}

/// Bring an already-pinned sticky window to front (opening it if temporarily hidden).
pub fn focus_or_open_sticky(doc_id: String, cx: &mut App) {
    if crate::sticky_store::state(cx).desktop_hidden {
        set_desktop_stickies_hidden(false, cx);
    }
    open_card_window(doc_id, true, cx);
}

/// Temporarily hide or re-show all pinned desktop sticky windows without clearing the pinned list.
pub fn set_desktop_stickies_hidden(hidden: bool, cx: &mut App) {
    crate::sticky_store::mutate(cx, |s| s.desktop_hidden = hidden);
    if hidden {
        if let Some(ids) = cx.try_global::<DesktopStickyHandles>().map(|h| h.0.keys().cloned().collect::<Vec<_>>()) {
            for id in ids {
                close_card_window(&id, cx);
            }
        }
    } else {
        restore_pinned_stickies(cx);
    }
    notify_workspaces(cx);
    refresh(cx);
}

/// Toggle temporary visibility of all pinned desktop sticky windows.
pub fn toggle_desktop_stickies_visible(cx: &mut App) {
    let st = crate::sticky_store::state(cx);
    if st.pinned.is_empty() {
        open_stickies_manager(cx);
        return;
    }
    set_desktop_stickies_hidden(!st.desktop_hidden, cx);
}

/// Restore all pinned desktop sticky windows (no-op if `desktop_hidden` is true).
pub fn restore_pinned_stickies(cx: &mut App) {
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return; }
    if let Some(store) = cx.try_global::<crate::shared_store::SharedStore>() {
        let entries = store.listed_rows();
        crate::sticky_store::mutate(cx, |s| { s.prune_missing(&entries); });
    }
    let st = crate::sticky_store::state(cx);
    if st.desktop_hidden { return; }
    for p in st.pinned {
        open_card_window(p.doc_id, false, cx);
    }
}

/// Open or activate the main PawMD window and navigate straight to `View::Stickies`.
pub fn open_stickies_manager(cx: &mut App) {
    let target = cx.windows().into_iter().find_map(|w| w.downcast::<crate::app::Workspace>());
    if let Some(ws) = target {
        let _ = ws.update(cx, |w, window, cx| {
            if !crate::devtools::scripted() { window.activate_window(); }
            w.show_view(crate::app::View::Stickies, cx);
        });
        if !crate::devtools::scripted() { cx.activate(true); }
    } else {
        crate::open_main_window(false, None, cx);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            cx.update(|cx| {
                if let Some(ws) = cx.windows().into_iter().find_map(|w| w.downcast::<crate::app::Workspace>()) {
                    let _ = ws.update(cx, |w, window, cx| {
                        if !crate::devtools::scripted() { window.activate_window(); }
                        w.show_view(crate::app::View::Stickies, cx);
                    });
                }
            });
        }).detach();
    }
}

impl Render for StickyNoteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now_ms = crate::time::now_ms() as i64;
        let dark = crate::theme::dark();
        let all = reminder_service::all_items(cx);
        let surface_alpha = (f32::from(self.opacity) / 100.).clamp(0.55, 1.);

        let outer_pad = |d: Div, expanded: bool| -> Div {
            let d = d.pt(px(GUTTER_TOP)).pb(px(GUTTER_BOT));
            match (self.dock, expanded) {
                (DockSide::Right, false) => d.pl(px(GUTTER_X)).pr(px(0.)).justify_end(),
                (DockSide::Right, true) => d.pl(px(GUTTER_X)).pr(px(CARD_EDGE_GAP)).justify_end(),
                (DockSide::Left, false) => d.pl(px(0.)).pr(px(GUTTER_X)).justify_start(),
                (DockSide::Left, true) => d.pl(px(CARD_EDGE_GAP)).pr(px(GUTTER_X)).justify_start(),
                (DockSide::Float, _) => d.px(px(GUTTER_X)).justify_center(),
            }
        };

        if !self.is_expanded() {
            let (tone, summary, count, quiet_bookmark, inner_w) =
                capsule_summary(&all, self.dock, self.receipt.as_ref().map(|r| r.0.as_str()), now_ms);
            let pill = render_capsule_pill("st-pill-face", self.dock, tone, &summary, count, quiet_bookmark, inner_w, surface_alpha)
                .on_hover(cx.listener(|v, hovered: &bool, window, cx| v.on_hover_changed(*hovered, window, cx)))
                .on_click(cx.listener(|v, _, window, cx| v.expand_and_pin(window, cx)));

            return outer_pad(div().size_full().flex().items_start(), false)
                .font_family(crate::theme::ui_family())
                .child(pill)
                .into_any_element();
        }

        // Expanded working card (332 × 396px, R+4 = 16px, affectUI 0.5pt ring + soft drop shadow)
        let active_items = filter_items(&all, TodoFilter::All, now_ms);
        let done_items = filter_items(&all, TodoFilter::Done, now_ms);
        let active_count = active_items.len();
        let done_count = done_items.len();
        let sticky_state = crate::sticky_store::state(cx);
        let pinned_count = sticky_state.pinned.len();
        let stickies_hidden = sticky_state.desktop_hidden;
        let is_todos = self.mode == Mode::Todos;

        // Compact Vega Segmented Control (outer 10px, inner 7px; elevated active thumb in dark mode per 偏差 C)
        let seg_track_bg: Hsla = rgb(if dark { 0x1e1e1e } else { 0xf2f2f0 }).into();
        let seg_active_bg: Hsla = rgb(if dark { 0x3a3a3a } else { 0xffffff }).into();
        let seg_tab = |id: &'static str, label: &'static str, badge: Option<usize>, active: bool, mode: Mode| {
            div()
                .id(id)
                .h(px(24.))
                .px(px(9.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .cursor_pointer()
                .text_size(px(12.))
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .text_color(if active { color::foreground() } else { color::muted_foreground() })
                .when(active, |d| d.bg(seg_active_bg).shadow(shadow::frame()))
                .when(!active, |d| d.hover(|s| s.text_color(color::foreground())))
                .child(label)
                .when_some(badge, |d, n| {
                    d.child(div().text_size(px(11.5)).text_color(color::muted_foreground()).child(n.to_string()))
                })
                .on_click(cx.listener(move |v, _, window, cx| v.set_mode(mode, window, cx)))
        };

        let fold_icon = if self.dock == DockSide::Left { "chevron-left" } else { "chevron-right" };
        let pin_tip = if self.pinned {
            tr("已钉住常驻（点击切为悬停自动收起）", "Pinned open (click for hover auto-collapse)")
        } else {
            tr("钉住展开（关闭后指针移开自动缩回贴边）", "Pin open (auto-collapses when pointer leaves)")
        };

        let header = div()
            .h(px(44.))
            .px(px(10.))
            .pt(px(4.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex_none()
                    .h(px(30.))
                    .p(px(3.))
                    .rounded(px(10.))
                    .bg(seg_track_bg)
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(seg_tab("st-tab-todos", tr("待办", "Todos"), Some(active_count), is_todos, Mode::Todos))
                    .child(seg_tab("st-tab-note", tr("便签", "Stickies"), (pinned_count > 0).then_some(pinned_count), !is_todos, Mode::Note)),
            )
            // Quiet drag strip: clean at rest, native window drag anywhere in center
            .child(div().flex_1().min_w(px(16.)).h(px(28.)).title_bar())
            .child(
                div()
                    .flex_none()
                    .no_drag()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        Button::ghost("st-pin")
                            .sized(ButtonSize::Tool)
                            .icon(if self.pinned { "pin-filled" } else { "pin" })
                            .selected(self.pinned)
                            .tip(pin_tip, None)
                            .on_click(cx.listener(|v, _, window, cx| v.toggle_pin(window, cx))),
                    )
                    .child(
                        Button::ghost("st-fold")
                            .sized(ButtonSize::Tool)
                            .icon(fold_icon)
                            .tip(tr("收起为贴边胶囊", "Collapse to edge capsule"), None)
                            .on_click(cx.listener(|v, _, window, cx| v.fold_to_capsule(window, cx))),
                    )
                    .child(
                        Button::ghost("st-more")
                            .sized(ButtonSize::Tool)
                            .icon("ellipsis")
                            .selected(self.menu_open)
                            .tip(tr("透明度与停靠位置", "Opacity & dock position"), None)
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.menu_open = !v.menu_open;
                                cx.notify();
                            })),
                    ),
            );

        // Elevated More Popover Menu (steps UP to #333333 in dark mode per DESIGN_SYSTEM.md 偏差 C)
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
                .id("st-more-popover")
                .absolute()
                .top(px(42.))
                .right(px(8.))
                .w(px(216.))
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
                        .child(op_btn(100, "st-op-100"))
                        .child(op_btn(90, "st-op-90"))
                        .child(op_btn(80, "st-op-80"))
                        .child(op_btn(65, "st-op-65")),
                )
                .child(MenuSeparator::new())
                .child(
                    MenuItem::new("st-dock-r")
                        .label(tr("贴靠屏幕右侧", "Dock to right edge"))
                        .checked(self.dock == DockSide::Right)
                        .on_click(cx.listener(|v, _, window, cx| v.set_dock(DockSide::Right, window, cx))),
                )
                .child(
                    MenuItem::new("st-dock-l")
                        .label(tr("贴靠屏幕左侧", "Dock to left edge"))
                        .checked(self.dock == DockSide::Left)
                        .on_click(cx.listener(|v, _, window, cx| v.set_dock(DockSide::Left, window, cx))),
                )
                .child(
                    MenuItem::new("st-dock-f")
                        .label(tr("脱离边缘自由悬浮", "Float freely"))
                        .checked(self.dock == DockSide::Float)
                        .on_click(cx.listener(|v, _, window, cx| v.set_dock(DockSide::Float, window, cx))),
                )
                .child(MenuSeparator::new())
                .when(pinned_count > 0, |d| {
                    d.child(
                        MenuItem::new("st-toggle-cards")
                            .icon(if stickies_hidden { "eye" } else { "eye-open" })
                            .label(if stickies_hidden { tr("显示全部桌面便签", "Show all desktop stickies") } else { tr("暂时隐藏全部桌面便签", "Hide all desktop stickies") })
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.menu_open = false;
                                cx.defer(move |cx| set_desktop_stickies_hidden(!stickies_hidden, cx));
                            })),
                    )
                })
                .child(
                    MenuItem::new("st-open-mgr")
                        .icon("sticky-note")
                        .label(tr("打开便签管理页", "Open Stickies Manager"))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.menu_open = false;
                            cx.defer(open_stickies_manager);
                        })),
                )
                .child(MenuSeparator::new())
                .child(
                    MenuItem::new("st-ontop")
                        .icon("layer-front")
                        .label(tr("始终保持在最前", "Always on top"))
                        .checked(self.on_top)
                        .on_click(cx.listener(|v, _, window, cx| v.toggle_on_top(window, cx))),
                )
                .child(
                    MenuItem::new("st-hide")
                        .label(tr("隐藏桌面便签", "Hide sticky capsule"))
                        .shortcut(crate::shortcuts::pretty(&crate::shortcuts::sticky_key()))
                        .on_click(cx.listener(|v, _, window, cx| {
                            v.save_prefs(window);
                            cx.defer(|cx| {
                                if cx.has_global::<StickyHandle>()
                                    && let Some(h) = cx.global_mut::<StickyHandle>().0.take()
                                {
                                    let _ = h.update(cx, |_, window, _| window.remove_window());
                                }
                            });
                        })),
                )
        });

        let body: AnyElement = if is_todos {
            let focused = self.input.read(cx).is_focused(window);
            let has_text = !self.input.read(cx).text.trim().is_empty();
            let (rose_bg, rose_fg) = chip::colors(4);

            let mut list = div().flex().flex_col().gap(px(2.)).px(px(8.)).pt(px(2.)).pb(px(10.));
            if active_items.is_empty() && (!self.show_done || done_items.is_empty()) {
                list = list.child(
                    div()
                        .py(px(40.))
                        .px(px(20.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .size(px(32.))
                                .rounded_full()
                                .bg(color::muted())
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("check", 16., color::muted_foreground())),
                        )
                        .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(color::foreground()).child(tr("待办已全部完成", "All tasks completed")))
                        .child(
                            div()
                                .max_w(px(236.))
                                .text_center()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(color::muted_foreground())
                                .child(tr("收起后缩为 42px 边缘静默窄签，新提醒到点再自动亮起", "Collapses into a quiet 42px edge bookmark until the next reminder")),
                        ),
                );
            } else {
                let render_row = |ix: usize, it: TodoReminderItem, is_done_section: bool, cx: &mut Context<Self>| -> Stateful<Div> {
                    let doc_id = it.doc_id.clone();
                    let block_ref = it.block_ref.clone();
                    let doc_jump = doc_id.clone();
                    let ref_jump = block_ref.clone();
                    let doc_snz = doc_id.clone();
                    let ref_snz = block_ref.clone();
                    let doc_del = doc_id.clone();
                    let ref_del = block_ref.clone();
                    let done = it.done;
                    let is_todo = it.is_todo;
                    let text = if it.text.is_empty() { tr("（无内容）", "(Empty)").to_string() } else { it.text.clone() };
                    let time_el = (!done).then_some(it.reminder).flatten().map(|r| {
                        let (label, overdue) = compact_time_label(r.expire, r.whole_day, now_ms);
                        if overdue {
                            div()
                                .flex_none()
                                .h(px(20.))
                                .px(px(7.))
                                .rounded_full()
                                .bg(rose_bg)
                                .flex()
                                .items_center()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rose_fg)
                                .child(label)
                                .into_any_element()
                        } else {
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .text_size(px(12.))
                                .text_color(color::muted_foreground())
                                .child("·")
                                .child(label)
                                .into_any_element()
                        }
                    });
                    let row_key = if is_done_section { 10000 + ix } else { ix };
                    let group_name = SharedString::from(format!("st-row-{row_key}"));

                    div()
                        .id(("st-row", row_key))
                        .group(group_name.clone())
                        .px(px(8.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .flex()
                        .items_start()
                        .gap(px(9.))
                        .hover(|s| s.bg(color::accent_hover()))
                        .child(if is_todo {
                            let d_chk = doc_id.clone();
                            let r_chk = block_ref.clone();
                            div()
                                .id(("st-chk", row_key))
                                .pt(px(2.))
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                                    cx.stop_propagation();
                                    let d = d_chk.clone();
                                    let r = r_chk.clone();
                                    let next_done = !done;
                                    if let Ok(res) = reminder_service::toggle_todo(&d, &r, next_done, cx)
                                        && res.done
                                    {
                                        v.trigger_undo(tr("已勾完", "Done"), UndoAction::CheckTodo { doc_id: d, block_ref: res.new_ref }, window, cx);
                                    }
                                }))
                                .child(Checkbox::new(done))
                                .into_any_element()
                        } else {
                            div().pt(px(2.)).child(icon("ft-date", 14., color::muted_foreground())).into_any_element()
                        })
                        .child(
                            div()
                                .id(("st-main", row_key))
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let d = doc_jump.clone();
                                    let r = ref_jump.clone();
                                    cx.defer(move |cx| reminder_service::jump_to_item(d, r, cx));
                                }))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .line_height(px(19.))
                                        .text_color(if done { color::muted_foreground() } else { color::foreground() })
                                        .when(done, |d| d.line_through())
                                        .child(text),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(div().max_w(px(148.)).truncate().text_size(px(12.)).text_color(color::muted_foreground()).child(it.doc_title.clone()))
                                        .children(time_el),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .invisible()
                                .group_hover(group_name, |s| s.visible())
                                .when(!done, |d| {
                                    d.child(
                                        Button::outline(("st-1h", row_key))
                                            .sized(ButtonSize::Xs)
                                            .label("+1h")
                                            .tip(tr("推迟 1 小时", "Snooze 1 hour"), None)
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                let d = doc_snz.clone();
                                                let r = ref_snz.clone();
                                                let base = it.reminder.map_or(now_ms, |rem| rem.expire.max(now_ms));
                                                let t = base + HOUR_MS;
                                                cx.defer(move |cx| {
                                                    let rem = tasks::make_reminder(t, false, None, None);
                                                    let _ = reminder_service::set_item_reminder(&d, &r, Some(rem), cx);
                                                });
                                            })),
                                    )
                                })
                                .child(
                                    Button::ghost(("st-del", row_key))
                                        .sized(ButtonSize::Xs)
                                        .icon("x")
                                        .tip(tr("删除此条", "Delete"), None)
                                        .on_click(cx.listener(move |v, _, window, cx| {
                                            let d = doc_del.clone();
                                            let r = ref_del.clone();
                                            if let Ok(removed) = reminder_service::delete_todo(&d, &r, cx) {
                                                v.trigger_undo(tr("已删除", "Deleted"), UndoAction::DeleteTodo { doc_id: d, block: removed }, window, cx);
                                            }
                                        })),
                                ),
                        )
                };

                for (ix, it) in active_items.into_iter().enumerate() {
                    list = list.child(render_row(ix, it, false, cx));
                }
                if self.show_done && !done_items.is_empty() {
                    list = list.child(
                        div()
                            .px(px(8.))
                            .pt(px(8.))
                            .pb(px(4.))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::muted_foreground())
                            .child(tr("已完成事项", "Completed")),
                    );
                    for (ix, it) in done_items.into_iter().enumerate() {
                        list = list.child(render_row(ix, it, true, cx));
                    }
                }
            }

            let scope_label = format!("{} {} {done_count}", if self.show_done { "▾" } else { "▸" }, tr("已完成", "Done"));
            let undo_view = self.undo.as_ref().and_then(|(lbl, act, _)| {
                matches!(act, UndoAction::CheckTodo { .. } | UndoAction::DeleteTodo { .. }).then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(12.))
                        .text_color(color::muted_foreground())
                        .child(lbl.clone())
                        .child(
                            Button::secondary("st-undo-todo")
                                .sized(ButtonSize::Xs)
                                .label(tr("撤销", "Undo"))
                                .on_click(cx.listener(|v, _, _, cx| v.run_undo(cx))),
                        )
                })
            });
            let op_hint = (self.opacity < 100 && undo_view.is_none()).then(|| {
                div().text_size(px(12.)).text_color(color::muted_foreground()).child(format!("{}%", self.opacity))
            });

            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div().px(px(10.)).pt(px(4.)).pb(px(6.)).flex_none().child(
                        Field::new("st-todo-field")
                            .sized(FieldSize::Sm)
                            .focused(focused)
                            .pr(px(4.))
                            .child(div().flex_1().min_w_0().child(self.input.clone()))
                            .child(
                                Button::primary("st-todo-add")
                                    .sized(ButtonSize::Xs)
                                    .disabled(!has_text)
                                    .label(tr("添加", "Add"))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        let f = v.input.clone();
                                        v.submit_todo(&f, cx);
                                    })),
                            ),
                    ),
                )
                .child(
                    div()
                        .id("st-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(list)
                        .child(crate::design::scroll::bar("st-scroll", &self.scroll, 0.)),
                )
                .child(Separator::new())
                .child(
                    div()
                        .h(px(34.))
                        .px(px(10.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            Button::ghost("st-scope-done")
                                .sized(ButtonSize::Xs)
                                .label(scope_label)
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.show_done = !v.show_done;
                                    if v.show_done {
                                        v.scroll.scroll_to_bottom();
                                    }
                                    cx.notify();
                                })),
                        )
                        .children(undo_view)
                        .children(op_hint),
                )
                .into_any_element()
        } else {
            let focused = self.note_input.read(cx).is_focused(window);
            let has_text = !self.note_input.read(cx).text.trim().is_empty();
            let default_label = crate::sticky_store::default_sticky_label(cx);
            let entries = cx
                .try_global::<crate::shared_store::SharedStore>()
                .map(|s| s.listed_rows())
                .unwrap_or_default();

            let mut list = div().flex().flex_col().gap(px(4.)).px(px(10.)).pt(px(4.)).pb(px(10.));
            if sticky_state.pinned.is_empty() {
                list = list.child(
                    div()
                        .py(px(28.))
                        .px(px(14.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .size(px(32.))
                                .rounded_full()
                                .bg(color::muted())
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("sticky-note", 16., color::muted_foreground())),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color::foreground())
                                .child(tr("桌面上还没有贴出便签", "No stickies pinned to desktop")),
                        )
                        .child(
                            div()
                                .max_w(px(236.))
                                .text_center()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(color::muted_foreground())
                                .child(tr("可在主窗「便签」页勾选要贴到桌面的便签，或直接新建一张贴出。", "Pin any note from the Stickies view, or create a new desktop sticky below.")),
                        )
                        .child(
                            Button::outline("st-new-sticky-empty")
                                .sized(ButtonSize::Xs)
                                .icon("plus")
                                .label(tr("新建并贴到桌面", "New Desktop Sticky"))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.defer(|cx| {
                                        if let Ok(id) = crate::sticky_store::create_sticky_note(None, None, cx) {
                                            pin_to_desktop(id, cx);
                                        }
                                    });
                                })),
                        ),
                );
            } else {
                for (ix, pin_rec) in sticky_state.pinned.iter().enumerate() {
                    let doc_id = pin_rec.doc_id.clone();
                    let entry = entries.iter().find(|e| e.id == doc_id && e.meta.folder.is_none());
                    let title = entry
                        .map(|e| fdl_core::model::display_title(&e.title))
                        .unwrap_or_else(|| tr("未命名便签", "Untitled Sticky").to_string());
                    let source = entry.and_then(|e| crate::sticky_store::external_source_label(&entries, e, &sticky_state.folder_id));
                    let snippet = entry
                        .map(|e| e.body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string())
                        .unwrap_or_default();
                    let is_def = sticky_state.default_doc_id == doc_id;
                    let group_name = SharedString::from(format!("st-pin-{ix}"));
                    let id_focus = doc_id.clone();
                    let id_open = doc_id.clone();
                    let id_unpin = doc_id.clone();

                    list = list.child(
                        div()
                            .id(("st-pin-row", ix))
                            .group(group_name.clone())
                            .px(px(9.))
                            .py(px(7.))
                            .rounded(px(8.))
                            .bg(color::accent_hover())
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id(("st-pin-main", ix))
                                    .flex_1()
                                    .min_w_0()
                                    .cursor_pointer()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        let id = id_focus.clone();
                                        cx.defer(move |cx| focus_or_open_sticky(id, cx));
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(color::foreground()).child(title))
                                            .when(is_def, |d| {
                                                let (sky_bg, sky_fg) = chip::colors(8);
                                                d.child(div().flex_none().px(px(5.)).h(px(16.)).rounded(px(4.)).bg(sky_bg).flex().items_center().text_size(px(10.)).text_color(sky_fg).child(tr("默认", "Default")))
                                            }),
                                    )
                                    .when(!snippet.is_empty() || source.is_some(), |d| {
                                        let meta_line = match source {
                                            Some(src) if !snippet.is_empty() => format!("{src} · {snippet}"),
                                            Some(src) => src,
                                            None => snippet,
                                        };
                                        d.child(div().truncate().text_size(px(11.5)).text_color(color::muted_foreground()).child(meta_line))
                                    }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .invisible()
                                    .group_hover(group_name, |s| s.visible())
                                    .child(
                                        Button::ghost(("st-pin-open", ix))
                                            .sized(ButtonSize::Xs)
                                            .icon("doc")
                                            .tip(tr("在主窗中打开", "Open in PawMD"), None)
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                let id = id_open.clone();
                                                cx.defer(move |cx| reminder_service::jump_to_item(id, String::new(), cx));
                                            })),
                                    )
                                    .child(
                                        Button::ghost(("st-pin-unpin", ix))
                                            .sized(ButtonSize::Xs)
                                            .icon("x")
                                            .tip(tr("取消贴到桌面", "Unpin from desktop"), None)
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                let id = id_unpin.clone();
                                                cx.defer(move |cx| unpin_from_desktop(&id, cx));
                                            })),
                                    ),
                            ),
                    );
                }
            }

            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div().px(px(10.)).pt(px(4.)).pb(px(6.)).flex_none().child(
                        Field::new("st-note-field")
                            .sized(FieldSize::Sm)
                            .focused(focused)
                            .pr(px(4.))
                            .child(div().flex_1().min_w_0().child(self.note_input.clone()))
                            .child(
                                Button::primary("st-note-add")
                                    .sized(ButtonSize::Xs)
                                    .disabled(!has_text)
                                    .label(tr("记录", "Add"))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        let f = v.note_input.clone();
                                        v.submit_note(&f, cx);
                                    })),
                            ),
                    ),
                )
                .child(
                    div()
                        .px(px(10.))
                        .pb(px(4.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color::muted_foreground())
                                .child(if stickies_hidden && pinned_count > 0 {
                                    crate::localized_format!("已贴桌面 ({pinned_count} · 已隐藏)", "Pinned ({pinned_count} · hidden)")
                                } else {
                                    crate::localized_format!("已贴桌面 ({pinned_count})", "Pinned on desktop ({pinned_count})")
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .when(pinned_count > 0, |d| {
                                    d.child(
                                        Button::ghost("st-hub-vis")
                                            .sized(ButtonSize::Xs)
                                            .label(if stickies_hidden { tr("显示全部", "Show all") } else { tr("隐藏全部", "Hide all") })
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.defer(move |cx| set_desktop_stickies_hidden(!stickies_hidden, cx));
                                            })),
                                    )
                                })
                                .child(
                                    Button::outline("st-hub-new")
                                        .sized(ButtonSize::Xs)
                                        .icon("plus")
                                        .tip(tr("新建便签并贴到桌面", "New desktop sticky"), None)
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            cx.defer(|cx| {
                                                if let Ok(id) = crate::sticky_store::create_sticky_note(None, None, cx) {
                                                    pin_to_desktop(id, cx);
                                                }
                                            });
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("st-note-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.note_scroll)
                        .child(list)
                        .child(crate::design::scroll::bar("st-note-scroll", &self.note_scroll, 0.)),
                )
                .child(Separator::new())
                .child(
                    div()
                        .h(px(34.))
                        .px(px(10.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(color::muted_foreground())
                                .child(crate::localized_format!("速记 → {default_label}", "Quick → {default_label}")),
                        )
                        .child(
                            Button::ghost("st-open-mgr-foot")
                                .sized(ButtonSize::Xs)
                                .label(tr("管理便签 ↗", "Manage ↗"))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.defer(open_stickies_manager);
                                })),
                        ),
                )
                .into_any_element()
        };

        let card = div()
            .id("st-card-face")
            .relative()
            .w(px(CARD_W))
            .h(px(CARD_H))
            .rounded(px(16.))
            .bg(alpha(color::popover(), surface_alpha))
            .shadow(shadow::popover())
            .overflow_hidden()
            .flex()
            .flex_col()
            .text_color(color::foreground())
            .on_hover(cx.listener(|v, hovered: &bool, window, cx| v.on_hover_changed(*hovered, window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| {
                if v.menu_open {
                    v.menu_open = false;
                    cx.notify();
                }
            }))
            .child(header)
            .child(body)
            .children(more_menu);

        outer_pad(div().size_full().flex().items_start(), true)
            .font_family(crate::theme::ui_family())
            .child(card)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{CARD_EDGE_GAP, CARD_W, DockSide, GUTTER_X, MINUTE_MS, PillTone, QUIET_BOOKMARK_W, capsule_summary, compute_window_bounds};
    use fdl_core::model::{InlineReminder, TodoReminderItem};
    use gpui::{Bounds, point, px, size};

    fn sample_item(text: &str, expire: Option<i64>, done: bool) -> TodoReminderItem {
        TodoReminderItem {
            top: "t".into(),
            doc_id: "d".into(),
            doc_title: "清单".into(),
            block_ref: "#1~aaaa".into(),
            text: text.into(),
            is_todo: true,
            done,
            reminder: expire.map(|e| InlineReminder { expire: e, notify: e, should_notify: true, whole_day: false, repeat: None }),
        }
    }

    #[test]
    fn capsule_summary_picks_earliest_quiet_bookmark_and_receipt() {
        let now = crate::time::local_to_unix(2026, 12, 6, 14, 20) * 1000;
        let overdue = now - 40 * MINUTE_MS;
        let later = now + 40 * MINUTE_MS;

        // Clear docked -> quiet 42px bookmark
        let (tone, _, count, quiet, w) = capsule_summary(&[], DockSide::Right, None, now);
        assert!(tone == PillTone::Clear && count == 0 && quiet && (w - QUIET_BOOKMARK_W).abs() < 0.1);

        // Overdue wins over later upcoming item
        let items = vec![
            sample_item("稍后", Some(later), false),
            sample_item("逾期项", Some(overdue), false),
        ];
        let (tone, _, count, quiet, w) = capsule_summary(&items, DockSide::Left, None, now);
        assert!(tone == PillTone::Overdue && count == 2 && !quiet && w >= 140.);

        // Transient receipt overrides pending summary
        let (tone, label, count, quiet, _) = capsule_summary(&items, DockSide::Right, Some("已记待办 · 18:30"), now);
        assert!(tone == PillTone::Receipt && label == "已记待办 · 18:30" && count == 2 && !quiet);
    }

    #[test]
    fn compute_window_bounds_anchors_flush_to_screen_edges() {
        let area = Bounds { origin: point(px(0.), px(0.)), size: size(px(1920.), px(1040.)) };
        let r = compute_window_bounds(DockSide::Right, false, 116., 120., None, area);
        assert_eq!(f32::from(r.right()), 1920.);
        assert_eq!(f32::from(r.size.width), 116. + GUTTER_X);

        let l = compute_window_bounds(DockSide::Left, false, 142., 120., None, area);
        assert_eq!(f32::from(l.origin.x), 0.);
        assert_eq!(f32::from(l.size.width), 142. + GUTTER_X);

        let exp = compute_window_bounds(DockSide::Right, true, 116., 120., None, area);
        assert_eq!(f32::from(exp.right()), 1920.);
        assert_eq!(f32::from(exp.size.width), CARD_W + GUTTER_X + CARD_EDGE_GAP);
    }
}

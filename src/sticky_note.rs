use crate::capsule_preview::CapsulePreviewView;
use crate::capsule_scheduler::{
    self as scheduler, CapsuleScheduler, CapsuleTarget, DockSide, Effect, Event, PreviewMode,
    PreviewPhase, PreviewSide, RectF, Target, EDGE_STACK_GAP, EDGE_TAB_H, EDGE_TAB_PEEK_W,
    EDGE_TAB_W, EDGE_WIN_H, FLOAT_PILL_H, FLOAT_PILL_W, FLOAT_SHADOW_PAD, FLOAT_STACK_STRIDE,
    PEEK_MS,
};
use crate::design::{MenuItem, MenuSeparator, Popover, alpha, color, shadow};
use crate::on_top::{self, DisplayArea};
use crate::settings::{self, tr};
use crate::category_card::CategoryCardView;
use crate::sticky_card::StickyCardView;
use crate::sticky_content;
use crate::sticky_store::{
    self, CapsuleId, CapsuleKind, CapsuleRecord, CategoryScope, MASTER_CAPSULE_ID, StickyDisplayMode,
};
use fdl_core::tasks::{self, HOUR_MS, MINUTE_MS};
use gpui::{prelude::FluentBuilder, *};
use std::{collections::HashMap, sync::Arc, time::Duration};

#[derive(Default)]
struct Runtime {
    pills: HashMap<CapsuleId, WindowHandle<CapsulePillView>>,
    preview: Option<WindowHandle<CapsulePreviewView>>,
    preview_visible: bool,
    context_menu: Option<WindowHandle<CapsuleContextMenuView>>,
    cards: HashMap<String, WindowHandle<StickyCardView>>,
    category_cards: HashMap<CapsuleId, WindowHandle<CategoryCardView>>,
    scheduler: CapsuleScheduler,
    timer: Option<Task<()>>,
    watchdog: Option<Task<()>>,
    error: Option<String>,
}
impl Global for Runtime {}

impl Runtime {
    fn closed(&mut self, id: WindowId) -> Option<Event> {
        self.cards.retain(|_, handle| window_id(*handle) != id);
        self.category_cards.retain(|_, handle| window_id(*handle) != id);
        if self.context_menu.is_some_and(|h| window_id(h) == id) {
            self.context_menu = None;
            return None;
        }
        let removed_pill = self.pills.iter().find_map(|(cid, h)| (window_id(*h) == id).then(|| cid.clone()));
        if let Some(cid) = removed_pill {
            self.pills.remove(&cid);
            return Some(Event::CapsuleRemoved { capsule_id: Arc::from(cid.as_str()) });
        }
        if self.preview.is_some_and(|h| window_id(h) == id) {
            self.preview = None;
            self.preview_visible = false;
            return Some(Event::EscapePressed);
        }
        None
    }
}

fn init(cx: &mut App) {
    sticky_store::init(cx);
    sticky_content::init(cx);
    if !cx.has_global::<Runtime>() {
        cx.set_global(Runtime::default());
        cx.on_app_quit(|cx| { capture_placements(cx); std::future::ready(()) }).detach();
        cx.on_window_closed(|cx, id| {
            if let Some(ev) = cx.global_mut::<Runtime>().closed(id) {
                cx.defer(move |cx| dispatch(ev, cx));
            }
        }).detach();
    }
}

fn window_id<V: 'static>(handle: WindowHandle<V>) -> WindowId { AnyWindowHandle::from(handle).window_id() }

fn reduce_motion() -> bool { crate::phone::system().reduce_motion }

pub fn is_card_instance(id: &str, instance: WindowId, cx: &App) -> bool {
    cx.try_global::<Runtime>().and_then(|rt| rt.cards.get(id)).is_some_and(|h| window_id(*h) == instance)
}

pub fn is_category_card_instance(cid: &str, instance: WindowId, cx: &App) -> bool {
    cx.try_global::<Runtime>().and_then(|rt| rt.category_cards.get(cid)).is_some_and(|h| window_id(*h) == instance)
}

/// Open or activate the main PawMD window, switch to `View::Todos`, and select `category`.
pub fn open_todos_for_category(category: tasks::TaskCategory, cx: &mut App) {
    let target = cx.windows().into_iter().find_map(|w| w.downcast::<crate::app::Workspace>());
    if let Some(ws) = target {
        let _ = ws.update(cx, |w, window, cx| {
            if !crate::devtools::scripted() { window.activate_window(); }
            w.todos.category = Some(category.clone());
            w.todos.filter = crate::todos_view::TodoFilter::All;
            w.show_view(crate::app::View::Todos, cx);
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
                        w.todos.category = Some(category.clone());
                        w.todos.filter = crate::todos_view::TodoFilter::All;
                        w.show_view(crate::app::View::Todos, cx);
                    });
                }
            });
        }).detach();
    }
}

pub fn append_sticky_line(line: &str, cx: &mut App) -> anyhow::Result<()> {
    let id = sticky_store::ensure_default_sticky_doc(cx)?;
    sticky_store::append_line_to_doc(&id, line, cx)
}

pub fn compact_time_label(expire_ms: i64, whole_day: bool, now_ms: i64) -> (String, bool) {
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

pub fn popup(d: &DisplayArea, rect: RectF, focus: bool) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(d.initial_bounds(rect)), display_id: Some(d.id()),
        window_background: WindowBackgroundAppearance::Transparent, kind: WindowKind::PopUp,
        app_id: Some(crate::APP_ID.into()), window_decorations: Some(WindowDecorations::Client),
        titlebar: None, is_resizable: false, is_minimizable: false, app_owns_titlebar_drag: true, focus,
        ..Default::default()
    }
}

struct DragState {
    start_cursor: (i32, i32),
    start_origin: (i32, i32),
    start_local: Point<Pixels>,
    moved: bool,
}

pub struct CapsulePillView {
    capsule_id: CapsuleId,
    kind: CapsuleKind,
    display: DisplayArea,
    dock: DockSide,
    rect: RectF,
    opacity: u8,
    on_top: bool,
    hovered: bool,
    peek: f32,
    peek_anim: Option<(web_time::Instant, f32, f32)>,
    drag: Option<DragState>,
    settling: Option<Task<()>>,
    receipt: Option<String>,
    receipt_timer: Option<Task<()>>,
    focus: FocusHandle,
}

impl CapsulePillView {
    fn new(rec: &CapsuleRecord, display: DisplayArea, rect: RectF, window: &mut Window, cx: &mut Context<Self>) -> Self {
        on_top::make_sticky_surface(window);
        on_top::set_bounds_on_display(window, &display, rect, cx);
        on_top::set(window, rec.on_top);
        let id = rec.id.clone();
        window.on_window_should_close(cx, move |_, cx| {
            let id = id.clone();
            cx.defer(move |cx| close_capsule(&id, cx));
            false
        });
        Self {
            capsule_id: rec.id.clone(),
            kind: rec.kind.clone(),
            display,
            dock: rec.dock,
            rect,
            opacity: rec.opacity,
            on_top: rec.on_top,
            hovered: false,
            peek: 0.,
            peek_anim: None,
            drag: None,
            settling: None,
            receipt: None,
            receipt_timer: None,
            focus: cx.focus_handle(),
        }
    }

    fn target(&self) -> Target {
        match &self.kind {
            CapsuleKind::Master => Target::Master,
            CapsuleKind::Note { doc_id } => Target::Note(Arc::from(doc_id.as_str())),
            CapsuleKind::Category { scope } => Target::Category(Arc::new(scope.clone())),
        }
    }

    fn capsule_target(&self, window: &Window) -> CapsuleTarget {
        CapsuleTarget {
            capsule_id: Arc::from(self.capsule_id.as_str()),
            target: self.target(),
            pill_instance: window.window_handle().window_id().as_u64(),
        }
    }

    fn sync_record(&mut self, rec: &CapsuleRecord, display: DisplayArea, rect: RectF, window: &mut Window, cx: &mut Context<Self>) {
        let size_changed = self.dock != rec.dock || (self.rect.w - rect.w).abs() > 1. || (self.rect.h - rect.h).abs() > 1.;
        let moved = self.display.id() != display.id() || !self.rect.near(rect);
        self.dock = rec.dock;
        self.opacity = rec.opacity;
        if self.on_top != rec.on_top {
            self.on_top = rec.on_top;
            on_top::set(window, self.on_top);
        }
        self.display = display;
        self.rect = rect;
        if size_changed {
            on_top::set_bounds_on_display(window, &self.display, rect, cx);
        } else if moved {
            on_top::position_on_display(window, &self.display, rect, false, cx);
        }
        cx.notify();
    }

    fn placement(&self) -> (DisplayArea, RectF, PreviewSide) {
        let (rect, side) = scheduler::preview_rect(self.display.area, self.rect, self.dock);
        (DisplayArea::new(self.display.display.clone()), rect, side)
    }

    fn update_peek_target(&mut self, want_peek: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = if want_peek { 1. } else { 0. };
        if reduce_motion() {
            if (self.peek - target).abs() > 0.001 {
                self.peek = target;
                self.peek_anim = None;
                cx.notify();
            }
            return;
        }
        let current_target = self.peek_anim.map_or(self.peek, |(_, _, to)| to);
        if (current_target - target).abs() < 0.001 { return; }
        self.peek_anim = Some((web_time::Instant::now(), self.peek, target));
        self.schedule_peek_frame(window, cx);
    }

    fn schedule_peek_frame(&self, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = entity.update(cx, |v, cx| {
                let Some((started, from, to)) = v.peek_anim else { return };
                let t = (started.elapsed().as_secs_f32() * 1000. / PEEK_MS as f32).clamp(0., 1.);
                let eased = if to > from { scheduler::ease_out_cubic(t) } else { scheduler::ease_in_cubic(t) };
                v.peek = from + (to - from) * eased;
                if t >= 1. {
                    v.peek = to;
                    v.peek_anim = None;
                } else {
                    v.schedule_peek_frame(window, cx);
                }
                cx.notify();
            });
        });
    }

    fn begin_native_settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settling.is_some() { return; }
        cx.defer(|cx| dispatch(Event::DragStarted, cx));
        self.settling = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(20)).await;
                if !on_top::primary_mouse_down() { break; }
            }
            let _ = this.update_in(cx, |v, window, cx| {
                v.settling = None;
                v.finish_drag(window, cx);
            });
        }));
    }

    fn finish_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((d, current)) = on_top::window_anchor_on_display(window, cx) else {
            cx.defer(|cx| dispatch(Event::DragEnded, cx));
            return;
        };
        let (dock, x, y) = scheduler::settle_drag(d.area, current, self.dock);
        let id = self.capsule_id.clone();
        let next = scheduler::pill_rect(d.area, dock, x, y);
        let anchor = d.anchor(next);
        let is_master = id == MASTER_CAPSULE_ID;
        let flipped_edge = dock != self.dock;
        sticky_store::mutate_deferred(cx, |s| {
            if flipped_edge {
                for c in &mut s.capsules { c.dock = dock; }
            }
            if let Some(c) = s.capsule_mut(&id) {
                c.dock = dock;
                c.anchor = Some(anchor.clone());
            }
            if is_master { s.rail_anchor = Some(anchor); }
        });
        if is_master || flipped_edge {
            let mut p = settings::prefs();
            p.sticky_dock = dock.as_pref().into();
            if is_master {
                p.sticky_y = next.y;
                p.sticky_bounds = Some(d.legacy_bounds(next));
            }
            settings::save_deferred(p, cx);
        }
        cx.defer(move |cx| {
            pack_and_sync_all_pills(cx);
            dispatch(Event::DragEnded, cx);
        });
    }

    fn on_left_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.click_count < 1 { return; }
        cx.defer(close_context_menu);
        let start_cursor = on_top::cursor_native_pos().unwrap_or((0, 0));
        let start_origin = on_top::window_native_origin(window).unwrap_or((0, 0));
        self.drag = Some(DragState { start_cursor, start_origin, start_local: ev.position, moved: false });
        cx.stop_propagation();
    }

    fn on_pointer_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            let moved = drag.moved;
            self.drag = None;
            if moved { self.finish_drag(window, cx); }
            return;
        }
        if cfg!(target_os = "windows") {
            if let Some((cx_pos, cy_pos)) = on_top::cursor_native_pos() {
                let dx = cx_pos - drag.start_cursor.0;
                let dy = cy_pos - drag.start_cursor.1;
                if !drag.moved && (dx * dx + dy * dy) >= 25 {
                    drag.moved = true;
                    cx.defer(|cx| dispatch(Event::DragStarted, cx));
                }
                if drag.moved {
                    on_top::set_native_origin(window, drag.start_origin.0 + dx, drag.start_origin.1 + dy);
                }
            }
        } else {
            let dx = f32::from(ev.position.x - drag.start_local.x);
            let dy = f32::from(ev.position.y - drag.start_local.y);
            if !drag.moved && (dx * dx + dy * dy) >= 16. {
                drag.moved = true;
                self.drag = None;
                self.begin_native_settle(window, cx);
                window.start_window_move();
            }
        }
    }

    fn on_left_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        if drag.moved {
            self.finish_drag(window, cx);
        } else {
            let item = self.capsule_target(window);
            cx.defer(move |cx| dispatch(Event::ToggleExplicit { item }, cx));
        }
    }
}

/// Crisp, high-contrast floating surface background and rim border legible over light & dark desktops.
pub fn surface_chrome(opacity_pct: u8) -> (Hsla, Hsla) {
    let dark = crate::theme::dark();
    let raw = f32::from(opacity_pct.clamp(55, 100)) / 100.;
    let op = if raw >= 0.95 { 1.0 } else if raw >= 0.80 { 0.92 + (raw - 0.80) * 0.40 } else { raw };
    let bg = if dark {
        alpha(rgb(0x2D2D2B).into(), op.min(1.))
    } else {
        alpha(rgb(0xFCFCFB).into(), op.min(1.))
    };
    let rim = if dark {
        alpha(rgb(0xF3F2EE).into(), 0.14)
    } else {
        alpha(rgb(0x131313).into(), 0.12)
    };
    (bg, rim)
}

const ACCENT_PALETTE: [(u32, u32, u32); 6] = [
    (0xE5B832, 0xFAF0C8, 0x2A2519),
    (0x5B738C, 0xE6EDF5, 0x1E242B),
    (0xC29B47, 0xF3E7CC, 0x28231A),
    (0x3FB384, 0xDAF3E7, 0x1B2722),
    (0xE26389, 0xFBE4EC, 0x2B1E23),
    (0x8466E8, 0xEDE7FC, 0x221E2D),
];

pub fn sticky_accent(doc_id: &str, dark: bool) -> (Hsla, Hsla) {
    let hash = doc_id.bytes().fold(2166136261u32, |h, b| h.wrapping_mul(16777619) ^ u32::from(b));
    let (bar, light_bg, dark_bg) = ACCENT_PALETTE[(hash as usize) % ACCENT_PALETTE.len()];
    (rgb(bar).into(), rgb(if dark { dark_bg } else { light_bg }).into())
}

pub fn category_accent(scope: &CategoryScope, dark: bool, cx: &App) -> (Hsla, Hsla) {
    let pref = sticky_store::with_state(cx, |s| s.category_pref(scope));
    if let Some(ix) = pref.color_index {
        let (bar, light_bg, dark_bg) = ACCENT_PALETTE[ix % ACCENT_PALETTE.len()];
        return (rgb(bar).into(), rgb(if dark { dark_bg } else { light_bg }).into());
    }
    match &scope.category {
        tasks::TaskCategory::Untagged => (rgb(0x71717A).into(), rgb(if dark { 0x27272A } else { 0xF4F4F5 }).into()),
        tasks::TaskCategory::Tag(k) => sticky_accent(k, dark),
    }
}

pub fn set_category_color(pref_key: &str, color_index: Option<usize>, cx: &mut App) {
    init(cx);
    let key = pref_key.to_string();
    sticky_store::mutate_deferred(cx, |s| {
        let entry = s.category_prefs.entry(key).or_default();
        entry.color_index = color_index;
    });
    refresh_labels(cx);
}

pub fn set_category_write_target(pref_key: &str, target_top: Option<String>, target_doc_id: Option<String>, cx: &mut App) {
    init(cx);
    let key = pref_key.to_string();
    sticky_store::mutate_deferred(cx, |s| {
        let entry = s.category_prefs.entry(key).or_default();
        entry.target_top = target_top;
        entry.target_doc_id = target_doc_id;
    });
    refresh_labels(cx);
}

fn resolve_capsule_placement(rec: &CapsuleRecord, fallback_bounds: Option<[f32; 4]>, default_y: f32, cx: &App) -> Option<(DisplayArea, RectF)> {
    let legacy = if rec.id == MASTER_CAPSULE_ID { fallback_bounds } else { None };
    let d = on_top::resolve_display(cx, rec.anchor.as_ref(), legacy)?;
    let matched = rec.anchor.as_ref().filter(|a| d.anchor(RectF::default()).display_uuid == a.display_uuid);
    let (x, y) = matched.map(|a| (a.x, a.y)).unwrap_or_else(|| legacy.map_or((0., default_y), |b| d.legacy_local(b)));
    let rect = scheduler::pill_rect(d.area, rec.dock, x, y);
    Some((d, rect))
}

/// Ensure all non-hidden capsules have live pill windows and pack edge-docked stacks without overlap.
fn sync_all_capsules(cx: &mut App) -> bool {
    init(cx);
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return false; }
    let p = settings::prefs();
    let global_dock = DockSide::from_pref(&p.sticky_dock);
    sticky_store::mutate_deferred(cx, |s| {
        s.migrate_legacy_capsules(global_dock, p.sticky_y, p.sticky_opacity, p.sticky_on_top);
        if s.capsules.is_empty() {
            s.ensure_master_capsule(global_dock, p.sticky_opacity, p.sticky_on_top, s.rail_anchor.clone());
        }
        for c in &mut s.capsules {
            if c.dock != global_dock { c.dock = global_dock; }
        }
    });
    let state_snap = sticky_store::state(cx);
    let records = state_snap.capsules.clone();
    let is_shown = |c: &CapsuleRecord| state_snap.capsule_visible(c);
    // Close windows for removed, hidden, or folded capsules
    let live_ids: std::collections::HashSet<&str> = records.iter().filter(|c| is_shown(c)).map(|c| c.id.as_str()).collect();
    let stale: Vec<CapsuleId> = cx.global::<Runtime>().pills.keys().filter(|id| !live_ids.contains(id.as_str())).cloned().collect();
    for id in stale {
        if let Some(h) = cx.global_mut::<Runtime>().pills.remove(&id) {
            let _ = h.update(cx, |_, w, _| w.remove_window());
        }
        dispatch(Event::CapsuleRemoved { capsule_id: Arc::from(id.as_str()) }, cx);
    }

    // Resolve displays and compute packed edge positions per (DisplayId, DockSide)
    let mut placements: HashMap<CapsuleId, (DisplayArea, RectF)> = HashMap::new();
    let mut edge_groups: HashMap<(DisplayId, u8), Vec<(String, f32)>> = HashMap::new();
    for rec in records.iter().filter(|c| is_shown(c)) {
        if let Some((d, rect)) = resolve_capsule_placement(rec, p.sticky_bounds, p.sticky_y, cx) {
            if rec.dock != DockSide::Float {
                let side_key = u8::from(rec.dock == DockSide::Right);
                edge_groups.entry((d.id(), side_key)).or_default().push((rec.id.clone(), rect.y));
            }
            placements.insert(rec.id.clone(), (d, rect));
        }
    }
    for ((display_id, _), mut items) in edge_groups {
        if items.len() <= 1 { continue; }
        if let Some(d) = on_top::display_by_id(display_id, cx) {
            scheduler::pack_edge_capsules(d.area, &mut items, EDGE_WIN_H, EDGE_STACK_GAP);
            for (cid, packed_y) in items {
                if let Some((_, rect)) = placements.get_mut(&cid) {
                    rect.y = packed_y;
                }
            }
        }
    }

    let mut any_open = false;
    let mut prewarm_docs = Vec::new();
    for rec in &records {
        if !is_shown(rec) { continue; }
        if let Some(doc_id) = rec.doc_id() { prewarm_docs.push(doc_id.to_string()); }
        let Some((d, rect)) = placements.remove(&rec.id) else { continue };
        if let Some(h) = cx.global::<Runtime>().pills.get(&rec.id).copied() {
            let d_clone = DisplayArea::new(d.display.clone());
            if h.update(cx, |v, w, cx| v.sync_record(rec, d_clone, rect, w, cx)).is_ok() {
                any_open = true;
                continue;
            }
            cx.global_mut::<Runtime>().pills.remove(&rec.id);
        }
        let rec_clone = rec.clone();
        match cx.open_window(popup(&d, rect, false), |w, cx| cx.new(|cx| CapsulePillView::new(&rec_clone, d, rect, w, cx))) {
            Ok(h) => {
                cx.global_mut::<Runtime>().pills.insert(rec.id.clone(), h);
                any_open = true;
            }
            Err(e) => report_error(&e.to_string(), cx),
        }
    }
    if !prewarm_docs.is_empty() { sticky_content::prewarm(prewarm_docs, cx); }

    // If preview is currently showing, keep it anchored next to its owner capsule
    if let PreviewPhase::Showing { item, mode } = cx.global::<Runtime>().scheduler.preview.clone() {
        show_preview(item, mode, false, cx);
    }
    any_open
}

fn pack_and_sync_all_pills(cx: &mut App) {
    sync_all_capsules(cx);
    notify_workspace_views(cx);
}

fn ensure_master_visible(cx: &mut App) -> bool {
    init(cx);
    let p = settings::prefs();
    sticky_store::mutate_deferred(cx, |s| {
        s.capsules_hidden = false;
        let master = s.ensure_master_capsule(DockSide::from_pref(&p.sticky_dock), p.sticky_opacity, p.sticky_on_top, s.rail_anchor.clone());
        master.hidden = false;
    });
    sync_all_capsules(cx)
}

pub fn toggle(cx: &mut App) {
    init(cx);
    if rail_visible(cx) {
        hide_all_capsules(cx);
    } else {
        let p = settings::prefs();
        let global_dock = DockSide::from_pref(&p.sticky_dock);
        sticky_store::mutate_deferred(cx, |s| {
            s.capsules_hidden = false;
            s.migrate_legacy_capsules(global_dock, p.sticky_y, p.sticky_opacity, p.sticky_on_top);
            if s.capsules.is_empty() {
                s.ensure_master_capsule(global_dock, p.sticky_opacity, p.sticky_on_top, s.rail_anchor.clone());
            }
            if !s.capsules.iter().any(|c| s.capsule_visible(c)) {
                let master = s.ensure_master_capsule(global_dock, p.sticky_opacity, p.sticky_on_top, s.rail_anchor.clone());
                master.hidden = false;
            }
        });
        if sync_all_capsules(cx) { notify_workspace_views(cx); }
    }
}

pub fn hide_all_capsules(cx: &mut App) {
    close_context_menu(cx);
    dispatch(Event::AllHidden, cx);
    let handles: Vec<_> = cx.global_mut::<Runtime>().pills.drain().map(|(_, h)| h).collect();
    for h in handles {
        let _ = h.update(cx, |_, w, _| w.remove_window());
    }
    sticky_store::mutate_deferred(cx, |s| {
        s.capsules_hidden = true;
    });
    notify_workspace_views(cx);
}

pub fn close_capsule(capsule_id: &str, cx: &mut App) {
    init(cx);
    if capsule_id == MASTER_CAPSULE_ID {
        sticky_store::mutate_deferred(cx, |s| {
            if let Some(c) = s.capsule_mut(MASTER_CAPSULE_ID) { c.hidden = true; }
        });
    } else {
        let doc_id = sticky_store::with_state(cx, |s| s.capsule(capsule_id).and_then(|c| c.doc_id().map(str::to_string)));
        sticky_store::mutate_deferred(cx, |s| {
            s.remove_capsule(capsule_id);
            if let Some(did) = doc_id.as_deref()
                && s.get_pinned(did).is_some_and(|p| p.mode == StickyDisplayMode::Docked)
            {
                s.unpin(did);
            }
        });
    }
    if let Some(h) = cx.global_mut::<Runtime>().pills.remove(capsule_id) {
        let _ = h.update(cx, |_, w, _| w.remove_window());
    }
    dispatch(Event::CapsuleRemoved { capsule_id: Arc::from(capsule_id) }, cx);
    pack_and_sync_all_pills(cx);
}

pub fn set_capsule_hidden(capsule_id: &str, hidden: bool, cx: &mut App) {
    init(cx);
    let cid = capsule_id.to_string();
    let kind = sticky_store::with_state(cx, |s| s.capsule(&cid).map(|c| c.kind.clone()));
    let is_secondary = capsule_id != MASTER_CAPSULE_ID;
    sticky_store::mutate_deferred(cx, |s| {
        if let Some(c) = s.capsule_mut(&cid) {
            c.hidden = hidden;
            let k = c.kind.clone();
            if !hidden {
                s.capsules_hidden = false;
                match k {
                    CapsuleKind::Note { .. } => s.note_capsules_folded = false,
                    CapsuleKind::Category { .. } => s.category_capsules_folded = false,
                    CapsuleKind::Master => {}
                }
            }
        }
    });
    if hidden {
        if let Some(h) = cx.global_mut::<Runtime>().pills.remove(capsule_id) {
            let _ = h.update(cx, |_, w, _| w.remove_window());
        }
        dispatch(Event::CapsuleRemoved { capsule_id: Arc::from(capsule_id) }, cx);
        if is_secondary && kind.is_some() { show_receipt(tr("已隐藏胶囊", "Capsule hidden").into(), cx); }
    }
    pack_and_sync_all_pills(cx);
}

pub fn note_capsules_folded(cx: &App) -> bool {
    sticky_store::with_state(cx, |s| s.note_capsules_folded)
}

pub fn category_capsules_folded(cx: &App) -> bool {
    sticky_store::with_state(cx, |s| s.category_capsules_folded)
}

pub fn set_category_capsules_folded(folded: bool, cx: &mut App) {
    init(cx);
    let changed = sticky_store::mutate_deferred(cx, |s| {
        if s.category_capsules_folded == folded { return false; }
        s.category_capsules_folded = folded;
        if !folded { s.capsules_hidden = false; }
        true
    });
    if !changed { return; }
    pack_and_sync_all_pills(cx);
    show_receipt(
        if folded { tr("已折叠分类胶囊", "Folded category capsules") } else { tr("已展开分类胶囊", "Unfolded category capsules") }.into(),
        cx,
    );
}

pub fn toggle_category_capsules_folded(cx: &mut App) {
    let folded = category_capsules_folded(cx);
    set_category_capsules_folded(!folded, cx);
}

pub fn set_note_capsules_folded(folded: bool, cx: &mut App) {
    init(cx);
    let changed = sticky_store::mutate_deferred(cx, |s| {
        if s.note_capsules_folded == folded { return false; }
        s.note_capsules_folded = folded;
        if !folded { s.capsules_hidden = false; }
        true
    });
    if !changed { return; }
    pack_and_sync_all_pills(cx);
    show_receipt(
        if folded { tr("已折叠便签胶囊", "Folded note capsules") } else { tr("已展开便签胶囊", "Unfolded note capsules") }.into(),
        cx,
    );
}

pub fn toggle_note_capsules_folded(cx: &mut App) {
    let folded = note_capsules_folded(cx);
    set_note_capsules_folded(!folded, cx);
}

pub fn show_all_note_capsules(cx: &mut App) {
    init(cx);
    sticky_store::mutate_deferred(cx, |s| {
        s.capsules_hidden = false;
        s.note_capsules_folded = false;
        s.category_capsules_folded = false;
        for c in &mut s.capsules {
            if !matches!(c.kind, CapsuleKind::Master) { c.hidden = false; }
        }
    });
    pack_and_sync_all_pills(cx);
    show_receipt(tr("已恢复全部胶囊", "Restored all capsules").into(), cx);
}

pub fn toggle_edge_float_mode(cx: &mut App) {
    init(cx);
    let cur = DockSide::from_pref(&settings::prefs().sticky_dock);
    let next = if cur == DockSide::Float {
        // Snap back to the edge nearest to Master capsule (defaults to Right).
        cx.try_global::<Runtime>()
            .and_then(|rt| rt.pills.get(MASTER_CAPSULE_ID).copied())
            .and_then(|h| h.read(cx).ok().map(|v| {
                if v.rect.x + v.rect.w / 2. < v.display.area.width / 2. { DockSide::Left } else { DockSide::Right }
            }))
            .unwrap_or(DockSide::Right)
    } else {
        DockSide::Float
    };
    set_capsule_dock(next, cx);
}

pub fn open_overview(menu: bool, cx: &mut App) {
    open_capsule_preview(MASTER_CAPSULE_ID, menu, true, cx);
}

pub fn open_capsule_preview(capsule_id: &str, menu: bool, focus: bool, cx: &mut App) {
    open_capsule_preview_mode(capsule_id, menu, focus, false, cx);
}

fn open_capsule_preview_mode(capsule_id: &str, menu: bool, focus: bool, pinned: bool, cx: &mut App) {
    if capsule_id == MASTER_CAPSULE_ID {
        if !ensure_master_visible(cx) { return; }
    } else {
        sticky_store::mutate_deferred(cx, |s| {
            s.capsules_hidden = false;
            if let Some(c) = s.capsule_mut(capsule_id) { c.hidden = false; }
            s.note_capsules_folded = false;
        });
        if !cx.global::<Runtime>().pills.contains_key(capsule_id) && !sync_all_capsules(cx) {
            return;
        }
    }
    let Some(h) = cx.global::<Runtime>().pills.get(capsule_id).copied() else { return };
    let Ok(item) = h.update(cx, |v, w, _| v.capsule_target(w)) else { return };
    dispatch(Event::OpenExplicit { item, pinned }, cx);
    if let Some(preview) = cx.global::<Runtime>().preview {
        let _ = preview.update(cx, |v, w, cx| {
            if menu { v.open_menu(cx); }
            if focus {
                if !crate::devtools::scripted() { w.activate_window(); }
                v.focus(w, cx);
            }
        });
    }
}

/// Create a brand-new Markdown note inside `便签/` and spawn its own independent Note Capsule
/// tightly stacked below `near_capsule_id` (or Master), opening its preview for typing.
pub fn create_new_note_capsule(near_capsule_id: Option<&str>, cx: &mut App) {
    init(cx);
    match sticky_store::create_sticky_note(None, None, cx) {
        Ok(doc_id) => {
            add_note_capsule(&doc_id, near_capsule_id, true, cx);
        }
        Err(e) => report_error(&e.to_string(), cx),
    }
}

/// Pin a task category as its own independent desktop Category Capsule.
/// Does NOT modify library sticky collection membership or create category-specific files.
pub fn add_category_capsule(scope: CategoryScope, near_capsule_id: Option<&str>, open_now: bool, cx: &mut App) {
    init(cx);
    let p = settings::prefs();
    let global_dock = DockSide::from_pref(&p.sticky_dock);
    let ref_id = near_capsule_id.unwrap_or(MASTER_CAPSULE_ID);
    let anchor = {
        let rt = cx.global::<Runtime>();
        rt.pills.get(ref_id).copied()
            .and_then(|h| h.read(cx).ok().map(|v| {
                let d_id = v.display.id();
                let stride = if global_dock == DockSide::Float { FLOAT_STACK_STRIDE } else { EDGE_WIN_H + EDGE_STACK_GAP };
                let mut bottom_y = v.rect.y;
                for ph in rt.pills.values() {
                    if let Ok(pv) = ph.read(cx)
                        && pv.display.id() == d_id
                        && pv.dock == global_dock
                        && (global_dock != DockSide::Float || (pv.rect.x - v.rect.x).abs() < 40.)
                    {
                        bottom_y = bottom_y.max(pv.rect.y);
                    }
                }
                let limit_h = if global_dock == DockSide::Float { FLOAT_PILL_H + FLOAT_SHADOW_PAD * 2. } else { EDGE_WIN_H };
                let next_y = (bottom_y + stride).min((v.display.area.height - limit_h).max(0.));
                let next_x = if global_dock == DockSide::Float { v.rect.x } else { 0. };
                v.display.anchor(RectF { x: next_x, y: next_y, w: v.rect.w, h: v.rect.h })
            }))
    };

    let cid = sticky_store::category_capsule_id(&scope);
    sticky_store::mutate_deferred(cx, |s| {
        s.capsules_hidden = false;
        s.category_capsules_folded = false;
        s.ensure_master_capsule(global_dock, p.sticky_opacity, p.sticky_on_top, s.rail_anchor.clone());
        s.upsert_category_capsule(scope, global_dock, anchor, p.sticky_opacity, p.sticky_on_top);
    });
    sync_all_capsules(cx);
    notify_workspace_views(cx);
    if open_now {
        open_capsule_preview(&cid, false, true, cx);
    }
}

/// Attach an existing sticky document as its own independent desktop Note Capsule.
pub fn add_note_capsule(doc_id: &str, near_capsule_id: Option<&str>, open_now: bool, cx: &mut App) {
    init(cx);
    if let Err(e) = sticky_store::set_collection(&[doc_id], true, cx) {
        report_error(&e.to_string(), cx);
        return;
    }
    let p = settings::prefs();
    let global_dock = DockSide::from_pref(&p.sticky_dock);
    let ref_id = near_capsule_id.unwrap_or(MASTER_CAPSULE_ID);
    let anchor = {
        let rt = cx.global::<Runtime>();
        rt.pills.get(ref_id).copied()
            .and_then(|h| h.read(cx).ok().map(|v| {
                let d_id = v.display.id();
                let stride = if global_dock == DockSide::Float { FLOAT_STACK_STRIDE } else { EDGE_WIN_H + EDGE_STACK_GAP };
                // Stack tightly below the lowest existing pill in the same edge/column cluster.
                let mut bottom_y = v.rect.y;
                for ph in rt.pills.values() {
                    if let Ok(pv) = ph.read(cx)
                        && pv.display.id() == d_id
                        && pv.dock == global_dock
                        && (global_dock != DockSide::Float || (pv.rect.x - v.rect.x).abs() < 40.)
                    {
                        bottom_y = bottom_y.max(pv.rect.y);
                    }
                }
                let limit_h = if global_dock == DockSide::Float { FLOAT_PILL_H + FLOAT_SHADOW_PAD * 2. } else { EDGE_WIN_H };
                let next_y = (bottom_y + stride).min((v.display.area.height - limit_h).max(0.));
                let next_x = if global_dock == DockSide::Float { v.rect.x } else { 0. };
                v.display.anchor(RectF { x: next_x, y: next_y, w: v.rect.w, h: v.rect.h })
            }))
    };

    let cid = sticky_store::note_capsule_id(doc_id);
    sticky_store::mutate_deferred(cx, |s| {
        s.capsules_hidden = false;
        s.note_capsules_folded = false;
        if !s.is_pinned(doc_id) {
            s.pin(doc_id.to_string(), p.sticky_opacity, p.sticky_on_top).mode = StickyDisplayMode::Docked;
        }
        s.upsert_note_capsule(doc_id.to_string(), global_dock, anchor, p.sticky_opacity, p.sticky_on_top);
    });
    sticky_content::ensure(doc_id, cx);
    sync_all_capsules(cx);
    notify_workspace_views(cx);
    if open_now {
        open_capsule_preview(&cid, false, true, cx);
    }
}

pub fn capsule_display_id(capsule_id: &str, cx: &App) -> Option<DisplayId> {
    let h = cx.try_global::<Runtime>()?.pills.get(capsule_id)?;
    h.read(cx).ok().map(|v| v.display.id())
}

pub fn capsule_record(capsule_id: &str, cx: &App) -> Option<CapsuleRecord> {
    sticky_store::with_state(cx, |s| s.capsule(capsule_id).cloned())
}

pub fn set_capsule_dock(dock: DockSide, cx: &mut App) {
    let display = capsule_display_id(MASTER_CAPSULE_ID, cx)
        .and_then(|id| on_top::display_by_id(id, cx))
        .or_else(|| on_top::active_or_cursor_display(cx));
    let mut p = settings::prefs();
    p.sticky_dock = dock.as_pref().into();
    settings::save_deferred(p, cx);
    sticky_store::mutate_deferred(cx, |s| {
        let mut float_idx = 0usize;
        for c in &mut s.capsules {
            c.dock = dock;
            if dock == DockSide::Float
                && let Some(ref d) = display
            {
                let needs_float_pos = c.anchor.as_ref().is_none_or(|a| a.x <= 4. || a.x >= d.area.width - scheduler::EDGE_WIN_W - 4.);
                if needs_float_pos {
                    let fx = (d.area.width - FLOAT_PILL_W - 26.).max(16.);
                    let fy = (80. + float_idx as f32 * FLOAT_STACK_STRIDE)
                        .min((d.area.height - FLOAT_PILL_H - FLOAT_SHADOW_PAD * 2.).max(0.));
                    let rect = scheduler::pill_rect(d.area, DockSide::Float, fx, fy);
                    c.anchor = Some(d.anchor(rect));
                    float_idx += 1;
                }
            }
        }
    });
    pack_and_sync_all_pills(cx);
}

pub fn set_capsule_opacity(capsule_id: &str, opacity: u8, cx: &mut App) {
    let id = capsule_id.to_string();
    sticky_store::mutate_deferred(cx, |s| {
        if let Some(c) = s.capsule_mut(&id) { c.opacity = opacity.clamp(55, 100); }
    });
    if capsule_id == MASTER_CAPSULE_ID {
        let mut p = settings::prefs();
        p.sticky_opacity = opacity.clamp(55, 100);
        settings::save_deferred(p, cx);
    }
    pack_and_sync_all_pills(cx);
    invalidate_preview(cx);
}

pub fn set_capsule_on_top(capsule_id: &str, on_top: bool, cx: &mut App) {
    let id = capsule_id.to_string();
    sticky_store::mutate_deferred(cx, |s| {
        if let Some(c) = s.capsule_mut(&id) { c.on_top = on_top; }
    });
    if capsule_id == MASTER_CAPSULE_ID {
        let mut p = settings::prefs();
        p.sticky_on_top = on_top;
        settings::save_deferred(p, cx);
    }
    pack_and_sync_all_pills(cx);
    if let Some(h) = cx.try_global::<Runtime>().and_then(|r| r.preview) {
        let _ = h.update(cx, |_, w, _| on_top::set(w, on_top));
    }
}

pub fn move_capsule_to_display(capsule_id: &str, display_id: DisplayId, cx: &mut App) {
    let Some(d) = on_top::display_by_id(display_id, cx) else { return };
    let id = capsule_id.to_string();
    sticky_store::mutate_deferred(cx, |s| {
        if let Some(c) = s.capsule_mut(&id) {
            let cur_y = c.anchor.as_ref().map_or(120., |a| a.y);
            let cur_x = c.anchor.as_ref().map_or(80., |a| a.x);
            let rect = scheduler::pill_rect(d.area, c.dock, cur_x, cur_y);
            c.anchor = Some(d.anchor(rect));
        }
    });
    pack_and_sync_all_pills(cx);
}

pub fn preview_event(instance: WindowId, event: Event, cx: &mut App) {
    if cx.try_global::<Runtime>().and_then(|r| r.preview).is_some_and(|h| window_id(h) == instance) {
        dispatch(event, cx);
    }
}

pub fn dispatch(event: Event, cx: &mut App) {
    init(cx);
    let effects = scheduler::reduce(&mut cx.global_mut::<Runtime>().scheduler, event);
    for effect in effects {
        match effect {
            Effect::ShowOrRetarget { item, mode, animate_in } => {
                if !show_preview(item, mode, animate_in, cx) { dispatch(Event::EscapePressed, cx); }
            }
            Effect::BeginRetract { ticket } => {
                if let Some(h) = cx.global::<Runtime>().preview {
                    if h.update(cx, |v, w, cx| v.begin_retract(ticket, w, cx)).is_err() {
                        hide_preview_window(cx);
                    }
                } else {
                    dispatch(Event::RetractFinished { ticket }, cx);
                }
            }
            Effect::HidePreviewNow => hide_preview_window(cx),
            Effect::ArmTimer { ticket, delay_ms } => {
                let task = cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_millis(delay_ms)).await;
                    cx.update(|cx| dispatch(Event::TimerFired { ticket }, cx));
                });
                cx.global_mut::<Runtime>().timer = Some(task);
            }
            Effect::CancelTimer => { cx.global_mut::<Runtime>().timer = None; }
            Effect::InvalidatePill(cid) => {
                if let Some(h) = cx.global::<Runtime>().pills.get(cid.as_ref()).copied() {
                    let _ = h.update(cx, |_, _, cx| cx.notify());
                }
            }
            Effect::InvalidatePreview => invalidate_preview(cx),
        }
    }
}

fn hide_preview_window(cx: &mut App) {
    let rt = cx.global_mut::<Runtime>();
    rt.preview_visible = false;
    rt.watchdog = None;
    if let Some(h) = rt.preview {
        let _ = h.update(cx, |v, w, _| {
            v.on_hidden();
            on_top::set_window_visible(w, false);
        });
    }
}

fn ensure_watchdog(cx: &mut App) {
    if !cfg!(target_os = "windows") || crate::devtools::scripted() { return; }
    if cx.global::<Runtime>().watchdog.is_some() { return; }
    let task = cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(140)).await;
            let keep_going = cx.update(|cx| {
                let Some(rt) = cx.try_global::<Runtime>() else { return false };
                if !rt.preview_visible { return false; }
                if rt.scheduler.preview.is_held() || rt.scheduler.dragging { return true; }
                let Some((cx_pos, cy_pos)) = on_top::cursor_native_pos() else { return true };
                let preview_h = rt.preview;
                let pills: Vec<_> = rt.pills.values().copied().collect();
                let inside = |rect: (i32, i32, i32, i32)| {
                    cx_pos >= rect.0 - 10 && cx_pos <= rect.2 + 10 && cy_pos >= rect.1 - 10 && cy_pos <= rect.3 + 10
                };
                let over_preview = preview_h.and_then(|h| h.update(cx, |_, w, _| on_top::window_native_rect(w)).ok().flatten())
                    .is_some_and(inside);
                if over_preview { return true; }
                let over_any_pill = pills.into_iter().any(|h| {
                    h.update(cx, |_, w, _| on_top::window_native_rect(w)).ok().flatten().is_some_and(inside)
                });
                if over_any_pill { return true; }
                let clicked_outside = on_top::primary_mouse_down();
                dispatch(Event::PointerOutside { clicked_outside }, cx);
                cx.try_global::<Runtime>().is_some_and(|r| r.preview_visible)
            });
            if !keep_going { break; }
        }
        cx.update(|cx| {
            if cx.has_global::<Runtime>() { cx.global_mut::<Runtime>().watchdog = None; }
        });
    });
    cx.global_mut::<Runtime>().watchdog = Some(task);
}

fn show_preview(item: CapsuleTarget, mode: PreviewMode, animate_in: bool, cx: &mut App) -> bool {
    if cx.global::<Runtime>().context_menu.is_some() { return false; }
    if let Target::Note(id) = &item.target { sticky_content::ensure(id, cx); }
    let Some(pill) = cx.global::<Runtime>().pills.get(item.capsule_id.as_ref()).copied() else { return false };
    let Ok((d, rect, side)) = pill.update(cx, |v, _, _| v.placement()) else { return false };
    if rect.w < 1. || rect.h < 1. { return false; }
    let held = mode.is_pinned();
    let (opacity, on_top_flag) = sticky_store::with_state(cx, |s| {
        s.capsule(item.capsule_id.as_ref()).map_or((settings::prefs().sticky_opacity, settings::prefs().sticky_on_top), |c| (c.opacity, c.on_top))
    });
    if let Some(h) = cx.global::<Runtime>().preview {
        let was_visible = cx.global::<Runtime>().preview_visible;
        let ok = h.update(cx, |v, w, cx| {
            v.retarget(item.capsule_id.to_string(), item.target.clone(), held, opacity, side, animate_in || !was_visible, &d, rect, w, cx);
            on_top::set(w, on_top_flag);
        }).is_ok();
        if ok {
            cx.global_mut::<Runtime>().preview_visible = true;
            ensure_watchdog(cx);
            return true;
        }
        cx.global_mut::<Runtime>().preview = None;
        cx.global_mut::<Runtime>().preview_visible = false;
    }
    let cid = item.capsule_id.to_string();
    match cx.open_window(popup(&d, rect, false), |w, cx| {
        cx.new(|cx| CapsulePreviewView::new(cid, item.target, held, opacity, on_top_flag, side, &d, rect, w, cx))
    }) {
        Ok(h) => {
            let rt = cx.global_mut::<Runtime>();
            rt.preview = Some(h);
            rt.preview_visible = true;
            rt.scheduler.preview_instance = window_id(h).as_u64();
            ensure_watchdog(cx);
            true
        }
        Err(e) => { report_error(&e.to_string(), cx); false }
    }
}

pub fn invalidate_preview(cx: &mut App) {
    if let Some(rt) = cx.try_global::<Runtime>() && rt.preview_visible && let Some(h) = rt.preview {
        let held = rt.scheduler.preview.is_held();
        let _ = h.update(cx, |v, w, cx| v.invalidate(held, w, cx));
    }
}

pub fn show_receipt(text: String, cx: &mut App) -> bool {
    if let Some(h) = cx.try_global::<Runtime>().and_then(|r| r.pills.get(MASTER_CAPSULE_ID).copied()) {
        return h.update(cx, |v, _, cx| {
            v.receipt = Some(text);
            v.receipt_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(2600)).await;
                let _ = this.update(cx, |v, cx| { v.receipt = None; cx.notify(); });
            }));
            cx.notify();
        }).is_ok();
    }
    false
}

pub fn refresh_pill_for_doc(doc_id: &str, cx: &mut App) {
    let cid = sticky_store::note_capsule_id(doc_id);
    let handles: Vec<_> = cx.try_global::<Runtime>().map_or_else(Vec::new, |rt| {
        rt.pills.iter()
            .filter(|(id, _)| id.as_str() == cid || id.as_str() == MASTER_CAPSULE_ID || id.starts_with("cat:"))
            .map(|(_, h)| *h)
            .collect()
    });
    for h in handles { let _ = h.update(cx, |_, _, cx| cx.notify()); }
}

pub fn refresh_labels(cx: &mut App) {
    if let Some(rt) = cx.try_global::<Runtime>() {
        let pills: Vec<_> = rt.pills.values().copied().collect();
        let cards: Vec<_> = rt.cards.values().copied().collect();
        let cat_cards: Vec<_> = rt.category_cards.values().copied().collect();
        for h in pills { let _ = h.update(cx, |_, _, cx| cx.notify()); }
        for h in cards { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
        for h in cat_cards { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
        invalidate_preview(cx);
    }
}

pub fn refresh_doc(id: &str, cx: &mut App) {
    sticky_content::refresh_doc(id, cx);
    let id = id.to_string();
    cx.defer(move |cx| {
        if let Some((card_h, cat_cards)) = cx.try_global::<Runtime>().map(|rt| {
            (rt.cards.get(&id).copied(), rt.category_cards.values().copied().collect::<Vec<_>>())
        }) {
            if let Some(h) = card_h { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
            for h in cat_cards { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
            refresh_pill_for_doc(&id, cx);
            invalidate_preview(cx);
        }
    });
}

pub fn refresh(cx: &mut App) {
    let p = settings::prefs();
    let global_dock = DockSide::from_pref(&p.sticky_dock);
    sticky_store::mutate_deferred(cx, |s| {
        for c in &mut s.capsules { c.dock = global_dock; }
        if let Some(m) = s.capsule_mut(MASTER_CAPSULE_ID) {
            m.opacity = p.sticky_opacity;
            m.on_top = p.sticky_on_top;
        }
    });
    if rail_visible(cx) { sync_all_capsules(cx); }
    if let Some(rt) = cx.try_global::<Runtime>() {
        let cards: Vec<_> = rt.cards.values().copied().collect();
        let cat_cards: Vec<_> = rt.category_cards.values().copied().collect();
        let preview = rt.preview;
        for h in cards { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
        for h in cat_cards { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
        if let Some(h) = preview { let _ = h.update(cx, |_, w, _| on_top::set(w, p.sticky_on_top)); }
    }
    invalidate_preview(cx);
}

pub fn on_library_listed(cx: &mut App) {
    init(cx);
    if let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() {
        if store.loading() { return; }
        if let Err(e) = sticky_store::migrate_membership(cx) {
            report_error(&e.to_string(), cx);
            return;
        }
        let entries = store.listed_rows();
        let index = sticky_store::StickyIndex::new(&entries);
        let excluded: std::collections::HashSet<_> = sticky_store::with_state(cx, |s| entries.iter()
            .filter(|e| s.migrated_libraries.contains(&e.top) && !index.members.contains_key(&e.id))
            .map(|e| e.id.as_str()).collect());
        let ids: Vec<String> = sticky_store::with_state(cx, |s| {
            let mut all: Vec<String> = s.pinned.iter().map(|p| p.doc_id.clone()).collect();
            for c in &s.capsules {
                if let Some(did) = c.doc_id() && !all.iter().any(|x| x == did) { all.push(did.to_string()); }
            }
            all
        });
        use fdl_core::vfs::PathExt;
        let missing = store.listed(|groups| {
            let listed: std::collections::HashSet<_> = groups.iter().flat_map(|(_, rows)| rows).map(|e| e.id.as_str()).collect();
            ids.iter().filter(|id| !listed.contains(id.as_str())).collect::<Vec<_>>()
        });
        let mut deleted = std::collections::HashSet::new();
        store.each(|s| {
            if !s.top_dir().join(crate::store::INTERNAL).join("format.json").fs_is_file() { return; }
            for id in &missing {
                if s.confirmed_deleted(id) { deleted.insert(id.as_str()); }
            }
        });
        for id in sticky_store::mutate(cx, |s| s.reconcile(true, |id| deleted.contains(id) || excluded.contains(id))) {
            remove_runtime_pin(&id, cx);
        }
    }
    sticky_content::listing_changed(cx);
    restore_cards(cx);
    for h in cx.global::<Runtime>().cards.values().copied().collect::<Vec<_>>() {
        let _ = h.update(cx, |v, _, cx| v.invalidate(cx));
    }
    for h in cx.global::<Runtime>().category_cards.values().copied().collect::<Vec<_>>() {
        let _ = h.update(cx, |v, _, cx| v.invalidate(cx));
    }
    if rail_visible(cx) { sync_all_capsules(cx); }
    queue_changed(cx);
}

pub fn maybe_auto_open(cx: &mut App) {
    init(cx);
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return; }
    let p = settings::prefs();
    let has_visible_caps = sticky_store::with_state(cx, |s| {
        !s.capsules_hidden && (s.capsules.iter().any(|c| !c.hidden) || !s.pinned.is_empty() || !s.pinned_categories.is_empty())
    });
    if (p.sticky_auto_open || has_visible_caps) && sync_all_capsules(cx)
        && p.sticky_auto_open && p.sticky_pinned && !p.sticky_collapsed
    {
        open_capsule_preview_mode(MASTER_CAPSULE_ID, false, false, true, cx);
    }
}

pub fn is_pinned_to_desktop(id: &str, cx: &App) -> bool {
    sticky_store::with_state(cx, |s| s.is_pinned(id) || s.has_visible_note_capsule(id))
}
pub fn has_note_capsule(id: &str, cx: &App) -> bool {
    sticky_store::with_state(cx, |s| s.has_visible_note_capsule(id))
}
pub fn desktop_stickies_hidden(cx: &App) -> bool { sticky_store::with_state(cx, |s| s.desktop_hidden) }
pub fn rail_visible(cx: &App) -> bool { cx.try_global::<Runtime>().is_some_and(|r| !r.pills.is_empty()) }

fn report_error(error: &str, cx: &mut App) {
    log::error!("desktop stickies: {error}");
    cx.global_mut::<Runtime>().error = Some(settings::diagnostic(error));
    if let Some(h) = cx.global::<Runtime>().pills.get(MASTER_CAPSULE_ID).copied() { let _ = h.update(cx, |_, _, cx| cx.notify()); }
    invalidate_preview(cx);
}

pub fn error(cx: &App) -> Option<String> { cx.try_global::<Runtime>().and_then(|r| r.error.clone()) }

fn open_card(id: &str, focus: bool, cx: &mut App) -> bool {
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return true; }
    if let Some(handle) = cx.global::<Runtime>().cards.get(id).copied() {
        if handle.update(cx, |_, w, _| if focus { w.activate_window(); }).is_ok() {
            if focus { cx.activate(true); }
            return true;
        }
        cx.global_mut::<Runtime>().cards.remove(id);
    }
    let Some(pin) = sticky_store::with_state(cx, |s| s.get_pinned(id).cloned()) else { return false };
    let d = if pin.anchor.is_some() || pin.bounds.is_some() {
        on_top::resolve_display(cx, pin.anchor.as_ref(), pin.bounds)
    } else {
        capsule_display_id(&sticky_store::note_capsule_id(id), cx)
            .or_else(|| capsule_display_id(MASTER_CAPSULE_ID, cx))
            .and_then(|id| on_top::display_by_id(id, cx))
            .or_else(|| on_top::active_or_cursor_display(cx))
            .or_else(|| on_top::resolve_display(cx, None, None))
    };
    let Some(d) = d else {
        report_error(tr("无法打开桌面便签", "Could not open desktop card"), cx);
        return false;
    };
    let area = Bounds::new(point(px(0.), px(0.)), size(px(d.area.width), px(d.area.height)));
    let [x, y, w, h] = if let Some(b) = pin.bounds {
        let (x, y) = pin.anchor.filter(|a| d.anchor(RectF::default()).display_uuid == a.display_uuid)
            .map(|a| (a.x, a.y)).unwrap_or_else(|| d.legacy_local(b));
        sticky_store::clamp_card_bounds([x, y, b[2], b[3]], area)
    } else {
        sticky_store::with_state(cx, |s| sticky_store::next_cascade_bounds(&s.pinned[..s.pinned.iter().position(|p| p.doc_id == id).unwrap_or(0)], area))
    };
    let rect = RectF { x, y, w, h }.clamped(d.area);
    let doc_id = id.to_string();
    sticky_content::ensure(id, cx);
    match cx.open_window(popup(&d, rect, focus), |w, cx| cx.new(|cx| StickyCardView::new(doc_id, &d, rect, pin.on_top, w, cx))) {
        Ok(h) => {
            let rt = cx.global_mut::<Runtime>();
            rt.cards.insert(id.into(), h);
            rt.error = None;
            if focus { cx.activate(true); }
            true
        }
        Err(e) => { report_error(&e.to_string(), cx); false }
    }
}

fn close_card(id: &str, capture: bool, cx: &mut App) {
    if let Some(h) = cx.global_mut::<Runtime>().cards.remove(id) {
        let _ = h.update(cx, |v, w, cx| {
            if capture { v.finish_geometry(w, cx); }
            w.remove_window();
        });
    }
}

fn capture_placements(cx: &mut App) {
    if let Some((cards, cat_cards)) = cx.try_global::<Runtime>().map(|rt| {
        (rt.cards.values().copied().collect::<Vec<_>>(), rt.category_cards.values().copied().collect::<Vec<_>>())
    }) {
        for h in cards { let _ = h.update(cx, |v, w, cx| v.finish_geometry(w, cx)); }
        for h in cat_cards { let _ = h.update(cx, |v, w, cx| v.finish_geometry(w, cx)); }
    }
}

fn open_category_card(cid: &str, focus: bool, cx: &mut App) -> bool {
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return true; }
    if let Some(handle) = cx.global::<Runtime>().category_cards.get(cid).copied() {
        if handle.update(cx, |_, w, _| if focus { w.activate_window(); }).is_ok() {
            if focus { cx.activate(true); }
            return true;
        }
        cx.global_mut::<Runtime>().category_cards.remove(cid);
    }
    let Some(pin) = sticky_store::with_state(cx, |s| s.get_pinned_category(cid).cloned()) else { return false };
    let d = if pin.anchor.is_some() || pin.bounds.is_some() {
        on_top::resolve_display(cx, pin.anchor.as_ref(), pin.bounds)
    } else {
        capsule_display_id(cid, cx)
            .or_else(|| capsule_display_id(MASTER_CAPSULE_ID, cx))
            .and_then(|id| on_top::display_by_id(id, cx))
            .or_else(|| on_top::active_or_cursor_display(cx))
            .or_else(|| on_top::resolve_display(cx, None, None))
    };
    let Some(d) = d else {
        report_error(tr("无法打开分类任务卡片", "Could not open category task card"), cx);
        return false;
    };
    let area = Bounds::new(point(px(0.), px(0.)), size(px(d.area.width), px(d.area.height)));
    let [x, y, w, h] = if let Some(b) = pin.bounds {
        let (x, y) = pin.anchor.filter(|a| d.anchor(RectF::default()).display_uuid == a.display_uuid)
            .map(|a| (a.x, a.y)).unwrap_or_else(|| d.legacy_local(b));
        sticky_store::clamp_card_bounds([x, y, b[2], b[3]], area)
    } else {
        let existing = sticky_store::with_state(cx, |s| {
            s.pinned.len() + s.pinned_categories.iter().position(|p| p.id == cid).unwrap_or(0)
        });
        sticky_store::next_category_card_bounds(existing, area)
    };
    let rect = RectF { x, y, w, h }.clamped(d.area);
    let cid_owned = cid.to_string();
    let scope = pin.scope.clone();
    match cx.open_window(popup(&d, rect, focus), |w, cx| {
        cx.new(|cx| CategoryCardView::new(cid_owned, scope, &d, rect, pin.on_top, w, cx))
    }) {
        Ok(h) => {
            let rt = cx.global_mut::<Runtime>();
            rt.category_cards.insert(cid.into(), h);
            rt.error = None;
            if focus { cx.activate(true); }
            true
        }
        Err(e) => { report_error(&e.to_string(), cx); false }
    }
}

fn close_category_card_window(cid: &str, capture: bool, cx: &mut App) {
    if let Some(h) = cx.global_mut::<Runtime>().category_cards.remove(cid) {
        let _ = h.update(cx, |v, w, cx| {
            if capture { v.finish_geometry(w, cx); }
            w.remove_window();
        });
    }
}

/// Pop out a category task list into its own independent always-on-desktop floating card.
/// Multiple category cards can remain open simultaneously on the desktop.
pub fn open_or_focus_category_card(scope: CategoryScope, cx: &mut App) -> bool {
    init(cx);
    let p = settings::prefs();
    let cid = sticky_store::category_capsule_id(&scope);
    let was_hidden = desktop_stickies_hidden(cx);
    sticky_store::mutate_deferred(cx, |s| {
        s.pin_category_card(scope, p.sticky_opacity, p.sticky_on_top).mode = StickyDisplayMode::PoppedOut;
        if let Some(c) = s.capsule_mut(&cid) { c.hidden = true; }
        s.desktop_hidden = false;
    });
    let opened = open_category_card(&cid, true, cx);
    if opened {
        if let Some(h) = cx.global_mut::<Runtime>().pills.remove(&cid) {
            let _ = h.update(cx, |_, w, _| w.remove_window());
        }
        dispatch(Event::CapsuleRemoved { capsule_id: Arc::from(cid.as_str()) }, cx);
        if was_hidden { restore_cards(cx); }
        sync_all_capsules(cx);
    }
    queue_changed(cx);
    opened
}

pub fn fold_category_card_instance(cid: &str, instance: WindowId, cx: &mut App) {
    if is_category_card_instance(cid, instance, cx) { fold_category_card(cid, cx); }
}

/// Fold a popped-out desktop `CategoryCardView` back into its independent Category Capsule.
pub fn fold_category_card(cid: &str, cx: &mut App) {
    init(cx);
    let Some(pin) = sticky_store::with_state(cx, |s| s.get_pinned_category(cid).cloned()) else { return };
    let p = settings::prefs();
    let global_dock = DockSide::from_pref(&p.sticky_dock);
    let mut card_anchor: Option<sticky_store::MonitorAnchor> = None;
    if let Some(h) = cx.global_mut::<Runtime>().category_cards.remove(cid) {
        let mut target_disp: Option<(DisplayArea, RectF)> = None;
        let _ = h.update(cx, |v, w, cx| {
            v.capture_geometry(w, cx);
            if let Some((d, rect)) = on_top::window_anchor_on_display(w, cx) {
                target_disp = Some((d, rect));
            }
            w.remove_window();
        });
        if let Some((d, rect)) = target_disp {
            let mut cluster_bottom: Option<(f32, f32)> = None;
            for ph in cx.global::<Runtime>().pills.values() {
                if let Ok(pv) = ph.read(cx) && pv.display.id() == d.id() && pv.dock == global_dock {
                    cluster_bottom = Some(match cluster_bottom {
                        Some((_, by)) if pv.rect.y > by => (pv.rect.x, pv.rect.y),
                        Some(best) => best,
                        None => (pv.rect.x, pv.rect.y),
                    });
                }
            }
            let (x, y) = if global_dock == DockSide::Float {
                let (cx_pos, cy_pos) = cluster_bottom.map_or((rect.x, rect.y + 12.), |(bx, by)| (bx, by + FLOAT_STACK_STRIDE));
                (cx_pos, cy_pos.clamp(0., (d.area.height - FLOAT_PILL_H - FLOAT_SHADOW_PAD * 2.).max(0.)))
            } else {
                let cy_pos = cluster_bottom.map_or(rect.y + 12., |(_, by)| by + EDGE_WIN_H + EDGE_STACK_GAP);
                (0., cy_pos.clamp(0., (d.area.height - EDGE_WIN_H).max(0.)))
            };
            let pill = scheduler::pill_rect(d.area, global_dock, x, y);
            card_anchor = Some(d.anchor(pill));
        }
    }
    sticky_store::mutate_deferred(cx, |s| {
        s.capsules_hidden = false;
        s.category_capsules_folded = false;
        s.ensure_master_capsule(global_dock, p.sticky_opacity, p.sticky_on_top, s.rail_anchor.clone());
        if let Some(p_mut) = s.get_pinned_category_mut(cid) { p_mut.mode = StickyDisplayMode::Docked; }
        s.upsert_category_capsule(pin.scope.clone(), global_dock, card_anchor, pin.opacity, pin.on_top);
    });
    sync_all_capsules(cx);
    show_receipt(tr("已折叠为分类胶囊", "Folded into category capsule").into(), cx);
    queue_changed(cx);
}

pub fn close_category_card(cid: &str, cx: &mut App) {
    init(cx);
    close_category_card_window(cid, false, cx);
    sticky_store::mutate(cx, |s| {
        s.unpin_category_card(cid);
    });
    sync_all_capsules(cx);
    queue_changed(cx);
}

fn add_desktop_pin(id: &str, cx: &mut App) -> bool {
    init(cx);
    if let Err(e) = sticky_store::set_collection(&[id], true, cx) {
        report_error(&e.to_string(), cx);
        return false;
    }
    let p = settings::prefs();
    sticky_store::mutate_deferred(cx, |s| {
        if !s.is_pinned(id) { s.pin(id.to_string(), p.sticky_opacity, p.sticky_on_top).mode = StickyDisplayMode::Docked; }
    });
    sticky_content::ensure(id, cx);
    true
}

pub fn pin_to_desktop(id: String, cx: &mut App) -> bool {
    if !add_desktop_pin(&id, cx) { return false; }
    let opened = open_card(&id, true, cx);
    if opened {
        let was_hidden = desktop_stickies_hidden(cx);
        let cid = sticky_store::note_capsule_id(&id);
        sticky_store::mutate_deferred(cx, |s| {
            if let Some(p) = s.get_pinned_mut(&id) { p.mode = StickyDisplayMode::PoppedOut; }
            // Hide its folded note capsule while popped out as a full card (keeps saved edge position for re-fold)
            if let Some(c) = s.capsule_mut(&cid) { c.hidden = true; }
            s.desktop_hidden = false;
        });
        if let Some(h) = cx.global_mut::<Runtime>().pills.remove(&cid) {
            let _ = h.update(cx, |_, w, _| w.remove_window());
        }
        dispatch(Event::CapsuleRemoved { capsule_id: Arc::from(cid.as_str()) }, cx);
        if was_hidden { restore_cards(cx); }
        sync_all_capsules(cx);
    }
    queue_changed(cx);
    opened
}

fn queue_changed(cx: &mut App) {
    invalidate_preview(cx);
    notify_workspace_views(cx);
}

fn notify_workspace_views(cx: &mut App) {
    let windows = cx.windows().into_iter().filter_map(|h| h.downcast::<crate::app::Workspace>()).collect::<Vec<_>>();
    for h in windows { let _ = h.update(cx, |_, _, cx| cx.notify()); }
}

pub fn focus_or_open_sticky(id: String, cx: &mut App) { pin_to_desktop(id, cx); }

pub fn fold_card_instance(id: &str, instance: WindowId, cx: &mut App) {
    if is_card_instance(id, instance, cx) { fold_card(id, cx); }
}

/// Fold a desktop StickyCard into its own independent Note Capsule, tightly tucked beneath
/// any existing capsule cluster in the unified global dock mode.
pub fn fold_card(id: &str, cx: &mut App) {
    init(cx);
    if !is_pinned_to_desktop(id, cx) { return; }
    let p = settings::prefs();
    let global_dock = DockSide::from_pref(&p.sticky_dock);
    let mut card_anchor: Option<sticky_store::MonitorAnchor> = None;
    if let Some(h) = cx.global_mut::<Runtime>().cards.remove(id) {
        let mut target_disp: Option<(DisplayArea, RectF)> = None;
        let _ = h.update(cx, |v, w, cx| {
            v.capture_geometry(w, cx);
            if let Some((d, rect)) = on_top::window_anchor_on_display(w, cx) {
                target_disp = Some((d, rect));
            }
            w.remove_window();
        });
        if let Some((d, rect)) = target_disp {
            let mut cluster_bottom: Option<(f32, f32)> = None;
            for ph in cx.global::<Runtime>().pills.values() {
                if let Ok(pv) = ph.read(cx) && pv.display.id() == d.id() && pv.dock == global_dock {
                    cluster_bottom = Some(match cluster_bottom {
                        Some((_, by)) if pv.rect.y > by => (pv.rect.x, pv.rect.y),
                        Some(best) => best,
                        None => (pv.rect.x, pv.rect.y),
                    });
                }
            }
            let (x, y) = if global_dock == DockSide::Float {
                let (cx_pos, cy_pos) = cluster_bottom.map_or((rect.x, rect.y + 12.), |(bx, by)| (bx, by + FLOAT_STACK_STRIDE));
                (cx_pos, cy_pos.clamp(0., (d.area.height - FLOAT_PILL_H - FLOAT_SHADOW_PAD * 2.).max(0.)))
            } else {
                let cy_pos = cluster_bottom.map_or(rect.y + 12., |(_, by)| by + EDGE_WIN_H + EDGE_STACK_GAP);
                (0., cy_pos.clamp(0., (d.area.height - EDGE_WIN_H).max(0.)))
            };
            let pill = scheduler::pill_rect(d.area, global_dock, x, y);
            card_anchor = Some(d.anchor(pill));
        }
    }
    let (opacity, on_top_flag) = sticky_store::with_state(cx, |s| {
        s.get_pinned(id).map_or((p.sticky_opacity, p.sticky_on_top), |pin| (pin.opacity, pin.on_top))
    });
    sticky_store::mutate_deferred(cx, |s| {
        s.capsules_hidden = false;
        s.note_capsules_folded = false;
        if let Some(pin) = s.get_pinned_mut(id) { pin.mode = StickyDisplayMode::Docked; }
        s.upsert_note_capsule(id.to_string(), global_dock, card_anchor, opacity, on_top_flag);
    });
    sync_all_capsules(cx);
    show_receipt(tr("已折叠为独立胶囊", "Folded into capsule").into(), cx);
    queue_changed(cx);
}

fn remove_runtime_pin(id: &str, cx: &mut App) {
    close_card(id, false, cx);
    let cid = sticky_store::note_capsule_id(id);
    if let Some(h) = cx.global_mut::<Runtime>().pills.remove(&cid) {
        let _ = h.update(cx, |_, w, _| w.remove_window());
    }
    sticky_content::evict(id, cx);
    dispatch(Event::TargetRemoved(Target::Note(Arc::from(id))), cx);
}

pub fn unpin_from_desktop(id: &str, cx: &mut App) {
    init(cx);
    sticky_store::mutate(cx, |s| {
        s.unpin(id);
        s.remove_note_capsule(id);
    });
    remove_runtime_pin(id, cx);
    sync_all_capsules(cx);
    queue_changed(cx);
}

pub fn clear_collection_pins(ids: &std::collections::HashSet<&str>, cx: &mut App) -> bool {
    if ids.is_empty() { return false; }
    init(cx);
    let removed = sticky_store::mutate(cx, |s| s.reconcile(true, |id| ids.contains(id)));
    for id in &removed { remove_runtime_pin(id, cx); }
    if !removed.is_empty() {
        sync_all_capsules(cx);
        notify_workspace_views(cx);
    }
    !removed.is_empty()
}

pub fn remove_from_stickies(id: &str, cx: &mut App) -> anyhow::Result<()> {
    sticky_store::set_collection(&[id], false, cx)
}

pub fn toggle_pin_to_desktop(id: String, cx: &mut App) -> Option<bool> {
    if is_pinned_to_desktop(&id, cx) { unpin_from_desktop(&id, cx); Some(false) }
    else { pin_to_desktop(id, cx).then_some(true) }
}

impl crate::app::Workspace {
    pub(crate) fn toggle_desktop_pin(&self, id: String, cx: &mut Context<Self>) {
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let result = toggle_pin_to_desktop(id, cx);
            let (kind, message) = match result {
                Some(true) => (crate::ui::ToastKind::Success, tr("已贴到桌面", "Pinned to desktop").into()),
                Some(false) => (crate::ui::ToastKind::Success, tr("已取消贴到桌面", "Unpinned from desktop").into()),
                None => (crate::ui::ToastKind::Error, error(cx).unwrap_or_else(|| tr("无法打开桌面便签", "Could not open desktop card").into())),
            };
            let _ = workspace.update(cx, |w, cx| w.show_toast_kind(kind, &message, cx));
        });
    }
}

pub fn set_desktop_stickies_hidden(hidden: bool, cx: &mut App) {
    init(cx);
    if hidden {
        for id in cx.global::<Runtime>().cards.keys().cloned().collect::<Vec<_>>() { close_card(&id, true, cx); }
        for cid in cx.global::<Runtime>().category_cards.keys().cloned().collect::<Vec<_>>() {
            close_category_card_window(&cid, true, cx);
        }
    }
    sticky_store::mutate(cx, |s| s.desktop_hidden = hidden);
    if !hidden { restore_cards(cx); }
    queue_changed(cx);
}

pub fn toggle_desktop_stickies_visible(cx: &mut App) { set_desktop_stickies_hidden(!desktop_stickies_hidden(cx), cx); }

fn restore_cards(cx: &mut App) {
    let (no_notes, cat_pins) = sticky_store::with_state(cx, |s| {
        (
            s.pinned.is_empty(),
            s.pinned_categories.iter().filter(|p| p.mode == StickyDisplayMode::PoppedOut).cloned().collect::<Vec<_>>(),
        )
    });
    if !desktop_stickies_hidden(cx) {
        for cp in cat_pins {
            open_category_card(&cp.id, false, cx);
        }
    }
    if no_notes { return; }
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>() else { return };
    if store.loading() { return; }
    let index = sticky_store::StickyIndex::new(&store.listed_rows());
    let pins = sticky_store::with_state(cx, |s| s.pinned.iter().filter(|p| index.members.contains_key(&p.doc_id)).cloned().collect::<Vec<_>>());
    sticky_content::prewarm(pins.iter().map(|p| p.doc_id.clone()).collect(), cx);
    if !desktop_stickies_hidden(cx) {
        for p in pins.into_iter().filter(|p| p.mode == StickyDisplayMode::PoppedOut) { open_card(&p.doc_id, false, cx); }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SlotState { OnDesktop, Hidden, Docked }

impl SlotState {
    pub fn label(self) -> &'static str {
        match self {
            Self::OnDesktop => tr("桌面卡片", "Desktop card"),
            Self::Hidden => tr("已暂时隐藏", "Hidden"),
            Self::Docked => tr("独立胶囊", "Capsule"),
        }
    }
    pub fn glyph(self) -> &'static str {
        match self { Self::OnDesktop => "layer-front", Self::Hidden => "minus", Self::Docked => "sticky-note" }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StatusTone { Receipt, Urgent, Today, Idle }

pub fn status_tone(receipt: bool, urgent: bool, due_today: bool) -> StatusTone {
    if receipt { StatusTone::Receipt }
    else if urgent { StatusTone::Urgent }
    else if due_today { StatusTone::Today }
    else { StatusTone::Idle }
}

pub fn status_tone_color(tone: StatusTone, on_dark_pill: bool) -> Hsla {
    match tone {
        StatusTone::Receipt => rgb(0x22C55E).into(),
        StatusTone::Urgent => color::destructive(),
        StatusTone::Today => color::warning(),
        StatusTone::Idle => if on_dark_pill { rgb(0x8A837A).into() } else { color::muted_foreground() },
    }
}

pub fn slot_state(mode: StickyDisplayMode, hidden: bool) -> SlotState {
    match mode {
        StickyDisplayMode::Docked => SlotState::Docked,
        StickyDisplayMode::PoppedOut if hidden => SlotState::Hidden,
        StickyDisplayMode::PoppedOut => SlotState::OnDesktop,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CapsuleMark { Overview, Document, Category }

/// Sleek edge-docked micro-tab (10×36 resting, peeking to 13×36 on hover/active) sharing the
/// exact same theme-matched surface chrome as floating pills and preview cards.
pub fn edge_micro_tab(id: impl Into<ElementId>, dock: DockSide, accent: Hsla, urgent_dot: Option<Hsla>, peek: f32, opacity_pct: u8) -> Stateful<Div> {
    edge_micro_tab_marked(id, dock, accent, CapsuleMark::Document, urgent_dot, peek, opacity_pct)
}

pub fn edge_micro_tab_marked(
    id: impl Into<ElementId>,
    dock: DockSide,
    accent: Hsla,
    mark: CapsuleMark,
    urgent_dot: Option<Hsla>,
    peek: f32,
    opacity_pct: u8,
) -> Stateful<Div> {
    let (surface_bg, surface_rim) = surface_chrome(opacity_pct);
    let w = EDGE_TAB_W + (EDGE_TAB_PEEK_W - EDGE_TAB_W) * peek.clamp(0., 1.);
    let base = div().id(id).w(px(w)).h(px(EDGE_TAB_H)).overflow_hidden()
        .bg(surface_bg).border_1().border_color(surface_rim)
        .flex().flex_col().items_center().justify_center().gap(px(3.)).cursor_pointer();
    let base = match dock {
        DockSide::Left => base.rounded_r(px(7.)).border_l_0(),
        _ => base.rounded_l(px(7.)).border_r_0(),
    };
    let glyph: AnyElement = match mark {
        CapsuleMark::Overview => div().w(px(4.)).h(px(if urgent_dot.is_some() { 12. } else { 16. })).rounded_full().bg(accent).into_any_element(),
        CapsuleMark::Document => div().w(px(3.5)).h(px(if urgent_dot.is_some() { 13. } else { 18. })).rounded_full().bg(accent).into_any_element(),
        CapsuleMark::Category => {
            let seg_h = if urgent_dot.is_some() { 5.5 } else { 7. };
            div().flex().flex_col().items_center().gap(px(3.))
                .child(div().w(px(3.5)).h(px(seg_h)).rounded_full().bg(accent))
                .child(div().w(px(3.5)).h(px(seg_h)).rounded_full().bg(accent))
                .into_any_element()
        }
    };
    base
        .children(urgent_dot.map(|c| div().size(px(3.5)).rounded_full().bg(c)))
        .child(glyph)
}

/// Sleek compact floating pill (148×28) with zero chrome clutter and full 7–8 CJK character budget.
pub fn floating_pill(
    id: impl Into<ElementId>,
    accent: Hsla,
    is_bar: bool,
    label: String,
    count: usize,
    urgent_dot: Option<Hsla>,
    active: bool,
    opacity_pct: u8,
) -> Stateful<Div> {
    let mark = if is_bar { CapsuleMark::Document } else { CapsuleMark::Overview };
    floating_pill_marked(id, accent, mark, label, count, urgent_dot, active, opacity_pct)
}

pub fn floating_pill_marked(
    id: impl Into<ElementId>,
    accent: Hsla,
    mark: CapsuleMark,
    label: String,
    count: usize,
    urgent_dot: Option<Hsla>,
    active: bool,
    opacity_pct: u8,
) -> Stateful<Div> {
    let g = crate::design::geo();
    let (surface_bg, surface_rim) = surface_chrome(opacity_pct);
    let opaque = opacity_pct >= 95;
    let pill = div().id(id).w(px(FLOAT_PILL_W)).h(px(FLOAT_PILL_H)).px(px(9.)).rounded_full().overflow_hidden()
        .bg(surface_bg)
        .when(opaque, |d| d.shadow(shadow::toast()))
        .when(!opaque || active, |d| d.border_1().border_color(if active { color::primary() } else { surface_rim }))
        .flex().items_center().gap(px(6.))
        .text_size(px(g.text_xs)).font_weight(FontWeight::MEDIUM)
        .text_color(color::foreground()).font_family(crate::theme::ui_family())
        .cursor_pointer();
    let leading: AnyElement = match mark {
        CapsuleMark::Overview => div().size(px(6.)).flex_none().rounded_full().bg(accent).into_any_element(),
        CapsuleMark::Document => div().w(px(3.)).h(px(12.)).flex_none().rounded_full().bg(accent).into_any_element(),
        CapsuleMark::Category => div().flex_none().flex().flex_col().gap(px(2.))
            .child(div().w(px(3.)).h(px(5.)).rounded_full().bg(accent))
            .child(div().w(px(3.)).h(px(5.)).rounded_full().bg(accent))
            .into_any_element(),
    };
    pill
        .child(leading)
        .child(div().flex_1().min_w_0().truncate().child(label))
        .children(urgent_dot.map(|c| div().size(px(5.)).flex_none().rounded_full().bg(c)))
        .when(count > 0, |d| {
            d.child(div().h(px(18.)).min_w(px(18.)).px(px(5.)).flex_none().rounded_full()
                .bg(color::muted()).text_color(color::muted_foreground())
                .text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD)
                .flex().items_center().justify_center()
                .child(count.to_string()))
        })
}

impl Render for CapsulePillView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (is_active, rt_error) = {
            let rt = cx.global::<Runtime>();
            (rt.preview_visible && rt.scheduler.preview.capsule_id() == Some(self.capsule_id.as_str()), rt.error.clone())
        };
        let want_peek = self.hovered || is_active;
        if self.dock != DockSide::Float {
            self.update_peek_target(want_peek, window, cx);
        }

        let dark = crate::theme::dark();
        let now_ms = crate::time::now_ms() as i64;
        let today = tasks::local_day(now_ms);
        let (accent, mark, label, count, urgent_dot) = match &self.kind {
            CapsuleKind::Master => {
                let master = sticky_content::master(cx);
                let earliest = master.pending.first().and_then(|t| t.reminder);
                let (label, urgent) = if let Some(receipt) = self.receipt.clone() { (receipt, false) }
                    else if let Some(err) = rt_error { (err, true) }
                    else if let Some(r) = earliest { compact_time_label(r.expire, r.whole_day, now_ms) }
                    else if master.pending.is_empty() { (tr("总览", "Overview").into(), false) }
                    else { (tr("待办", "Todos").into(), false) };
                let due_today = earliest.is_some_and(|r| tasks::local_day(r.expire) <= today);
                let tone = status_tone(self.receipt.is_some(), urgent, due_today);
                let accent = status_tone_color(tone, false);
                (accent, CapsuleMark::Overview, label, master.pending.len(), None)
            }
            CapsuleKind::Note { doc_id } => {
                let (bar, _) = sticky_accent(doc_id, dark);
                let cached = sticky_content::card(doc_id, cx);
                let (title, deadline, pending) = cached.as_ref().map_or_else(
                    || (tr("便签", "Sticky").to_string(), None, 0),
                    |c| (c.title.clone(), c.deadline.map(|d| d.expire), c.pending),
                );
                let urgent_dot = match deadline {
                    Some(t) if t < now_ms => Some(status_tone_color(StatusTone::Urgent, false)),
                    Some(t) if tasks::local_day(t) <= today => Some(status_tone_color(StatusTone::Today, false)),
                    _ => None,
                };
                (bar, CapsuleMark::Document, title, pending, urgent_dot)
            }
            CapsuleKind::Category { scope } => {
                let (bar, _) = category_accent(scope, dark, cx);
                let sum = sticky_content::category_summary(scope, now_ms, cx);
                let urgent_dot = if sum.overdue > 0 {
                    Some(status_tone_color(StatusTone::Urgent, false))
                } else if sum.today > 0 {
                    Some(status_tone_color(StatusTone::Today, false))
                } else {
                    None
                };
                (bar, CapsuleMark::Category, scope.pill_title(), sum.pending, urgent_dot)
            }
        };

        let is_master = matches!(self.kind, CapsuleKind::Master);
        let (_, total_notes) = if is_master { sticky_store::with_state(cx, |s| s.note_capsule_counts()) } else { (0, 0) };
        let folded_notes = is_master && note_capsules_folded(cx);
        let edge_indicator = if is_master && folded_notes && total_notes > 0 {
            urgent_dot.or_else(|| Some(color::primary()))
        } else {
            urgent_dot
        };

        let capsule_id_right = self.capsule_id.clone();
        let capsule_id_mid = self.capsule_id.clone();
        let capsule_id_key = self.capsule_id.clone();
        let instance = window.window_handle().window_id().as_u64();
        let enter_item = self.capsule_target(window);
        let leave_cid = Arc::<str>::from(self.capsule_id.as_str());

        let inner = if self.dock == DockSide::Float {
            let mut pill = floating_pill_marked("capsule-pill-face", accent, mark, label, count, urgent_dot, is_active, self.opacity);
            if is_master && total_notes > 0 {
                let chip = div().id("capsule-pill-fold")
                    .h(px(18.)).min_w(px(18.)).px(px(if folded_notes { 5. } else { 3. }))
                    .flex_none().rounded_full().cursor_pointer()
                    .flex().items_center().justify_center()
                    .bg(if folded_notes { color::primary() } else { color::muted() })
                    .text_color(if folded_notes { color::primary_foreground() } else { color::muted_foreground() })
                    .hover(|s| s.opacity(0.85))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                        cx.defer(toggle_note_capsules_folded);
                    }))
                    .child(if folded_notes {
                        div().text_size(px(10.)).font_weight(FontWeight::SEMIBOLD).child(format!("+{total_notes}")).into_any_element()
                    } else {
                        crate::design::icon("chevrons-up-down", 11., color::muted_foreground()).into_any_element()
                    });
                pill = pill.child(chip);
            }
            div().size_full().p(px(FLOAT_SHADOW_PAD)).flex().items_center().justify_center().child(pill)
        } else {
            let align = if self.dock == DockSide::Left { JustifyContent::Start } else { JustifyContent::End };
            let mut wrap = div().size_full().flex().items_center();
            wrap.style().justify_content = Some(align);
            wrap.child(edge_micro_tab_marked("capsule-pill-face", self.dock, accent, mark, edge_indicator, self.peek, self.opacity))
        };

        div().id("capsule-pill-root").size_full().overflow_hidden().track_focus(&self.focus)
            .on_hover(cx.listener(move |v, enter: &bool, window, cx| {
                v.hovered = *enter;
                if v.dock != DockSide::Float { v.update_peek_target(*enter, window, cx); }
                if *enter && cx.try_global::<Runtime>().is_some_and(|r| r.context_menu.is_some()) {
                    return;
                }
                let event = if *enter {
                    Event::PillEnter { item: enter_item.clone() }
                } else {
                    Event::PillLeave { capsule_id: leave_cid.clone(), instance }
                };
                cx.defer(move |cx| dispatch(event, cx));
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, w, cx| v.on_left_down(ev, w, cx)))
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, w, cx| v.on_pointer_move(ev, w, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, w, cx| v.on_left_up(w, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                let cid = capsule_id_mid.clone();
                if is_master {
                    if total_notes > 0 { cx.defer(toggle_note_capsules_folded); }
                    else { cx.defer(hide_all_capsules); }
                } else {
                    cx.defer(move |cx| set_capsule_hidden(&cid, true, cx));
                }
            }))
            .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                if !is_master || total_notes == 0 { return; }
                let dy = match ev.delta {
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                    ScrollDelta::Lines(l) => l.y * 24.,
                };
                if dy > 4. {
                    cx.stop_propagation();
                    cx.defer(|cx| set_note_capsules_folded(true, cx));
                } else if dy < -4. {
                    cx.stop_propagation();
                    cx.defer(|cx| set_note_capsules_folded(false, cx));
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                let cid = capsule_id_right.clone();
                cx.defer(move |cx| open_capsule_context_menu(&cid, cx));
            }))
            .on_key_down(cx.listener(move |_, ev: &KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "enter" => {
                        let cid = capsule_id_key.clone();
                        cx.defer(move |cx| open_capsule_preview(&cid, false, true, cx));
                    }
                    "escape" => cx.defer(|cx| dispatch(Event::EscapePressed, cx)),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(inner)
    }
}

const CONTEXT_MENU_W: f32 = 200.;
const CONTEXT_MENU_PAD: f32 = 12.;

pub fn close_context_menu(cx: &mut App) {
    if !cx.has_global::<Runtime>() { return; }
    if let Some(h) = cx.global_mut::<Runtime>().context_menu.take() {
        let _ = h.update(cx, |_, w, _| w.remove_window());
    }
}

pub fn open_capsule_context_menu(capsule_id: &str, cx: &mut App) {
    init(cx);
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return; }
    close_context_menu(cx);
    dispatch(Event::EscapePressed, cx);
    let Some(pill) = cx.global::<Runtime>().pills.get(capsule_id).copied() else { return };
    let Ok((d, rect, dock, kind)) = pill.read(cx).map(|v| {
        (DisplayArea::new(v.display.display.clone()), v.rect, v.dock, v.kind.clone())
    }) else { return };

    let (_, total_notes, total_cats, hidden_secondary) = sticky_store::with_state(cx, |s| {
        let (vis, total) = s.note_capsule_counts();
        let (_, cats) = s.category_capsule_counts();
        let hidden = s.capsules.iter().filter(|c| !matches!(c.kind, CapsuleKind::Master) && c.hidden).count();
        (vis, total, cats, hidden)
    });
    let row_count = match kind {
        CapsuleKind::Master => 6 + usize::from(total_notes > 0) + usize::from(total_cats > 0) + usize::from(hidden_secondary > 0),
        CapsuleKind::Note { .. } | CapsuleKind::Category { .. } => 7,
    };
    let sep_count = match kind {
        CapsuleKind::Master => 1,
        CapsuleKind::Note { .. } | CapsuleKind::Category { .. } => 2,
    };
    let win_w = CONTEXT_MENU_W + CONTEXT_MENU_PAD * 2.;
    let win_h = (row_count as f32 * 30. + sep_count as f32 * 9. + 18. + CONTEXT_MENU_PAD * 2.).min(d.area.height);
    let raw_x = match dock {
        DockSide::Left => rect.x + rect.w + 4. - CONTEXT_MENU_PAD,
        DockSide::Right => rect.x - CONTEXT_MENU_W - 4. - CONTEXT_MENU_PAD,
        DockSide::Float => {
            if rect.x + rect.w + CONTEXT_MENU_W + 6. <= d.area.width {
                rect.x + rect.w + 4. - CONTEXT_MENU_PAD
            } else {
                rect.x - CONTEXT_MENU_W - 4. - CONTEXT_MENU_PAD
            }
        }
    };
    let x = raw_x.clamp(0., (d.area.width - win_w).max(0.));
    let y = (rect.y - CONTEXT_MENU_PAD).clamp(0., (d.area.height - win_h).max(0.));
    let menu_rect = RectF { x, y, w: win_w, h: win_h };
    let cid = capsule_id.to_string();
    match cx.open_window(popup(&d, menu_rect, true), |w, cx| {
        cx.new(|cx| CapsuleContextMenuView::new(cid, kind, &d, menu_rect, w, cx))
    }) {
        Ok(h) => { cx.global_mut::<Runtime>().context_menu = Some(h); }
        Err(e) => report_error(&e.to_string(), cx),
    }
}

struct CapsuleContextMenuView {
    capsule_id: CapsuleId,
    kind: CapsuleKind,
    focus: FocusHandle,
    created_at: web_time::Instant,
}

impl CapsuleContextMenuView {
    fn new(capsule_id: CapsuleId, kind: CapsuleKind, d: &DisplayArea, rect: RectF, window: &mut Window, cx: &mut Context<Self>) -> Self {
        on_top::make_sticky_surface(window);
        on_top::set_bounds_on_display(window, d, rect, cx);
        on_top::set(window, true);
        on_top::force_foreground(window);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.observe_window_activation(window, |v, window, cx| {
            if v.created_at.elapsed() >= Duration::from_millis(120) && !window.is_window_active() {
                cx.defer(close_context_menu);
            }
        }).detach();
        Self { capsule_id, kind, focus, created_at: web_time::Instant::now() }
    }
}

impl Render for CapsuleContextMenuView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, total_notes) = sticky_store::with_state(cx, |s| s.note_capsule_counts());
        let (_, total_cats) = sticky_store::with_state(cx, |s| s.category_capsule_counts());
        let hidden_notes = sticky_store::with_state(cx, |s| {
            s.capsules.iter().filter(|c| !matches!(c.kind, CapsuleKind::Master) && c.hidden).count()
        });
        let folded_notes = note_capsules_folded(cx);
        let folded_cats = category_capsules_folded(cx);
        let is_float = DockSide::from_pref(&settings::prefs().sticky_dock) == DockSide::Float;

        let mut pop = Popover::new("capsule-ctx-menu").menu().w(px(CONTEXT_MENU_W));
        match &self.kind {
            CapsuleKind::Category { scope } => {
                let cid_hide = self.capsule_id.clone();
                let cid_close = self.capsule_id.clone();
                let pop_scope = scope.clone();
                let open_cat = scope.category.clone();
                pop = pop
                    .child(MenuItem::new("ctx-cat-pop").icon("layer-front").label(tr("弹出为桌面任务卡片", "Pop out as desktop task card"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let s = pop_scope.clone();
                            cx.defer(move |cx| { close_context_menu(cx); open_or_focus_category_card(s, cx); });
                        })))
                    .child(MenuItem::new("ctx-cat-todos").icon("list-todo").label(tr("在待办页查看", "Open in Todos"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let cat = open_cat.clone();
                            cx.defer(move |cx| { close_context_menu(cx); open_todos_for_category(cat, cx); });
                        })))
                    .child(MenuSeparator::new())
                    .child(MenuItem::new("ctx-hide-one").icon("eye").label(tr("隐藏此胶囊", "Hide this capsule"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let cid = cid_hide.clone();
                            cx.defer(move |cx| { close_context_menu(cx); set_capsule_hidden(&cid, true, cx); });
                        })))
                    .child(MenuItem::new("ctx-close-one").icon("x").label(tr("关闭此胶囊", "Close this capsule")).destructive(true)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let cid = cid_close.clone();
                            cx.defer(move |cx| { close_context_menu(cx); close_capsule(&cid, cx); });
                        })))
                    .child(MenuSeparator::new())
                    .child(MenuItem::new("ctx-fold-cats").icon("chevrons-up-down")
                        .label(if folded_cats { tr("展开分类胶囊", "Unfold category capsules") } else { tr("折叠分类胶囊", "Fold category capsules") })
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); toggle_category_capsules_folded(cx); }))))
                    .child(MenuItem::new("ctx-toggle-dock").icon(if is_float { "sidebar" } else { "expand" })
                        .label(if is_float { tr("切到贴边模式", "Switch to edge mode") } else { tr("切到悬浮模式", "Switch to float mode") })
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); toggle_edge_float_mode(cx); }))))
                    .child(MenuItem::new("ctx-hide-all").icon("eye").label(tr("隐藏全部胶囊", "Hide all capsules"))
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); hide_all_capsules(cx); }))));
            }
            CapsuleKind::Note { doc_id } => {
                let cid_hide = self.capsule_id.clone();
                let cid_close = self.capsule_id.clone();
                let pop_doc = doc_id.clone();
                let open_doc = doc_id.clone();
                pop = pop
                    .child(MenuItem::new("ctx-hide-one").icon("eye").label(tr("隐藏此胶囊", "Hide this capsule"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let cid = cid_hide.clone();
                            cx.defer(move |cx| { close_context_menu(cx); set_capsule_hidden(&cid, true, cx); });
                        })))
                    .child(MenuItem::new("ctx-close-one").icon("x").label(tr("关闭此胶囊", "Close this capsule")).destructive(true)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let cid = cid_close.clone();
                            cx.defer(move |cx| { close_context_menu(cx); close_capsule(&cid, cx); });
                        })))
                    .child(MenuSeparator::new())
                    .child(MenuItem::new("ctx-pop-card").icon("layer-front").label(tr("弹出为桌面卡片", "Pop out to desktop"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let id = pop_doc.clone();
                            cx.defer(move |cx| { close_context_menu(cx); focus_or_open_sticky(id, cx); });
                        })))
                    .child(MenuItem::new("ctx-open-main").icon("doc").label(tr("在主窗打开", "Open in main window"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let id = open_doc.clone();
                            cx.defer(move |cx| { close_context_menu(cx); crate::reminder_service::jump_to_item(id, String::new(), cx); });
                        })))
                    .child(MenuSeparator::new())
                    .child(MenuItem::new("ctx-fold-notes").icon("chevrons-up-down")
                        .label(if folded_notes { tr("展开便签胶囊", "Unfold note capsules") } else { tr("折叠全部胶囊", "Fold all") })
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); toggle_note_capsules_folded(cx); }))))
                    .child(MenuItem::new("ctx-toggle-dock").icon(if is_float { "sidebar" } else { "expand" })
                        .label(if is_float { tr("切到贴边模式", "Switch to edge mode") } else { tr("切到悬浮模式", "Switch to float mode") })
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); toggle_edge_float_mode(cx); }))))
                    .child(MenuItem::new("ctx-hide-all").icon("eye").label(tr("隐藏全部胶囊", "Hide all capsules"))
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); hide_all_capsules(cx); }))));
            }
            CapsuleKind::Master => {
                if total_notes > 0 {
                    pop = pop.child(MenuItem::new("ctx-fold-notes").icon("chevrons-up-down")
                        .label(if folded_notes { tr("展开便签胶囊", "Unfold note capsules") } else { tr("折叠其他胶囊", "Fold note capsules") })
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); toggle_note_capsules_folded(cx); }))));
                }
                if total_cats > 0 {
                    pop = pop.child(MenuItem::new("ctx-fold-cats").icon("chevrons-up-down")
                        .label(if folded_cats { tr("展开分类胶囊", "Unfold category capsules") } else { tr("折叠分类胶囊", "Fold category capsules") })
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); toggle_category_capsules_folded(cx); }))));
                }
                if hidden_notes > 0 {
                    pop = pop.child(MenuItem::new("ctx-restore-notes").icon("eye-open").label(tr("恢复全部", "Restore all"))
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); show_all_note_capsules(cx); }))));
                }
                pop = pop
                    .child(MenuItem::new("ctx-hide-all").icon("eye").label(tr("隐藏全部胶囊", "Hide all capsules"))
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); hide_all_capsules(cx); }))))
                    .child(MenuItem::new("ctx-close-master").icon("x").label(tr("关闭此胶囊", "Close this capsule")).destructive(true)
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); close_capsule(MASTER_CAPSULE_ID, cx); }))))
                    .child(MenuSeparator::new())
                    .child(MenuItem::new("ctx-new-note").icon("plus").label(tr("新建便签胶囊", "New note capsule"))
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); create_new_note_capsule(Some(MASTER_CAPSULE_ID), cx); }))))
                    .child(MenuItem::new("ctx-toggle-dock").icon(if is_float { "sidebar" } else { "expand" })
                        .label(if is_float { tr("切到贴边模式", "Switch to edge mode") } else { tr("切到悬浮模式", "Switch to float mode") })
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); toggle_edge_float_mode(cx); }))))
                    .child(MenuItem::new("ctx-open-overview").icon("sticky-note").label(tr("打开总览", "Open overview"))
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); open_overview(false, cx); }))))
                    .child(MenuItem::new("ctx-more-options").icon("ellipsis").label(tr("更多选项", "More options"))
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| { close_context_menu(cx); open_overview(true, cx); }))));
            }
        }

        div().id("capsule-ctx-root").size_full().p(px(CONTEXT_MENU_PAD)).track_focus(&self.focus)
            .font_family(crate::theme::ui_family()).text_color(color::foreground())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.defer(close_context_menu))
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.defer(close_context_menu))
            .on_key_down(|ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.defer(close_context_menu);
                }
            })
            .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(pop))
    }
}

#[cfg(test)]
mod tests {
    use super::{Runtime, SlotState, StatusTone, StickyCardView, slot_state, status_tone, window_id};
    use crate::sticky_store::{StickyDesktopState, StickyDisplayMode};
    use gpui::{WindowHandle, WindowId};

    #[test]
    fn status_tone_precedence_and_quiet_idle() {
        assert_eq!(status_tone(true, true, true), StatusTone::Receipt);
        assert_eq!(status_tone(false, true, true), StatusTone::Urgent);
        assert_eq!(status_tone(false, false, true), StatusTone::Today);
        assert_eq!(status_tone(false, false, false), StatusTone::Idle);
    }

    #[test]
    fn late_close_cannot_remove_replacement_for_same_note() {
        let mut rt = Runtime::default();
        let old = WindowId::from(1_u64);
        let replacement = WindowId::from(2_u64);
        rt.cards.insert("a".into(), WindowHandle::<StickyCardView>::new(old));
        rt.cards.insert("a".into(), WindowHandle::new(replacement));
        rt.closed(old);
        assert_eq!(window_id(rt.cards["a"]), replacement);
        rt.closed(replacement);
        assert!(rt.cards.is_empty());
    }

    #[test]
    fn folding_and_hiding_keep_membership_and_order_until_unpin() {
        let mut state = StickyDesktopState::default();
        state.pin("a".into(), 94, true);
        state.pin("b".into(), 80, false);
        let a = state.pin("a".into(), 70, false);
        a.mode = StickyDisplayMode::Docked;
        a.set_placement([-200., 60., 310., 360.], None);
        state.desktop_hidden = true;
        assert!(matches!(slot_state(state.pinned[0].mode, true), SlotState::Docked));
        assert!(matches!(slot_state(state.pinned[1].mode, true), SlotState::Hidden));
        state.desktop_hidden = false;
        let a = state.pin("a".into(), 70, false);
        a.mode = StickyDisplayMode::PoppedOut;
        assert_eq!((a.opacity, a.bounds.unwrap()[2]), (94, 310.));
        assert_eq!(state.pinned.iter().map(|p| p.doc_id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(state.unpin("a"));
        assert_eq!(state.pinned[0].doc_id, "b");
    }
}

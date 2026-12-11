use crate::capsule_preview::CapsulePreviewView;
use crate::capsule_scheduler::{
    self as scheduler, CapsuleScheduler, CapsuleTarget, DockSide, Effect, Event, PreviewPhase,
    PreviewSide, RectF, Target, EDGE_STACK_GAP, EDGE_TAB_H, EDGE_TAB_PEEK_W, EDGE_TAB_W,
    EDGE_WIN_H, FLOAT_PILL_H, FLOAT_PILL_W, FLOAT_SHADOW_PAD, PEEK_MS,
};
use crate::design::{alpha, color, shadow};
use crate::on_top::{self, DisplayArea};
use crate::settings::{self, tr};
use crate::sticky_card::StickyCardView;
use crate::sticky_content;
use crate::sticky_store::{
    self, CapsuleId, CapsuleKind, CapsuleRecord, MASTER_CAPSULE_ID, StickyDisplayMode,
};
use fdl_core::tasks::{self, HOUR_MS, MINUTE_MS};
use gpui::{prelude::FluentBuilder, *};
use std::{collections::HashMap, sync::Arc, time::Duration};

#[derive(Default)]
struct Runtime {
    pills: HashMap<CapsuleId, WindowHandle<CapsulePillView>>,
    preview: Option<WindowHandle<CapsulePreviewView>>,
    preview_visible: bool,
    cards: HashMap<String, WindowHandle<StickyCardView>>,
    scheduler: CapsuleScheduler,
    timer: Option<Task<()>>,
    error: Option<String>,
}
impl Global for Runtime {}

impl Runtime {
    fn closed(&mut self, id: WindowId) -> Option<Event> {
        self.cards.retain(|_, handle| window_id(*handle) != id);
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
        let (dock, x, y) = scheduler::snap_after_drag(d.area, current);
        let id = self.capsule_id.clone();
        let next = scheduler::pill_rect(d.area, dock, x, y);
        let anchor = d.anchor(next);
        let is_master = id == MASTER_CAPSULE_ID;
        sticky_store::mutate_deferred(cx, |s| {
            if let Some(c) = s.capsule_mut(&id) {
                c.dock = dock;
                c.anchor = Some(anchor.clone());
            }
            if is_master { s.rail_anchor = Some(anchor); }
        });
        if is_master {
            let mut p = settings::prefs();
            p.sticky_dock = dock.as_pref().into();
            p.sticky_y = next.y;
            p.sticky_bounds = Some(d.legacy_bounds(next));
            settings::save_deferred(p, cx);
        }
        cx.defer(move |cx| {
            pack_and_sync_all_pills(cx);
            dispatch(Event::DragEnded, cx);
        });
    }

    fn on_left_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.click_count != 1 { return; }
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
        alpha(rgb(0x1E1D1B).into(), op.min(1.))
    } else {
        alpha(rgb(0xFCFBFA).into(), op.min(1.))
    };
    let rim = if dark {
        alpha(rgb(0xFFFFFF).into(), 0.16)
    } else {
        alpha(rgb(0x18181B).into(), 0.14)
    };
    (bg, rim)
}

pub fn sticky_accent(doc_id: &str, dark: bool) -> (Hsla, Hsla) {
    const PALETTE: [(u32, u32, u32); 6] = [
        (0xE5B832, 0xFAF0C8, 0x2A2519),
        (0x5B738C, 0xE6EDF5, 0x1E242B),
        (0xC29B47, 0xF3E7CC, 0x28231A),
        (0x3FB384, 0xDAF3E7, 0x1B2722),
        (0xE26389, 0xFBE4EC, 0x2B1E23),
        (0x8466E8, 0xEDE7FC, 0x221E2D),
    ];
    let hash = doc_id.bytes().fold(2166136261u32, |h, b| h.wrapping_mul(16777619) ^ u32::from(b));
    let (bar, light_bg, dark_bg) = PALETTE[(hash as usize) % PALETTE.len()];
    (rgb(bar).into(), rgb(if dark { dark_bg } else { light_bg }).into())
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
    sticky_store::mutate_deferred(cx, |s| {
        s.migrate_legacy_capsules(DockSide::from_pref(&p.sticky_dock), p.sticky_y, p.sticky_opacity, p.sticky_on_top);
        if s.capsules.is_empty() {
            s.ensure_master_capsule(DockSide::from_pref(&p.sticky_dock), p.sticky_opacity, p.sticky_on_top, s.rail_anchor.clone());
        }
    });
    let records: Vec<CapsuleRecord> = sticky_store::with_state(cx, |s| s.capsules.clone());
    // Close windows for removed or hidden capsules
    let live_ids: std::collections::HashSet<&str> = records.iter().filter(|c| !c.hidden).map(|c| c.id.as_str()).collect();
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
    for rec in records.iter().filter(|c| !c.hidden) {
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
        if rec.hidden { continue; }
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
    if let PreviewPhase::Showing { item, held } = cx.global::<Runtime>().scheduler.preview.clone() {
        show_preview(item, held, false, cx);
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
        sticky_store::mutate_deferred(cx, |s| {
            s.migrate_legacy_capsules(DockSide::from_pref(&p.sticky_dock), p.sticky_y, p.sticky_opacity, p.sticky_on_top);
            if s.capsules.is_empty() {
                s.ensure_master_capsule(DockSide::from_pref(&p.sticky_dock), p.sticky_opacity, p.sticky_on_top, s.rail_anchor.clone());
            }
            for c in &mut s.capsules { c.hidden = false; }
        });
        if sync_all_capsules(cx) { notify_workspace_views(cx); }
    }
}

pub fn hide_all_capsules(cx: &mut App) {
    dispatch(Event::AllHidden, cx);
    let handles: Vec<_> = cx.global_mut::<Runtime>().pills.drain().map(|(_, h)| h).collect();
    for h in handles {
        let _ = h.update(cx, |_, w, _| w.remove_window());
    }
    sticky_store::mutate_deferred(cx, |s| {
        for c in &mut s.capsules { c.hidden = true; }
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

pub fn open_overview(menu: bool, cx: &mut App) {
    open_capsule_preview(MASTER_CAPSULE_ID, menu, true, cx);
}

pub fn open_capsule_preview(capsule_id: &str, menu: bool, focus: bool, cx: &mut App) {
    if capsule_id == MASTER_CAPSULE_ID {
        if !ensure_master_visible(cx) { return; }
    } else if !cx.global::<Runtime>().pills.contains_key(capsule_id) && !sync_all_capsules(cx) {
        return;
    }
    let Some(h) = cx.global::<Runtime>().pills.get(capsule_id).copied() else { return };
    let Ok(item) = h.update(cx, |v, w, _| v.capsule_target(w)) else { return };
    dispatch(Event::OpenExplicit { item, held: true }, cx);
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
/// cleanly packed below `near_capsule_id` (or Master), immediately opening its preview for typing.
pub fn create_new_note_capsule(near_capsule_id: Option<&str>, cx: &mut App) {
    init(cx);
    match sticky_store::create_sticky_note(None, None, cx) {
        Ok(doc_id) => {
            add_note_capsule(&doc_id, near_capsule_id, true, cx);
        }
        Err(e) => report_error(&e.to_string(), cx),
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
    let ref_id = near_capsule_id.unwrap_or(MASTER_CAPSULE_ID);
    let (dock, anchor) = cx.global::<Runtime>().pills.get(ref_id).copied()
        .and_then(|h| h.read(cx).ok().map(|v| {
            let next_y = (v.rect.y + EDGE_WIN_H + EDGE_STACK_GAP).min((v.display.area.height - EDGE_WIN_H).max(0.));
            let next_x = if v.dock == DockSide::Float { v.rect.x } else { 0. };
            (v.dock, Some(v.display.anchor(RectF { x: next_x, y: next_y, w: v.rect.w, h: v.rect.h })))
        }))
        .unwrap_or_else(|| (DockSide::from_pref(&p.sticky_dock), None));

    let cid = sticky_store::note_capsule_id(doc_id);
    sticky_store::mutate_deferred(cx, |s| {
        if !s.is_pinned(doc_id) {
            s.pin(doc_id.to_string(), p.sticky_opacity, p.sticky_on_top).mode = StickyDisplayMode::Docked;
        }
        s.upsert_note_capsule(doc_id.to_string(), dock, anchor, p.sticky_opacity, p.sticky_on_top);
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

pub fn set_capsule_dock(capsule_id: &str, dock: DockSide, cx: &mut App) {
    let id = capsule_id.to_string();
    let float_fallback = (dock == DockSide::Float).then(|| {
        on_top::active_or_cursor_display(cx).map(|d| {
            let r = RectF { x: (d.area.width - FLOAT_PILL_W) / 2., y: 80., w: FLOAT_PILL_W, h: FLOAT_PILL_H };
            d.anchor(r)
        })
    }).flatten();
    sticky_store::mutate_deferred(cx, |s| {
        if let Some(c) = s.capsule_mut(&id) {
            c.dock = dock;
            if dock == DockSide::Float && c.anchor.is_none() {
                c.anchor = float_fallback;
            }
        }
    });
    if capsule_id == MASTER_CAPSULE_ID {
        let mut p = settings::prefs();
        p.sticky_dock = dock.as_pref().into();
        settings::save_deferred(p, cx);
    }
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
            Effect::ShowOrRetarget { item, held, animate_in } => {
                if !show_preview(item, held, animate_in, cx) { dispatch(Event::EscapePressed, cx); }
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
    if let Some(h) = rt.preview {
        let _ = h.update(cx, |v, w, _| {
            v.on_hidden();
            on_top::set_window_visible(w, false);
        });
    }
}

fn show_preview(item: CapsuleTarget, held: bool, animate_in: bool, cx: &mut App) -> bool {
    if let Target::Note(id) = &item.target { sticky_content::ensure(id, cx); }
    let Some(pill) = cx.global::<Runtime>().pills.get(item.capsule_id.as_ref()).copied() else { return false };
    let Ok((d, rect, side)) = pill.update(cx, |v, _, _| v.placement()) else { return false };
    if rect.w < 1. || rect.h < 1. { return false; }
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
    let (note_h, master_h) = cx.try_global::<Runtime>()
        .map_or((None, None), |rt| (rt.pills.get(&cid).copied(), rt.pills.get(MASTER_CAPSULE_ID).copied()));
    if let Some(h) = note_h { let _ = h.update(cx, |_, _, cx| cx.notify()); }
    if let Some(h) = master_h { let _ = h.update(cx, |_, _, cx| cx.notify()); }
}

pub fn refresh_labels(cx: &mut App) {
    if let Some(rt) = cx.try_global::<Runtime>() {
        let pills: Vec<_> = rt.pills.values().copied().collect();
        let cards: Vec<_> = rt.cards.values().copied().collect();
        for h in pills { let _ = h.update(cx, |_, _, cx| cx.notify()); }
        for h in cards { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
        invalidate_preview(cx);
    }
}

pub fn refresh_doc(id: &str, cx: &mut App) {
    sticky_content::refresh_doc(id, cx);
    let id = id.to_string();
    cx.defer(move |cx| {
        if let Some(rt) = cx.try_global::<Runtime>() {
            if let Some(h) = rt.cards.get(&id).copied() { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
            refresh_pill_for_doc(&id, cx);
            invalidate_preview(cx);
        }
    });
}

pub fn refresh(cx: &mut App) {
    let p = settings::prefs();
    sticky_store::mutate_deferred(cx, |s| {
        if let Some(m) = s.capsule_mut(MASTER_CAPSULE_ID) {
            m.dock = DockSide::from_pref(&p.sticky_dock);
            m.opacity = p.sticky_opacity;
            m.on_top = p.sticky_on_top;
        }
    });
    if rail_visible(cx) { sync_all_capsules(cx); }
    if let Some(rt) = cx.try_global::<Runtime>() {
        let cards: Vec<_> = rt.cards.values().copied().collect();
        let preview = rt.preview;
        for h in cards { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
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
    if rail_visible(cx) { sync_all_capsules(cx); }
    queue_changed(cx);
}

pub fn maybe_auto_open(cx: &mut App) {
    init(cx);
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return; }
    let p = settings::prefs();
    let has_visible_caps = sticky_store::with_state(cx, |s| s.capsules.iter().any(|c| !c.hidden) || !s.pinned.is_empty());
    if (p.sticky_auto_open || has_visible_caps) && sync_all_capsules(cx)
        && p.sticky_auto_open && p.sticky_pinned && !p.sticky_collapsed
    {
        open_capsule_preview(MASTER_CAPSULE_ID, false, false, cx);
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
    if let Some(rt) = cx.try_global::<Runtime>() {
        for h in rt.cards.values().copied().collect::<Vec<_>>() {
            let _ = h.update(cx, |v, w, cx| v.finish_geometry(w, cx));
        }
    }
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

/// Fold a desktop StickyCard into its own independent Note Capsule on the nearest edge of its monitor.
pub fn fold_card(id: &str, cx: &mut App) {
    init(cx);
    if !is_pinned_to_desktop(id, cx) { return; }
    let mut card_edge: Option<(DockSide, sticky_store::MonitorAnchor)> = None;
    if let Some(h) = cx.global_mut::<Runtime>().cards.remove(id) {
        let _ = h.update(cx, |v, w, cx| {
            v.capture_geometry(w, cx);
            if let Some((d, rect)) = on_top::window_anchor_on_display(w, cx) {
                let center_x = rect.x + rect.w / 2.;
                let dock = if center_x < d.area.width / 2. { DockSide::Left } else { DockSide::Right };
                let y = (rect.y + 12.).clamp(0., (d.area.height - EDGE_WIN_H).max(0.));
                let pill = scheduler::pill_rect(d.area, dock, 0., y);
                card_edge = Some((dock, d.anchor(pill)));
            }
            w.remove_window();
        });
    }
    let p = settings::prefs();
    let (opacity, on_top_flag) = sticky_store::with_state(cx, |s| {
        s.get_pinned(id).map_or((p.sticky_opacity, p.sticky_on_top), |pin| (pin.opacity, pin.on_top))
    });
    sticky_store::mutate_deferred(cx, |s| {
        if let Some(pin) = s.get_pinned_mut(id) { pin.mode = StickyDisplayMode::Docked; }
        let (dock, anchor) = match card_edge {
            Some((d, a)) => (d, Some(a)),
            None => (DockSide::from_pref(&p.sticky_dock), None),
        };
        s.upsert_note_capsule(id.to_string(), dock, anchor, opacity, on_top_flag);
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
    }
    sticky_store::mutate(cx, |s| s.desktop_hidden = hidden);
    if !hidden { restore_cards(cx); }
    queue_changed(cx);
}

pub fn toggle_desktop_stickies_visible(cx: &mut App) { set_desktop_stickies_hidden(!desktop_stickies_hidden(cx), cx); }

fn restore_cards(cx: &mut App) {
    if sticky_store::with_state(cx, |s| s.pinned.is_empty()) { return; }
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

/// Sleek edge-docked micro-tab (8×44 resting, peeking to 11×44 on hover/active) shared by
/// live capsules and 组件库.
pub fn edge_micro_tab(id: impl Into<ElementId>, dock: DockSide, accent: Hsla, urgent_dot: Option<Hsla>, peek: f32, opacity_pct: u8) -> Stateful<Div> {
    let dark = crate::theme::dark();
    let op = (f32::from(opacity_pct.clamp(55, 100)) / 100.).max(0.88);
    let body: Hsla = alpha(rgb(if dark { 0x23201E } else { 0x2C2724 }).into(), op);
    let w = EDGE_TAB_W + (EDGE_TAB_PEEK_W - EDGE_TAB_W) * peek.clamp(0., 1.);
    let base = div().id(id).w(px(w)).h(px(EDGE_TAB_H)).overflow_hidden()
        .bg(body).border_1().border_color(alpha(rgb(0xFFFFFF).into(), 0.16))
        .flex().flex_col().items_center().justify_center().gap(px(3.)).cursor_pointer();
    let base = match dock {
        DockSide::Left => base.rounded_r(px(6.)).border_l_0(),
        _ => base.rounded_l(px(6.)).border_r_0(),
    };
    base
        .children(urgent_dot.map(|c| div().size(px(3.5)).rounded_full().bg(c)))
        .child(div().w(px(3.)).h(px(if urgent_dot.is_some() { 16. } else { 20. })).rounded_full().bg(accent))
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
    pill
        .child(if is_bar {
            div().w(px(3.)).h(px(12.)).flex_none().rounded_full().bg(accent)
        } else {
            div().size(px(6.)).flex_none().rounded_full().bg(accent)
        })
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
        let (accent, is_bar, label, count, urgent_dot) = match &self.kind {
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
                let accent = status_tone_color(tone, self.dock != DockSide::Float);
                (accent, false, label, master.pending.len(), None)
            }
            CapsuleKind::Note { doc_id } => {
                let (bar, _) = sticky_accent(doc_id, dark);
                let cached = sticky_content::card(doc_id, cx);
                let (title, deadline, pending) = cached.as_ref().map_or_else(
                    || (tr("便签", "Sticky").to_string(), None, 0),
                    |c| (c.title.clone(), c.deadline.map(|d| d.expire), c.pending),
                );
                let urgent_dot = match deadline {
                    Some(t) if t < now_ms => Some(status_tone_color(StatusTone::Urgent, self.dock != DockSide::Float)),
                    Some(t) if tasks::local_day(t) <= today => Some(status_tone_color(StatusTone::Today, self.dock != DockSide::Float)),
                    _ => None,
                };
                (bar, true, title, pending, urgent_dot)
            }
        };

        let capsule_id_right = self.capsule_id.clone();
        let capsule_id_key = self.capsule_id.clone();
        let instance = window.window_handle().window_id().as_u64();
        let enter_item = self.capsule_target(window);
        let leave_cid = Arc::<str>::from(self.capsule_id.as_str());

        let inner = if self.dock == DockSide::Float {
            div().size_full().p(px(FLOAT_SHADOW_PAD)).flex().items_center().justify_center()
                .child(floating_pill("capsule-pill-face", accent, is_bar, label, count, urgent_dot, is_active, self.opacity))
        } else {
            let align = if self.dock == DockSide::Left { JustifyContent::Start } else { JustifyContent::End };
            let mut wrap = div().size_full().flex().items_center();
            wrap.style().justify_content = Some(align);
            wrap.child(edge_micro_tab("capsule-pill-face", self.dock, accent, urgent_dot, self.peek, self.opacity))
        };

        div().id("capsule-pill-root").size_full().overflow_hidden().track_focus(&self.focus)
            .on_hover(cx.listener(move |v, enter: &bool, window, cx| {
                v.hovered = *enter;
                if v.dock != DockSide::Float { v.update_peek_target(*enter, window, cx); }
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
            .on_mouse_down(MouseButton::Right, cx.listener(move |_, _, _, cx| {
                let cid = capsule_id_right.clone();
                cx.defer(move |cx| open_capsule_preview(&cid, true, true, cx));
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

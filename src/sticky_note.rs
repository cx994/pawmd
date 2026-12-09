use crate::capsule_preview::CapsulePreviewView;
use crate::capsule_scheduler::{self as scheduler, CapsuleScheduler, DockSide, Effect, Event, PreviewState, RailLayout, RectF, Target, MASTER_H, PAGER_H, RETRACTED_H, RETRACTED_W, SLOT_H};
use crate::design::{Button, ButtonSize, alpha, color, icon};
use crate::on_top::{self, DisplayArea};
use crate::settings::{self, tr};
use crate::sticky_card::StickyCardView;
use crate::sticky_content;
use crate::sticky_store::{self, StickyDisplayMode};
use crate::ui::TitleBarExt;
use fdl_core::tasks::{self, HOUR_MS, MINUTE_MS};
use gpui::{prelude::FluentBuilder, *};
use std::{collections::HashMap, sync::Arc, time::Duration};

#[derive(Default)]
struct Runtime {
    rail: Option<WindowHandle<StickyNoteView>>,
    preview: Option<WindowHandle<CapsulePreviewView>>,
    cards: HashMap<String, WindowHandle<StickyCardView>>,
    scheduler: CapsuleScheduler,
    timer: Option<Task<()>>,
    error: Option<String>,
}
impl Global for Runtime {}

impl Runtime {
    fn closed(&mut self, id: WindowId) -> Option<Event> {
        self.cards.retain(|_, handle| window_id(*handle) != id);
        if self.rail.is_some_and(|h| window_id(h) == id) {
            self.rail = None;
            return Some(Event::RailHidden);
        }
        if self.preview.is_some_and(|h| window_id(h) == id) {
            self.preview = None;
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

pub struct StickyNoteView {
    display: DisplayArea,
    layout: RailLayout,
    dock: DockSide,
    anchor: (f32, f32),
    requested: Option<(DisplayId, RectF)>,
    programmatic_until: Option<web_time::Instant>,
    settling: Option<Task<()>>,
    receipt: Option<String>,
    receipt_timer: Option<Task<()>>,
    focus: FocusHandle,
    selection: usize,
    _bounds: Subscription,
}

impl StickyNoteView {
    fn new(display: DisplayArea, layout: RailLayout, dock: DockSide, anchor: (f32, f32), window: &mut Window, cx: &mut Context<Self>) -> Self {
        on_top::make_sticky_surface(window);
        on_top::set_bounds_on_display(window, &display, layout.rect, cx);
        on_top::set(window, settings::prefs().sticky_on_top);
        let requested = Some((display.id(), layout.rect));
        let programmatic_until = Some(web_time::Instant::now() + Duration::from_millis(240));
        let bounds = cx.observe_window_bounds(window, |v, window, cx| {
            let Some((display, rect)) = on_top::window_anchor_on_display(window, cx) else { return; };
            if v.requested.is_some_and(|(id, r)| id == display.id() && r.near(rect)) { return; }
            if v.programmatic_until.is_some_and(|t| web_time::Instant::now() < t) && !on_top::primary_mouse_down() { return; }
            v.begin_settle(window, cx);
        });
        window.on_window_should_close(cx, |window, cx| {
            let id = window.window_handle().window_id();
            cx.defer(move |cx| {
                if cx.try_global::<Runtime>().and_then(|r| r.rail).is_some_and(|h| window_id(h) == id) { hide_rail(cx); }
            });
            false
        });
        Self { display, layout, dock, anchor, requested, programmatic_until, settling: None, receipt: None, receipt_timer: None,
            focus: cx.focus_handle(), selection: 0, _bounds: bounds }
    }

    fn begin_settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settling.is_some() { return; }
        cx.defer(|cx| dispatch(Event::DragStarted, cx));
        self.settling = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(24)).await;
                if !on_top::primary_mouse_down() { break; }
            }
            let _ = this.update_in(cx, |v, window, cx| {
                v.settle(window, cx);
                cx.defer(|cx| dispatch(Event::DragEnded, cx));
            });
        }));
    }

    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settling = None;
        let Some((d, current)) = on_top::window_anchor_on_display(window, cx) else { return };
        let (dock, x, y) = scheduler::snap_after_drag(d.area, current);
        self.display = d;
        self.dock = dock;
        self.anchor = (x, y);
        let mut p = settings::prefs();
        p.sticky_dock = dock.as_pref().into();
        p.sticky_y = y;
        p.sticky_bounds = Some(self.display.legacy_bounds(RectF { x, y, ..current }));
        let _ = settings::save(&p);
        let anchor = self.display.anchor(RectF { x, y, ..current });
        sticky_store::mutate_deferred(cx, |s| s.rail_anchor = Some(anchor));
        self.apply_layout(window, cx);
    }

    fn move_to_display(&mut self, d: DisplayArea, window: &mut Window, cx: &mut Context<Self>) {
        let clamped_y = self.anchor.1.clamp(0., (d.area.height - RETRACTED_H).max(0.));
        let clamped_x = self.anchor.0.clamp(0., (d.area.width - 188.).max(0.));
        self.display = d;
        self.anchor = (clamped_x, clamped_y);
        self.apply_layout(window, cx);
        let rect = self.layout.rect;
        let mut p = settings::prefs();
        p.sticky_y = rect.y;
        p.sticky_bounds = Some(self.display.legacy_bounds(rect));
        let _ = settings::save(&p);
        let anchor = self.display.anchor(rect);
        sticky_store::mutate_deferred(cx, |s| s.rail_anchor = Some(anchor));
    }

    fn refresh_display(&mut self, cx: &App) {
        if let Some(fresh) = on_top::display_by_id(self.display.id(), cx) {
            self.display = fresh;
        } else if let Some(fallback) = on_top::active_or_cursor_display(cx) {
            self.display = fallback;
        }
    }

    fn apply_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (total, folded) = sticky_store::with_state(cx, |s| (s.pinned.len(), s.rail_folded));
        let (w, h) = rail_dims(self.dock, total, folded);
        self.layout = scheduler::rail_layout_sized(self.display.area, self.dock, self.anchor.1, self.anchor.0,
            total, folded, w, h);
        let next = self.layout.rect;
        if !on_top::window_anchor_on_display(window, cx).is_some_and(|(d, rect)| d.id() == self.display.id() && rect.near(next)) {
            self.requested = Some((self.display.id(), next));
            self.programmatic_until = Some(web_time::Instant::now() + Duration::from_millis(240));
            on_top::set_bounds_on_display(window, &self.display, next, cx);
        }
        cx.notify();
    }

    fn placement(&self, target: &Target, cx: &App) -> (DisplayArea, RectF, f32) {
        let first = cx.global::<Runtime>().scheduler.first_visible;
        let index = match target {
            Target::Master => 0,
            Target::Note(id) => sticky_store::with_state(cx, |s| {
                s.pinned.iter().position(|p| p.doc_id == id.as_ref())
                    .and_then(|i| i.checked_sub(first)).filter(|i| *i < self.layout.visible_slots).map_or(0, |i| i + 1)
            }),
        };
        let rail = self.layout.rect;
        let rect = scheduler::preview_rect(self.display.area, rail, self.layout.slot(index), self.dock, 350., 404.);
        let facing = if rect.x >= rail.x + rail.w { 1. } else { -1. };
        (DisplayArea::new(self.display.display.clone()), rect, facing)
    }
}

fn rail_dims(dock: DockSide, total: usize, folded: bool) -> (f32, f32) {
    if folded && dock != DockSide::Float { (RETRACTED_W, RETRACTED_H) }
    else if folded { (152., MASTER_H) }
    else if total > 0 { (208., MASTER_H) }
    else { (188., MASTER_H) }
}

/// Crisp, high-contrast floating surface background and rim border that stay legible over both white and dark desktop windows.
pub fn surface_chrome(opacity_pct: u8) -> (Hsla, Hsla) {
    let dark = crate::theme::dark();
    let raw = f32::from(opacity_pct.clamp(55, 100)) / 100.;
    let op = if raw >= 0.80 { 0.94 + (raw - 0.80) * 0.30 } else { raw };
    let bg = if dark {
        alpha(rgb(0x1E1D1B).into(), op.min(1.))
    } else {
        alpha(rgb(0xFCFBFA).into(), op.min(1.))
    };
    let rim = if dark {
        alpha(rgb(0xFFFFFF).into(), 0.16)
    } else {
        alpha(rgb(0x18181B).into(), 0.15)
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

fn ensure_rail(cx: &mut App) -> bool {
    init(cx);
    if cx.global::<Runtime>().rail.is_some() { return true; }
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return false; }
    let p = settings::prefs();
    let (n, folded, saved) = sticky_store::with_state(cx, |s| (s.pinned.len(), s.rail_folded, s.rail_anchor.clone()));
    let Some(d) = on_top::resolve_display(cx, saved.as_ref(), p.sticky_bounds) else { return false };
    let matched = saved.filter(|a| d.anchor(RectF::default()).display_uuid == a.display_uuid);
    let (x, y) = matched.map(|a| (a.x, a.y)).unwrap_or_else(|| p.sticky_bounds.map_or((0., p.sticky_y), |b| d.legacy_local(b)));
    let dock = DockSide::from_pref(&p.sticky_dock);
    let (w, h) = rail_dims(dock, n, folded);
    let layout = scheduler::rail_layout_sized(d.area, dock, y, x, n, folded, w, h);
    match cx.open_window(popup(&d, layout.rect, false), |window, cx| cx.new(|cx| StickyNoteView::new(d, layout, dock, (x, y), window, cx))) {
        Ok(h) => {
            let rt = cx.global_mut::<Runtime>();
            rt.rail = Some(h);
            rt.scheduler.rail_instance = window_id(h).as_u64();
            true
        }
        Err(e) => { report_error(&e.to_string(), cx); false }
    }
}

pub fn toggle(cx: &mut App) {
    if cx.try_global::<Runtime>().is_some_and(|r| r.rail.is_some()) { hide_rail(cx); }
    else if ensure_rail(cx) { notify_workspace_views(cx); }
}

pub fn hide_rail(cx: &mut App) {
    dispatch(Event::RailHidden, cx);
    if let Some(h) = cx.global_mut::<Runtime>().rail.take() {
        let _ = h.update(cx, |_, w, _| w.remove_window());
        notify_workspace_views(cx);
    }
}

pub fn open_overview(menu: bool, cx: &mut App) {
    if !ensure_rail(cx) { return; }
    dispatch(Event::OpenExplicit { target: Target::Master, held: false }, cx);
    if let Some(h) = cx.global::<Runtime>().preview {
        let _ = h.update(cx, |v, w, cx| {
            if menu { v.open_menu(cx); }
            w.activate_window();
            v.focus(w, cx);
        });
    }
}

pub fn rail_display_id(cx: &App) -> Option<DisplayId> {
    let h = cx.try_global::<Runtime>()?.rail?;
    h.read(cx).ok().map(|v| v.display.id())
}

pub fn move_rail_to_display(id: DisplayId, cx: &mut App) {
    let Some(d) = on_top::display_by_id(id, cx) else { return };
    let Some(h) = cx.try_global::<Runtime>().and_then(|r| r.rail) else { return };
    let _ = h.update(cx, |v, w, cx| v.move_to_display(d, w, cx));
    update_rail(cx);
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
            Effect::ShowOrRetarget { target, held } => {
                if !show_preview(target, held, cx) { dispatch(Event::EscapePressed, cx); }
            }
            Effect::DismissPreview => {
                if let Some(h) = cx.global_mut::<Runtime>().preview.take() {
                    let _ = h.update(cx, |_, w, _| w.remove_window());
                }
            }
            Effect::ArmTimer { ticket, delay_ms } => {
                let task = cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_millis(delay_ms)).await;
                    cx.update(|cx| dispatch(Event::TimerFired { ticket }, cx));
                });
                cx.global_mut::<Runtime>().timer = Some(task);
            }
            Effect::CancelTimer => { cx.global_mut::<Runtime>().timer = None; }
            Effect::InvalidateRail => update_rail(cx),
            Effect::InvalidatePreview => invalidate_preview(cx),
        }
    }
}

fn show_preview(target: Target, held: bool, cx: &mut App) -> bool {
    if let Target::Note(id) = &target { sticky_content::ensure(id, cx); }
    let Some(rail) = cx.global::<Runtime>().rail else { return false };
    let Ok((d, rect, facing)) = rail.update(cx, |v, _, cx| v.placement(&target, cx)) else { return false };
    if rect.w < 1. || rect.h < 1. { return false; }
    cx.global_mut::<Runtime>().scheduler.toward_preview = facing;
    if let Some(h) = cx.global::<Runtime>().preview {
        if h.update(cx, |v, w, cx| v.retarget(target.clone(), held, &d, rect, w, cx)).is_ok() { return true; }
        cx.global_mut::<Runtime>().preview = None;
    }
    match cx.open_window(popup(&d, rect, false), |w, cx| cx.new(|cx| CapsulePreviewView::new(target, held, &d, rect, w, cx))) {
        Ok(h) => {
            let rt = cx.global_mut::<Runtime>();
            rt.preview = Some(h);
            rt.scheduler.preview_instance = window_id(h).as_u64();
            true
        }
        Err(e) => { report_error(&e.to_string(), cx); false }
    }
}

pub fn invalidate_preview(cx: &mut App) {
    if let Some(h) = cx.try_global::<Runtime>().and_then(|r| r.preview) {
        let held = matches!(cx.global::<Runtime>().scheduler.preview, PreviewState::Showing { held: true, .. });
        let _ = h.update(cx, |v, w, cx| v.invalidate(held, w, cx));
    }
}

fn update_rail(cx: &mut App) {
    if let Some(h) = cx.try_global::<Runtime>().and_then(|r| r.rail) {
        if let Ok(visible) = h.update(cx, |v, w, cx| {
            if v.settling.is_none() { v.apply_layout(w, cx); }
            v.layout.visible_slots
        }) {
            let total = sticky_store::with_state(cx, |s| s.pinned.len());
            let first = &mut cx.global_mut::<Runtime>().scheduler.first_visible;
            *first = (*first).min(total.saturating_sub(visible));
        }
        if let PreviewState::Showing { target, held } = cx.global::<Runtime>().scheduler.preview.clone() {
            show_preview(target, held, cx);
        }
    }
}

pub fn show_receipt(text: String, cx: &mut App) -> bool {
    if let Some(h) = cx.try_global::<Runtime>().and_then(|r| r.rail) {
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

pub fn refresh_labels(cx: &mut App) {
    if let Some(rt) = cx.try_global::<Runtime>() {
        let rail = rt.rail;
        let cards = rt.cards.values().copied().collect::<Vec<_>>();
        if let Some(h) = rail { let _ = h.update(cx, |_, _, cx| cx.notify()); }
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
            if let Some(h) = cx.global::<Runtime>().rail { let _ = h.update(cx, |_, _, cx| cx.notify()); }
            invalidate_preview(cx);
        }
    });
}

pub fn refresh(cx: &mut App) {
    if let Some(h) = cx.try_global::<Runtime>().and_then(|r| r.rail) {
        let p = settings::prefs();
        let _ = h.update(cx, |v, w, cx| {
            v.refresh_display(cx);
            v.dock = DockSide::from_pref(&p.sticky_dock);
            on_top::set(w, p.sticky_on_top);
            cx.notify();
        });
        update_rail(cx);
    }
    if let Some(rt) = cx.try_global::<Runtime>() {
        let cards = rt.cards.values().copied().collect::<Vec<_>>();
        let preview = rt.preview;
        for h in cards { let _ = h.update(cx, |v, _, cx| v.invalidate(cx)); }
        if let Some(h) = preview { let _ = h.update(cx, |_, w, _| on_top::set(w, settings::prefs().sticky_on_top)); }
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
        let ids = sticky_store::with_state(cx, |s| s.pinned.iter().map(|p| p.doc_id.clone()).collect::<Vec<_>>());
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
    queue_changed(cx);
}

pub fn maybe_auto_open(cx: &mut App) {
    init(cx);
    if crate::devtools::scripted() || cfg!(target_family = "wasm") { return; }
    sticky_store::mutate_in_memory(cx, |s| s.rail_folded = true);
    let p = settings::prefs();
    if (p.sticky_auto_open || sticky_store::with_state(cx, |s| !s.pinned.is_empty())) && ensure_rail(cx)
        && p.sticky_auto_open && p.sticky_pinned && !p.sticky_collapsed
    {
        dispatch(Event::OpenExplicit { target: Target::Master, held: true }, cx);
    }
}

pub fn is_pinned_to_desktop(id: &str, cx: &App) -> bool { sticky_store::with_state(cx, |s| s.is_pinned(id)) }
pub fn desktop_stickies_hidden(cx: &App) -> bool { sticky_store::with_state(cx, |s| s.desktop_hidden) }
pub fn rail_visible(cx: &App) -> bool { cx.try_global::<Runtime>().is_some_and(|r| r.rail.is_some()) }

fn report_error(error: &str, cx: &mut App) {
    log::error!("desktop stickies: {error}");
    cx.global_mut::<Runtime>().error = Some(settings::diagnostic(error));
    if let Some(h) = cx.global::<Runtime>().rail { let _ = h.update(cx, |_, _, cx| cx.notify()); }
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
        rail_display_id(cx)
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
    sticky_store::mutate(cx, |s| {
        if !s.is_pinned(id) { s.pin(id.to_string(), p.sticky_opacity, p.sticky_on_top).mode = StickyDisplayMode::Docked; }
    });
    sticky_content::ensure(id, cx);
    ensure_rail(cx);
    true
}

pub fn dock_sticky(id: &str, cx: &mut App) {
    if add_desktop_pin(id, cx) { queue_changed(cx); }
}

pub fn pin_to_desktop(id: String, cx: &mut App) -> bool {
    if !add_desktop_pin(&id, cx) { return false; }
    let opened = open_card(&id, true, cx);
    if opened {
        let was_hidden = desktop_stickies_hidden(cx);
        sticky_store::mutate(cx, |s| {
            if let Some(p) = s.get_pinned_mut(&id) { p.mode = StickyDisplayMode::PoppedOut; }
            s.desktop_hidden = false;
        });
        if was_hidden { restore_cards(cx); }
    }
    queue_changed(cx);
    opened
}

fn queue_changed(cx: &mut App) {
    update_rail(cx);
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

pub fn fold_card(id: &str, cx: &mut App) {
    init(cx);
    if !is_pinned_to_desktop(id, cx) || !ensure_rail(cx) { return; }
    if let Some(h) = cx.global_mut::<Runtime>().cards.remove(id) {
        let _ = h.update(cx, |v, w, cx| {
            v.capture_geometry(w, cx);
            w.remove_window();
        });
    }
    sticky_store::mutate_deferred(cx, |s| if let Some(p) = s.get_pinned_mut(id) { p.mode = StickyDisplayMode::Docked; });
    let (folded, pos) = sticky_store::with_state(cx, |s| (s.rail_folded, s.pinned.iter().position(|p| p.doc_id == id).unwrap_or(0)));
    if folded { show_receipt(tr("已收回胶囊", "Docked in capsule").into(), cx); }
    else {
        let rail = cx.global::<Runtime>().rail;
        if let Some(h) = rail && let Ok(visible) = h.update(cx, |v, _, _| v.layout.visible_slots) {
            let rt = cx.global_mut::<Runtime>();
            let first = &mut rt.scheduler.first_visible;
            if pos < *first { *first = pos; }
            else if pos >= *first + visible { *first = (pos + 1).saturating_sub(visible); }
        }
    }
    queue_changed(cx);
}

fn remove_runtime_pin(id: &str, cx: &mut App) {
    close_card(id, false, cx);
    sticky_content::evict(id, cx);
    dispatch(Event::TargetRemoved(Target::Note(Arc::from(id))), cx);
}

pub fn unpin_from_desktop(id: &str, cx: &mut App) {
    init(cx);
    sticky_store::mutate(cx, |s| { s.unpin(id); });
    remove_runtime_pin(id, cx);
    queue_changed(cx);
}

pub fn clear_collection_pins(ids: &std::collections::HashSet<&str>, cx: &mut App) -> bool {
    if ids.is_empty() { return false; }
    init(cx);
    let removed = sticky_store::mutate(cx, |s| s.reconcile(true, |id| ids.contains(id)));
    for id in &removed { remove_runtime_pin(id, cx); }
    if !removed.is_empty() { notify_workspace_views(cx); }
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
    for p in &pins { sticky_content::ensure(&p.doc_id, cx); }
    if !desktop_stickies_hidden(cx) {
        for p in pins.into_iter().filter(|p| p.mode == StickyDisplayMode::PoppedOut) { open_card(&p.doc_id, false, cx); }
    }
}

fn toggle_queue(cx: &mut App) {
    let folded = sticky_store::mutate_deferred(cx, |s| { s.rail_folded = !s.rail_folded; s.rail_folded });
    dispatch(Event::QueueToggled { folded }, cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SlotState { OnDesktop, Hidden, Docked }

impl SlotState {
    pub fn label(self) -> &'static str {
        match self {
            Self::OnDesktop => tr("已在桌面", "On desktop"),
            Self::Hidden => tr("已暂时隐藏", "Hidden"),
            Self::Docked => tr("已收回胶囊", "In capsule"),
        }
    }
    pub fn glyph(self) -> &'static str {
        match self { Self::OnDesktop => "layer-front", Self::Hidden => "minus", Self::Docked => "sticky-note" }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StatusTone { Receipt, Urgent, Today, Idle }

/// Single status-tone decision shared by the retracted pill, expanded capsule
/// header, and note slots: amber only for due-today, red only for overdue/error.
pub fn status_tone(receipt: bool, urgent: bool, due_today: bool) -> StatusTone {
    if receipt { StatusTone::Receipt }
    else if urgent { StatusTone::Urgent }
    else if due_today { StatusTone::Today }
    else { StatusTone::Idle }
}

pub fn status_tone_color(tone: StatusTone, on_dark_pill: bool) -> Hsla {
    match tone {
        // Tailwind green-500: distinct save/receipt confirmation on both light surface and dark pill.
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

pub fn slot_row(id: impl Into<ElementId>, doc_id: &str, title: String, deadline: Option<i64>, pending: usize, state: SlotState, selected: bool) -> Stateful<Div> {
    let dark = crate::theme::dark();
    let g = crate::design::geo();
    let (accent, _) = sticky_accent(doc_id, dark);
    let now_ms = crate::time::now_ms() as i64;
    let today = fdl_core::tasks::local_day(now_ms);
    let urgent_dot = match deadline {
        Some(t) if t < now_ms => Some(status_tone_color(StatusTone::Urgent, false)),
        Some(t) if fdl_core::tasks::local_day(t) <= today => Some(status_tone_color(StatusTone::Today, false)),
        _ => None,
    };
    div().id(id).w_full().h(px(SLOT_H)).px(px(6.)).py(px(3.)).flex_none().flex().items_center().cursor_default()
        .child(
            div().w_full().h_full().px(px(7.)).rounded(px(8.)).flex().items_center().gap(px(7.))
                .text_size(px(g.text_xs)).when(selected, |d| d.bg(color::accent_hover())).hover(|d| d.bg(color::accent_hover()))
                .child(div().w(px(3.)).h(px(14.)).flex_none().rounded_full().bg(accent))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .children(urgent_dot.map(|c| div().size(px(5.)).flex_none().rounded_full().bg(c)))
                .when(pending > 0, |d| d.child(crate::design::Badge::new(pending.to_string())))
                .child(icon(state.glyph(), 12., color::muted_foreground())),
        )
}

pub fn retracted_pill(id: impl Into<ElementId>, tone: StatusTone) -> Stateful<Div> {
    let dark = crate::theme::dark();
    let body = if dark { rgb(0x23201E) } else { rgb(0x2C2724) };
    let glow = status_tone_color(tone, true);
    div().id(id).w(px(RETRACTED_W)).h(px(RETRACTED_H)).rounded_full().overflow_hidden()
        .bg(body).border_1().border_color(alpha(rgb(0xFFFFFF).into(), 0.16))
        .flex().flex_col().items_center().justify_center().cursor_default()
        .child(div().w(px(10.)).h(px(22.)).rounded_full().bg(glow))
}

pub fn master_face(label: String, tasks: usize, folded_notes: usize, tone: StatusTone) -> Stateful<Div> {
    let g = crate::design::geo();
    let dot = status_tone_color(tone, false);
    div().id("capsule-master-face").min_w_0().flex_1().h(px(28.)).px(px(6.)).rounded(px(8.))
        .flex().items_center().gap(px(5.)).text_size(px(g.text_xs)).font_weight(FontWeight::MEDIUM)
        .cursor_default().hover(|d| d.bg(color::accent_hover()))
        .child(div().w(px(5.)).h(px(11.)).flex_none().rounded_full().bg(dot))
        .when(!label.is_empty(), |d| d.child(div().flex_1().min_w_0().truncate().child(label)))
        .when(tasks > 0, |d| d.child(crate::design::Badge::new(tasks.to_string())))
        .when(folded_notes > 0, |d| d.child(div().flex().flex_none().items_center().gap(px(2.))
            .child(icon("sticky-note", 12., color::muted_foreground())).child(crate::design::Badge::new(folded_notes.to_string()))))
}

fn hover_surface(
    element: Stateful<Div>, target: Target, instance: u64, cx: &Context<StickyNoteView>,
) -> Stateful<Div> {
    let moving = target.clone();
    element.on_hover(cx.listener(move |_, enter: &bool, window, cx| {
        let p = window.mouse_position();
        let target = target.clone();
        let event = if *enter { Event::RailSlotEnter { target, instance, pointer_x: p.x.into(), pointer_y: p.y.into() } }
            else { Event::RailSlotLeave { target, instance } };
        cx.defer(move |cx| dispatch(event, cx));
    })).on_mouse_move(cx.listener(move |_, ev: &MouseMoveEvent, _, cx| {
        let event = Event::RailSlotMove { target: moving.clone(), instance, pointer_x: ev.position.x.into(), pointer_y: ev.position.y.into() };
        cx.defer(move |cx| dispatch(event, cx));
    }))
}

impl Render for StickyNoteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = settings::prefs();
        let rt = cx.global::<Runtime>();
        let instance = window.window_handle().window_id().as_u64();
        let first = rt.scheduler.first_visible;
        let master = sticky_content::master(cx);
        let now_ms = crate::time::now_ms() as i64;
        let today = fdl_core::tasks::local_day(now_ms);
        let earliest = master.pending.first().and_then(|t| t.reminder);
        let (label, urgent) = if let Some(receipt) = self.receipt.clone() { (receipt, false) }
            else if let Some(error) = rt.error.as_ref() { (error.clone(), true) }
            else if let Some(r) = earliest { compact_time_label(r.expire, r.whole_day, now_ms) }
            else if master.pending.is_empty() { (String::new(), false) }
            else { (tr("待办", "Todos").into(), false) };
        let due_today = earliest.is_some_and(|r| fdl_core::tasks::local_day(r.expire) <= today);
        let tone = status_tone(self.receipt.is_some(), urgent, due_today);
        let (total, folded, hidden, pins) = sticky_store::with_state(cx, |s| (
            s.pinned.len(), s.rail_folded, s.desktop_hidden,
            s.pinned.iter().skip(first).take(self.layout.visible_slots).map(|p| (p.doc_id.clone(), p.mode)).collect::<Vec<_>>(),
        ));
        let retracted = folded && self.dock != DockSide::Float;
        let op = f32::from(p.sticky_opacity.clamp(55, 100)) / 100.;
        if retracted {
            let dark = crate::theme::dark();
            let body: Hsla = if dark { rgb(0x23201E).into() } else { rgb(0x2C2724).into() };
            let glow = status_tone_color(tone, true);
            let drag = div().id("capsule-mini-grip").w_full().h(px(22.)).flex_none().flex().items_center().justify_center().gap(px(2.))
                .cursor_move()
                .child(div().size(px(2.5)).rounded_full().bg(alpha(rgb(0xFFFFFF).into(), 0.36)))
                .child(div().size(px(2.5)).rounded_full().bg(alpha(rgb(0xFFFFFF).into(), 0.36)));
            let drag = if cfg!(target_os = "windows") {
                drag.title_bar().on_mouse_down(MouseButton::Left, cx.listener(|v, _: &MouseDownEvent, w, cx| v.begin_settle(w, cx)))
            } else {
                drag.on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, w, cx| {
                    if ev.click_count == 1 { v.begin_settle(w, cx); w.start_window_move(); }
                }))
            };
            let core = div().id("capsule-mini-face").w_full().flex_1().flex().items_center().justify_center().pb(px(5.)).cursor_default()
                .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.defer(|cx| open_overview(true, cx))))
                .on_click(cx.listener(|v, _, w, cx| { v.selection = 0; v.focus.focus(w, cx); cx.defer(toggle_queue); }))
                .child(div().w(px(10.)).h(px(22.)).rounded_full().bg(glow));
            let core = hover_surface(core, Target::Master, instance, cx);
            return div().id("capsule-rail").size_full().rounded_full().overflow_hidden()
                .bg(alpha(body, op.max(0.88))).border_1().border_color(alpha(rgb(0xFFFFFF).into(), 0.16))
                .flex().flex_col().items_center().track_focus(&self.focus)
                .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                    match ev.keystroke.key.as_str() {
                        "enter" if ev.keystroke.modifiers.shift => cx.defer(|cx| open_overview(false, cx)),
                        "enter" => cx.defer(toggle_queue),
                        "escape" => cx.defer(|cx| dispatch(Event::EscapePressed, cx)),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(drag)
                .child(core);
        }

        let dark = crate::theme::dark();
        let (surface_bg, surface_rim) = surface_chrome(p.sticky_opacity);
        let grip_col = if dark { alpha(rgb(0xFFFFFF).into(), 0.24) } else { alpha(rgb(0x18181B).into(), 0.22) };
        let header_tint = if dark { alpha(rgb(0xFFFFFF).into(), 0.04) } else { alpha(rgb(0x18181B).into(), 0.03) };
        let grip = div().id("capsule-grip").w(px(16.)).h_full().flex_none().flex().items_center().justify_center()
            .cursor_move()
            .child(div().w(px(3.)).h(px(14.)).rounded_full().bg(grip_col));
        let grip = if cfg!(target_os = "windows") {
            grip.title_bar().on_mouse_down(MouseButton::Left, cx.listener(|v, _: &MouseDownEvent, w, cx| v.begin_settle(w, cx)))
        } else {
            grip.on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, w, cx| {
                if ev.click_count == 1 { v.begin_settle(w, cx); w.start_window_move(); }
            }))
        };
        let face = master_face(label, master.pending.len(), if folded { total } else { 0 }, tone)
            .on_click(cx.listener(|v, _, w, cx| { v.selection = 0; v.focus.focus(w, cx); cx.defer(toggle_queue); }));
        let face = hover_surface(face, Target::Master, instance, cx);
        let fold_icon = match self.dock {
            DockSide::Right => "chevron-right",
            DockSide::Left => "chevron-left",
            DockSide::Float => if folded { "chevron-down" } else { "minus" },
        };
        let visible = self.layout.visible_slots;
        let pager = self.layout.pager.then(|| {
            let paging = |delta| cx.listener(move |_, _, _, cx| cx.defer(move |cx| dispatch(Event::ScrollSlots { delta, total, max_visible: visible }, cx)));
            div().h(px(PAGER_H)).border_t_1().border_color(color::border()).px(px(6.)).flex_none().flex().items_center().justify_between()
                .child(Button::ghost("rail-prev").sized(ButtonSize::Xs).label("↑").disabled(first == 0).on_click(paging(-1)))
                .child(div().text_size(px(crate::design::geo().text_xs)).text_color(color::muted_foreground()).child(format!("+{}", total.saturating_sub(visible))))
                .child(Button::ghost("rail-next").sized(ButtonSize::Xs).label("↓").disabled(first + visible >= total).on_click(paging(1)))
        });
        let key_pins = pins.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
        let slots = pins.into_iter().enumerate().map(|(ix, (id, mode))| {
            let cache = sticky_content::card(&id, cx);
            let (title, deadline, pending) = cache.as_ref().map_or_else(|| (tr("文档暂不可用", "Document unavailable").into(), None, 0),
                |c| (c.title.clone(), c.deadline.map(|d| d.expire), c.pending));
            let state = slot_state(mode, hidden);
            let row = slot_row(("capsule-slot", first + ix), &id, title, deadline, pending, state,
                self.selection == ix + 1 && self.focus.is_focused(window));
            let row = hover_surface(row, Target::Note(Arc::from(id.as_str())), instance, cx);
            row.on_click(cx.listener(move |_, _, _, cx| { let id = id.clone(); cx.defer(move |cx| focus_or_open_sticky(id, cx)); }))
        }).collect::<Vec<_>>();
        div().id("capsule-rail").size_full().flex().flex_col().overflow_hidden().relative()
            .when(folded, |d| d.rounded_full())
            .when(!folded && self.dock == DockSide::Right, |d| d.rounded_l(px(14.)))
            .when(!folded && self.dock == DockSide::Left, |d| d.rounded_r(px(14.)))
            .when(!folded && self.dock == DockSide::Float, |d| d.rounded(px(14.)))
            .border_1().border_color(surface_rim)
            .bg(surface_bg)
            .text_color(color::foreground()).font_family(crate::theme::ui_family()).track_focus(&self.focus)
            .on_key_down(cx.listener(move |v, ev: &KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "up" if v.selection == 1 && first > 0 => cx.defer(move |cx| dispatch(Event::ScrollSlots { delta: -1, total, max_visible: visible }, cx)),
                    "up" => v.selection = v.selection.saturating_sub(1),
                    "down" if v.selection >= visible && first + visible < total && !folded =>
                        cx.defer(move |cx| dispatch(Event::ScrollSlots { delta: 1, total, max_visible: visible }, cx)),
                    "down" => v.selection = (v.selection + 1).min(visible),
                    "enter" if v.selection == 0 && ev.keystroke.modifiers.shift => cx.defer(|cx| open_overview(false, cx)),
                    "enter" if v.selection == 0 => cx.defer(toggle_queue),
                    "enter" => if let Some(id) = key_pins.get(v.selection - 1).cloned() { cx.defer(move |cx| focus_or_open_sticky(id, cx)); },
                    "escape" => cx.defer(|cx| dispatch(Event::EscapePressed, cx)),
                    _ => return,
                }
                cx.notify();
                cx.stop_propagation();
            }))
            .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                if folded || visible == 0 || total <= visible { return; }
                let y = ev.delta.pixel_delta(px(SLOT_H)).y;
                if y != px(0.) {
                    let delta = if y < px(0.) { 1 } else { -1 };
                    cx.defer(move |cx| dispatch(Event::ScrollSlots { delta, total, max_visible: visible }, cx));
                    cx.stop_propagation();
                }
            }))
            .child(div().id("capsule-master").h(px(MASTER_H)).px(px(6.)).flex_none().flex().items_center().gap(px(2.))
                .when(!slots.is_empty(), |d| d.bg(header_tint).border_b_1().border_color(color::border()))
                .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.defer(|cx| open_overview(true, cx))))
                .child(grip)
                .child(face)
                .child(Button::ghost("capsule-fold-btn").sized(ButtonSize::Xs).icon(fold_icon)
                    .on_click(cx.listener(|_, _, _, cx| cx.defer(toggle_queue))))
                .child(Button::ghost("capsule-more").sized(ButtonSize::Xs).icon("ellipsis")
                    .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| open_overview(true, cx))))))
            .children(slots).children(pager)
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

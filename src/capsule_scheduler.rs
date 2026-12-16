pub use crate::sticky_store::CapsuleDock as DockSide;
use smallvec::SmallVec;
use std::sync::Arc;

pub const HOVER_OPEN_MS: u64 = 120;
pub const LEAVE_GRACE_MS: u64 = 180;
pub const ENTER_MS: u64 = 150;
pub const RETRACT_MS: u64 = 115;
pub const RETRACT_FALLBACK_MS: u64 = RETRACT_MS + 90;
pub const PEEK_MS: u64 = 90;

pub const EDGE_SNAP_PX: f32 = 120.;
pub const EDGE_TAB_W: f32 = 10.;
pub const EDGE_TAB_PEEK_W: f32 = 13.;
pub const EDGE_TAB_H: f32 = 36.;
pub const EDGE_WIN_W: f32 = 16.;
pub const EDGE_WIN_H: f32 = 40.;
pub const EDGE_STACK_GAP: f32 = 0.;

pub const FLOAT_PILL_W: f32 = 136.;
pub const FLOAT_PILL_H: f32 = 28.;
pub const FLOAT_SHADOW_PAD: f32 = 6.;
pub const FLOAT_WIN_W: f32 = FLOAT_PILL_W + FLOAT_SHADOW_PAD * 2.;
pub const FLOAT_WIN_H: f32 = FLOAT_PILL_H + FLOAT_SHADOW_PAD * 2.;
pub const FLOAT_STACK_STRIDE: f32 = FLOAT_PILL_H + 6.;

pub const PREVIEW_CARD_W: f32 = 336.;
pub const PREVIEW_CARD_H: f32 = 384.;
pub const PREVIEW_OUTER_PAD: f32 = 12.;
pub const PREVIEW_WIN_W: f32 = PREVIEW_CARD_W + PREVIEW_OUTER_PAD * 2.;
pub const PREVIEW_WIN_H: f32 = PREVIEW_CARD_H + PREVIEW_OUTER_PAD * 2.;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    Master,
    Note(Arc<str>),
    Category(Arc<crate::sticky_store::CategoryScope>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CapsuleTarget {
    pub capsule_id: Arc<str>,
    pub target: Target,
    pub pill_instance: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewSide { Left, Right, Below, Above }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    /// Normal open state (hover or click): closes smoothly when pointer leaves both pill & preview,
    /// on blur, on Esc, or on clicking the pill / ×.
    Transient,
    /// Explicitly pinned via 📌: stays open across pointer leave and blur until unpinned or closed.
    Pinned,
}

impl PreviewMode {
    pub fn is_pinned(self) -> bool { self == Self::Pinned }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// Passive pointer-leave timeout: interruptible if pointer re-enters pill or preview mid-retract.
    Leave,
    /// Explicit dismissal (×, Esc, click-to-close, click-outside/blur): never bounces back open on lingering hover.
    Explicit,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PreviewPhase {
    #[default] Closed,
    Pending { item: CapsuleTarget, ticket: u64 },
    Showing { item: CapsuleTarget, mode: PreviewMode },
    Closing { item: CapsuleTarget, ticket: u64, reason: CloseReason },
}

impl PreviewPhase {
    pub fn item(&self) -> Option<&CapsuleTarget> {
        match self {
            Self::Closed => None,
            Self::Pending { item, .. } | Self::Showing { item, .. } | Self::Closing { item, .. } => Some(item),
        }
    }
    pub fn target(&self) -> Option<&Target> { self.item().map(|i| &i.target) }
    pub fn capsule_id(&self) -> Option<&str> { self.item().map(|i| i.capsule_id.as_ref()) }
    pub fn mode(&self) -> Option<PreviewMode> {
        match self { Self::Showing { mode, .. } => Some(*mode), _ => None }
    }
    pub fn is_held(&self) -> bool { self.mode() == Some(PreviewMode::Pinned) }
}

#[derive(Default)]
pub struct CapsuleScheduler {
    pub preview: PreviewPhase,
    pub pill_over: Option<CapsuleTarget>,
    pub preview_over: bool,
    pub editing: bool,
    pub menu_open: bool,
    pub dragging: bool,
    pub preview_instance: u64,
    ticket: u64,
    timer: Option<(u64, Timer)>,
}

#[derive(PartialEq, Eq)]
enum Timer { Open, Leave, RetractFallback }

#[derive(Debug)]
pub enum Event {
    PillEnter { item: CapsuleTarget },
    PillLeave { capsule_id: Arc<str>, instance: u64 },
    PreviewEnter { instance: u64 },
    PreviewLeave { instance: u64 },
    PreviewBlurred { instance: u64 },
    /// OS cursor watchdog report when the physical cursor is outside both pill and preview windows.
    PointerOutside { clicked_outside: bool },
    TimerFired { ticket: u64 },
    RetractFinished { ticket: u64 },
    HoldChanged(bool),
    EditingChanged(bool),
    MenuOpenChanged(bool),
    OpenExplicit { item: CapsuleTarget, pinned: bool },
    ToggleExplicit { item: CapsuleTarget },
    EscapePressed,
    DragStarted,
    DragEnded,
    CapsuleRemoved { capsule_id: Arc<str> },
    TargetRemoved(Target),
    AllHidden,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    ShowOrRetarget { item: CapsuleTarget, mode: PreviewMode, animate_in: bool },
    BeginRetract { ticket: u64 },
    HidePreviewNow,
    ArmTimer { ticket: u64, delay_ms: u64 },
    CancelTimer,
    InvalidatePill(Arc<str>),
    InvalidatePreview,
}

type Effects = SmallVec<[Effect; 4]>;

impl CapsuleScheduler {
    fn locked(&self) -> bool {
        self.editing || self.menu_open || self.preview.is_held()
    }
    fn cancel(&mut self, out: &mut Effects) {
        if self.timer.take().is_some() { out.push(Effect::CancelTimer); }
    }
    fn arm(&mut self, timer: Timer, delay_ms: u64, out: &mut Effects) -> u64 {
        self.ticket = self.ticket.wrapping_add(1);
        self.timer = Some((self.ticket, timer));
        out.push(Effect::ArmTimer { ticket: self.ticket, delay_ms });
        self.ticket
    }
    fn show(&mut self, item: CapsuleTarget, mode: PreviewMode, out: &mut Effects) {
        self.cancel(out);
        let prev_id = self.preview.capsule_id().map(Arc::<str>::from);
        let was_visible = matches!(self.preview, PreviewPhase::Showing { .. });
        let animate_in = !was_visible;
        if self.preview.target() != Some(&item.target) || self.preview.capsule_id() != Some(item.capsule_id.as_ref()) {
            self.preview_over = false;
            self.editing = false;
            self.menu_open = false;
        }
        let next_id = item.capsule_id.clone();
        self.preview = PreviewPhase::Showing { item: item.clone(), mode };
        out.push(Effect::ShowOrRetarget { item, mode, animate_in });
        if let Some(old) = prev_id && old != next_id { out.push(Effect::InvalidatePill(old)); }
        out.push(Effect::InvalidatePill(next_id));
    }
    fn begin_retract(&mut self, reason: CloseReason, out: &mut Effects) {
        self.cancel(out);
        let item = match &self.preview {
            PreviewPhase::Showing { item, .. } => item.clone(),
            PreviewPhase::Closing { item, ticket, reason: cur } => {
                // Upgrade passive leave close to Explicit if user clicked × / Esc / outside mid-retract.
                if *cur == CloseReason::Leave && reason == CloseReason::Explicit {
                    self.preview = PreviewPhase::Closing { item: item.clone(), ticket: *ticket, reason };
                }
                return;
            }
            PreviewPhase::Pending { .. } | PreviewPhase::Closed => { self.close_now(out); return; }
        };
        let id = item.capsule_id.clone();
        self.preview_over = false;
        self.editing = false;
        self.menu_open = false;
        let ticket = self.arm(Timer::RetractFallback, RETRACT_FALLBACK_MS, out);
        self.preview = PreviewPhase::Closing { item, ticket, reason };
        out.push(Effect::BeginRetract { ticket });
        out.push(Effect::InvalidatePill(id));
    }
    fn close_now(&mut self, out: &mut Effects) {
        self.cancel(out);
        let prev_id = self.preview.capsule_id().map(Arc::<str>::from);
        if matches!(self.preview, PreviewPhase::Showing { .. } | PreviewPhase::Closing { .. }) {
            out.push(Effect::HidePreviewNow);
        }
        self.preview = PreviewPhase::Closed;
        self.preview_over = false;
        self.editing = false;
        self.menu_open = false;
        if let Some(id) = prev_id { out.push(Effect::InvalidatePill(id)); }
    }
    fn maybe_leave(&mut self, out: &mut Effects) {
        if self.locked() || self.pill_over.is_some() || self.preview_over { return; }
        match self.preview {
            PreviewPhase::Pending { .. } => self.close_now(out),
            PreviewPhase::Showing { .. } => { self.arm(Timer::Leave, LEAVE_GRACE_MS, out); }
            PreviewPhase::Closing { .. } | PreviewPhase::Closed => {}
        }
    }
}

pub fn reduce(s: &mut CapsuleScheduler, event: Event) -> Effects {
    let mut out = Effects::new();
    match event {
        Event::PillEnter { item } if !s.dragging => {
            s.pill_over = Some(item.clone());
            if !s.locked() {
                match &s.preview {
                    PreviewPhase::Showing { item: current, .. } if current.capsule_id != item.capsule_id => {
                        s.show(item, PreviewMode::Transient, &mut out);
                    }
                    PreviewPhase::Showing { .. } => { s.cancel(&mut out); }
                    // Explicit dismissal (× / Esc / click-to-close) must NOT bounce back open on lingering hover.
                    PreviewPhase::Closing { reason: CloseReason::Explicit, .. } => {}
                    PreviewPhase::Closing { reason: CloseReason::Leave, .. } => {
                        s.show(item, PreviewMode::Transient, &mut out);
                    }
                    _ => {
                        s.cancel(&mut out);
                        let ticket = s.arm(Timer::Open, HOVER_OPEN_MS, &mut out);
                        s.preview = PreviewPhase::Pending { item, ticket };
                    }
                }
            }
        }
        Event::PillLeave { capsule_id, instance }
            if s.pill_over.as_ref().is_some_and(|p| p.capsule_id == capsule_id && p.pill_instance == instance) =>
        {
            s.pill_over = None;
            s.maybe_leave(&mut out);
        }
        Event::PreviewEnter { instance } if instance == s.preview_instance => {
            match s.preview.clone() {
                PreviewPhase::Showing { .. } => {
                    s.preview_over = true;
                    s.cancel(&mut out);
                }
                // Only passive leave-retracts can reverse on mouse re-entry; Explicit closes always finish.
                PreviewPhase::Closing { item, reason: CloseReason::Leave, .. } => {
                    s.preview_over = true;
                    s.show(item, PreviewMode::Transient, &mut out);
                }
                _ => {}
            }
        }
        Event::PreviewLeave { instance } if instance == s.preview_instance => {
            s.preview_over = false;
            s.maybe_leave(&mut out);
        }
        Event::PreviewBlurred { instance } if instance == s.preview_instance => {
            s.preview_over = false;
            s.editing = false;
            s.menu_open = false;
            if !s.preview.is_held() {
                s.begin_retract(CloseReason::Explicit, &mut out);
            }
        }
        Event::PointerOutside { clicked_outside } => {
            s.pill_over = None;
            s.preview_over = false;
            if !s.preview.is_held() {
                if clicked_outside {
                    s.editing = false;
                    s.menu_open = false;
                    s.begin_retract(CloseReason::Explicit, &mut out);
                } else if !s.editing && !s.menu_open && matches!(s.preview, PreviewPhase::Showing { .. }) && s.timer.is_none() {
                    s.arm(Timer::Leave, LEAVE_GRACE_MS, &mut out);
                }
            }
        }
        Event::TimerFired { ticket } if s.timer.as_ref().is_some_and(|(current, _)| *current == ticket) => {
            let (_, timer) = s.timer.take().unwrap();
            match timer {
                Timer::Open if !s.dragging && !s.locked() => {
                    if let PreviewPhase::Pending { item, ticket: t } = s.preview.clone()
                        && t == ticket
                        && s.pill_over.as_ref() == Some(&item)
                    {
                        s.show(item, PreviewMode::Transient, &mut out);
                    }
                }
                Timer::Leave if !s.dragging && !s.locked() => {
                    if s.pill_over.is_none() && !s.preview_over {
                        s.begin_retract(CloseReason::Leave, &mut out);
                    }
                }
                Timer::RetractFallback => {
                    if matches!(s.preview, PreviewPhase::Closing { ticket: t, .. } if t == ticket) {
                        s.close_now(&mut out);
                    }
                }
                _ => {}
            }
        }
        Event::RetractFinished { ticket } => {
            if matches!(s.preview, PreviewPhase::Closing { ticket: t, .. } if t == ticket) {
                s.close_now(&mut out);
            }
        }
        Event::HoldChanged(pinned) => {
            if let PreviewPhase::Showing { mode, .. } = &mut s.preview {
                *mode = if pinned { PreviewMode::Pinned } else { PreviewMode::Transient };
                out.push(Effect::InvalidatePreview);
                if pinned { s.cancel(&mut out); } else { s.maybe_leave(&mut out); }
            }
        }
        Event::EditingChanged(editing) => {
            s.editing = editing;
            if editing { s.cancel(&mut out); } else { s.maybe_leave(&mut out); }
        }
        Event::MenuOpenChanged(open) => {
            s.menu_open = open;
            if open {
                if matches!(s.preview, PreviewPhase::Pending { .. }) { s.close_now(&mut out); }
                else { s.cancel(&mut out); }
            } else {
                s.maybe_leave(&mut out);
            }
        }
        Event::OpenExplicit { item, pinned } if !s.dragging => {
            let mode = if pinned { PreviewMode::Pinned } else { PreviewMode::Transient };
            s.show(item, mode, &mut out);
        }
        Event::ToggleExplicit { item } if !s.dragging => {
            match &s.preview {
                PreviewPhase::Showing { item: cur, .. } if cur.capsule_id == item.capsule_id => {
                    s.begin_retract(CloseReason::Explicit, &mut out);
                }
                PreviewPhase::Closing { item: cur, reason: CloseReason::Explicit, .. }
                    if cur.capsule_id == item.capsule_id => {}
                _ => s.show(item, PreviewMode::Transient, &mut out),
            }
        }
        Event::EscapePressed => s.begin_retract(CloseReason::Explicit, &mut out),
        Event::DragStarted => { s.dragging = true; s.pill_over = None; s.close_now(&mut out); }
        Event::DragEnded => { s.dragging = false; }
        Event::CapsuleRemoved { capsule_id } => {
            if s.pill_over.as_ref().is_some_and(|p| p.capsule_id == capsule_id) { s.pill_over = None; }
            if s.preview.capsule_id() == Some(capsule_id.as_ref()) { s.close_now(&mut out); }
        }
        Event::TargetRemoved(target) => {
            if s.pill_over.as_ref().is_some_and(|p| p.target == target) { s.pill_over = None; }
            if s.preview.target() == Some(&target) { s.close_now(&mut out); }
        }
        Event::AllHidden => {
            s.pill_over = None;
            s.dragging = false;
            s.menu_open = false;
            s.close_now(&mut out);
        }
        _ => {}
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkArea { pub width: f32, pub height: f32 }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

impl RectF {
    pub fn near(self, other: Self) -> bool {
        (self.x - other.x).abs() < 1.1 && (self.y - other.y).abs() < 1.1
            && (self.w - other.w).abs() < 1.1 && (self.h - other.h).abs() < 1.1
    }
    pub fn clamped(self, area: WorkArea) -> Self {
        let finite = |v: f32| if v.is_finite() { v } else { 0. };
        let w = finite(self.w).clamp(0., area.width.max(0.));
        let h = finite(self.h).clamp(0., area.height.max(0.));
        Self { x: finite(self.x).clamp(0., (area.width - w).max(0.)), y: finite(self.y).clamp(0., (area.height - h).max(0.)), w, h }
    }
}

pub fn pill_win_size(dock: DockSide) -> (f32, f32) {
    match dock {
        DockSide::Left | DockSide::Right => (EDGE_WIN_W, EDGE_WIN_H),
        DockSide::Float => (FLOAT_WIN_W, FLOAT_WIN_H),
    }
}

pub fn pill_rect(area: WorkArea, dock: DockSide, anchor_x: f32, anchor_y: f32) -> RectF {
    let (w, h) = pill_win_size(dock);
    let x = match dock {
        DockSide::Left => 0.,
        DockSide::Right => (area.width - w).max(0.),
        DockSide::Float => anchor_x,
    };
    RectF { x, y: anchor_y, w, h }.clamped(area)
}

pub fn preview_rect(area: WorkArea, pill: RectF, dock: DockSide) -> (RectF, PreviewSide) {
    let w = PREVIEW_WIN_W.min(area.width.max(1.));
    let h = PREVIEW_WIN_H.min(area.height.max(1.));
    match dock {
        DockSide::Left => {
            let x = pill.x + pill.w;
            let y = pill.y + pill.h / 2. - h * 0.25;
            (RectF { x, y, w, h }.clamped(area), PreviewSide::Right)
        }
        DockSide::Right => {
            let x = pill.x - w;
            let y = pill.y + pill.h / 2. - h * 0.25;
            (RectF { x, y, w, h }.clamped(area), PreviewSide::Left)
        }
        DockSide::Float => {
            let space_below = area.height - (pill.y + pill.h);
            let space_above = pill.y;
            let x = pill.x + pill.w / 2. - w / 2.;
            if space_below >= h || space_below >= space_above {
                let y = pill.y + pill.h;
                (RectF { x, y, w, h }.clamped(area), PreviewSide::Below)
            } else {
                let y = pill.y - h;
                (RectF { x, y, w, h }.clamped(area), PreviewSide::Above)
            }
        }
    }
}

/// Settle a capsule after dragging while strictly preserving the unified global form:
/// - In `Float` mode, stays `Float` everywhere (never silently morphs into an edge strip).
/// - In `Left` / `Right` edge mode, stays an edge strip (switching to the opposite edge only if
///   deliberately dragged within `EDGE_SNAP_PX` of that opposite edge).
pub fn settle_drag(area: WorkArea, current: RectF, mode: DockSide) -> (DockSide, f32, f32) {
    let clamped = current.clamped(area);
    let center_y = clamped.y + clamped.h / 2.;
    match mode {
        DockSide::Float => {
            let x = (clamped.x + clamped.w / 2. - FLOAT_WIN_W / 2.).clamp(0., (area.width - FLOAT_WIN_W).max(0.));
            let y = (center_y - FLOAT_WIN_H / 2.).clamp(0., (area.height - FLOAT_WIN_H).max(0.));
            (DockSide::Float, x, y)
        }
        DockSide::Left | DockSide::Right => {
            let y = (center_y - EDGE_WIN_H / 2.).clamp(0., (area.height - EDGE_WIN_H).max(0.));
            let next_dock = match mode {
                DockSide::Right if clamped.x <= EDGE_SNAP_PX => DockSide::Left,
                DockSide::Left if area.width - (clamped.x + clamped.w) <= EDGE_SNAP_PX => DockSide::Right,
                other => other,
            };
            let x = if next_dock == DockSide::Left { 0. } else { (area.width - EDGE_WIN_W).max(0.) };
            (next_dock, x, y)
        }
    }
}

pub fn pack_edge_capsules(area: WorkArea, items: &mut [(String, f32)], tab_h: f32, gap: f32) {
    if items.is_empty() { return; }
    let max_y = (area.height - tab_h).max(0.);
    let stride = tab_h + gap;
    items.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    for (_, y) in items.iter_mut() {
        *y = if y.is_finite() { y.clamp(0., max_y) } else { 0. };
    }
    for i in 1..items.len() {
        let min_y = items[i - 1].1 + stride;
        if items[i].1 < min_y { items[i].1 = min_y; }
    }
    if let Some(last) = items.last_mut() && last.1 > max_y {
        last.1 = max_y;
        for i in (0..items.len() - 1).rev() {
            let max_prev = (items[i + 1].1 - stride).max(0.);
            if items[i].1 > max_prev { items[i].1 = max_prev; }
        }
    }
    for (_, y) in items.iter_mut() {
        *y = y.clamp(0., max_y);
    }
}

pub fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1. - t.clamp(0., 1.);
    1. - inv * inv * inv
}

pub fn ease_in_cubic(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Clock {
        scheduler: CapsuleScheduler,
        now: u64,
        timers: Vec<(u64, u64)>,
    }

    impl Clock {
        fn send(&mut self, event: Event) -> Effects {
            let effects = reduce(&mut self.scheduler, event);
            for effect in &effects {
                if let Effect::ArmTimer { ticket, delay_ms } = *effect {
                    self.timers.push((self.now + delay_ms, ticket));
                }
            }
            effects
        }
        fn advance(&mut self, delta: u64) {
            self.now += delta;
            let due = self.timers.extract_if(.., |(when, _)| *when <= self.now).collect::<Vec<_>>();
            for (_, ticket) in due { self.send(Event::TimerFired { ticket }); }
        }
        fn enter(&mut self, item: CapsuleTarget) -> Effects { self.send(Event::PillEnter { item }) }
        fn leave(&mut self, item: &CapsuleTarget) -> Effects {
            self.send(Event::PillLeave { capsule_id: item.capsule_id.clone(), instance: item.pill_instance })
        }
        fn showing(&self, capsule_id: &str) {
            assert!(matches!(&self.scheduler.preview, PreviewPhase::Showing { item, .. } if item.capsule_id.as_ref() == capsule_id));
        }
    }

    fn cap(id: &str, inst: u64) -> CapsuleTarget {
        let target = if id == "master" { Target::Master } else { Target::Note(Arc::from(id)) };
        CapsuleTarget { capsule_id: Arc::from(id), target, pill_instance: inst }
    }

    #[test]
    fn cold_hover_opens_after_delay_and_sweep_retargets_instantly() {
        let mut c = Clock::default();
        let m = cap("master", 1);
        let n = cap("note:a", 2);
        c.enter(m.clone());
        c.advance(HOVER_OPEN_MS - 1);
        assert!(matches!(c.scheduler.preview, PreviewPhase::Pending { .. }));
        c.advance(1);
        c.showing("master");

        let fx = c.enter(n.clone());
        assert!(fx.iter().any(|e| matches!(e, Effect::ShowOrRetarget { item, mode: PreviewMode::Transient, animate_in: false } if item == &n)));
        c.leave(&m);
        c.advance(500);
        c.showing("note:a");
    }

    #[test]
    fn passive_leave_retract_is_interruptible_but_explicit_close_never_bounces_back() {
        let mut c = Clock::default();
        let m = cap("master", 1);
        c.enter(m.clone());
        c.advance(HOVER_OPEN_MS);
        c.leave(&m);
        c.advance(LEAVE_GRACE_MS);
        assert!(matches!(c.scheduler.preview, PreviewPhase::Closing { reason: CloseReason::Leave, .. }));

        // Passive leave retract reverses cleanly on re-entry
        c.advance(40);
        let fx = c.send(Event::PreviewEnter { instance: 0 });
        assert!(!fx.contains(&Effect::HidePreviewNow));
        c.showing("master");

        // Explicit close (× / Esc) NEVER bounces back open when cursor lingers over preview or pill!
        c.send(Event::EscapePressed);
        assert!(matches!(c.scheduler.preview, PreviewPhase::Closing { reason: CloseReason::Explicit, .. }));
        c.send(Event::PreviewEnter { instance: 0 });
        c.enter(m.clone());
        assert!(matches!(c.scheduler.preview, PreviewPhase::Closing { reason: CloseReason::Explicit, .. }));
        let ticket = match c.scheduler.preview { PreviewPhase::Closing { ticket, .. } => ticket, _ => panic!() };
        let fx = c.send(Event::RetractFinished { ticket });
        assert!(fx.contains(&Effect::HidePreviewNow));
        assert_eq!(c.scheduler.preview, PreviewPhase::Closed);
    }

    #[test]
    fn watchdog_pointer_outside_always_recovers_missed_mouseleave_and_click_outside() {
        let mut c = Clock::default();
        let m = cap("master", 1);
        c.send(Event::ToggleExplicit { item: m.clone() });
        c.send(Event::PreviewEnter { instance: 0 });
        c.send(Event::EditingChanged(true));
        // Clicking outside clears editing and closes immediately
        c.send(Event::PointerOutside { clicked_outside: true });
        assert!(matches!(c.scheduler.preview, PreviewPhase::Closing { reason: CloseReason::Explicit, .. }));
        c.advance(RETRACT_FALLBACK_MS);
        assert_eq!(c.scheduler.preview, PreviewPhase::Closed);

        // Moving outside without WM_MOUSELEAVE still closes cleanly after grace
        c.enter(m);
        c.advance(HOVER_OPEN_MS);
        c.send(Event::PointerOutside { clicked_outside: false });
        c.advance(LEAVE_GRACE_MS);
        assert!(matches!(c.scheduler.preview, PreviewPhase::Closing { reason: CloseReason::Leave, .. }));
        c.advance(RETRACT_FALLBACK_MS);
        assert_eq!(c.scheduler.preview, PreviewPhase::Closed);
    }

    #[test]
    fn blur_then_click_on_pill_finishes_closing_and_pinned_survives_outside() {
        let mut c = Clock::default();
        let m = cap("master", 1);
        let n = cap("note:a", 2);

        c.send(Event::ToggleExplicit { item: m.clone() });
        c.send(Event::PreviewBlurred { instance: 0 });
        c.send(Event::ToggleExplicit { item: m.clone() });
        assert!(matches!(c.scheduler.preview, PreviewPhase::Closing { reason: CloseReason::Explicit, .. }));
        c.advance(RETRACT_FALLBACK_MS);
        assert_eq!(c.scheduler.preview, PreviewPhase::Closed);

        c.send(Event::OpenExplicit { item: m.clone(), pinned: true });
        c.send(Event::PointerOutside { clicked_outside: true });
        c.showing("master");
        c.send(Event::ToggleExplicit { item: n });
        c.showing("note:a");
    }

    #[test]
    fn preview_sits_flush_with_zero_desktop_gap_and_zero_overlap() {
        let area = WorkArea { width: 1440., height: 900. };
        let right_pill = pill_rect(area, DockSide::Right, 0., 220.);
        let (preview, side) = preview_rect(area, right_pill, DockSide::Right);
        assert_eq!(side, PreviewSide::Left);
        assert_eq!(right_pill.x - (preview.x + preview.w), 0.);
        assert_eq!((preview.w, preview.h), (PREVIEW_WIN_W, PREVIEW_WIN_H));

        let left_pill = pill_rect(area, DockSide::Left, 0., 220.);
        let (preview_l, side_l) = preview_rect(area, left_pill, DockSide::Left);
        assert_eq!(side_l, PreviewSide::Right);
        assert_eq!(preview_l.x - (left_pill.x + left_pill.w), 0.);

        let float_pill = pill_rect(area, DockSide::Float, 500., 80.);
        let (preview_f, side_f) = preview_rect(area, float_pill, DockSide::Float);
        assert_eq!(side_f, PreviewSide::Below);
        assert_eq!(preview_f.y - (float_pill.y + float_pill.h), 0.);
    }

    #[test]
    fn pack_edge_capsules_prevents_overlap_and_clamps_to_screen() {
        let area = WorkArea { width: 1440., height: 180. };
        let mut items = vec![
            ("c1".into(), 140.),
            ("c2".into(), 145.),
            ("c3".into(), 150.),
            ("c4".into(), 155.),
        ];
        pack_edge_capsules(area, &mut items, EDGE_WIN_H, EDGE_STACK_GAP);
        for w in items.windows(2) {
            assert!(w[1].1 - w[0].1 >= EDGE_WIN_H - 0.1, "overlap: {:?}", items);
        }
        assert!(items.first().unwrap().1 >= 0.);
        assert!(items.last().unwrap().1 + EDGE_WIN_H <= area.height + 0.1);
    }

    #[test]
    fn settle_drag_keeps_unified_form_and_only_flips_edge_near_opposite_bezel() {
        let area = WorkArea { width: 1440., height: 900. };
        // Dragging an edge capsule 200px inward stays Right (never morphs into Float!)
        let (dock, x, _) = settle_drag(area, RectF { x: 1200., y: 200., w: EDGE_WIN_W, h: EDGE_WIN_H }, DockSide::Right);
        assert_eq!((dock, x), (DockSide::Right, 1440. - EDGE_WIN_W));
        // Deliberately dragging to the opposite left edge flips to Left
        let (dock, x, _) = settle_drag(area, RectF { x: 40., y: 200., w: EDGE_WIN_W, h: EDGE_WIN_H }, DockSide::Right);
        assert_eq!((dock, x), (DockSide::Left, 0.));
        // Dragging a Float pill near the screen edge stays Float (never morphs into an edge strip!)
        let (dock, _, _) = settle_drag(area, RectF { x: 4., y: 200., w: FLOAT_WIN_W, h: FLOAT_WIN_H }, DockSide::Float);
        assert_eq!(dock, DockSide::Float);
    }
}

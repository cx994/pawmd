use smallvec::SmallVec;
use std::sync::Arc;

pub const HOVER_OPEN_MS: u64 = 110;
pub const LEAVE_GRACE_MS: u64 = 160;
pub const DIAGONAL_DEFER_MS: u64 = 180;
pub const EDGE_SNAP_PX: f32 = 28.;
pub const PREVIEW_GAP_PX: f32 = 6.;
pub const MAX_VISIBLE_SLOTS: usize = 6;
pub const MASTER_H: f32 = 38.;
pub const RETRACTED_W: f32 = 24.;
pub const RETRACTED_H: f32 = 60.;
pub const SLOT_H: f32 = 34.;
pub const PAGER_H: f32 = 26.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockSide { Left, Right, Float }

impl DockSide {
    pub fn from_pref(s: &str) -> Self {
        match s { "left" => Self::Left, "float" => Self::Float, _ => Self::Right }
    }
    pub fn as_pref(self) -> &'static str {
        match self { Self::Left => "left", Self::Right => "right", Self::Float => "float" }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target { Master, Note(Arc<str>) }

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PreviewState {
    #[default] Closed,
    Pending { target: Target, ticket: u64 },
    Showing { target: Target, held: bool },
}

impl PreviewState {
    pub fn target(&self) -> Option<&Target> {
        match self { Self::Closed => None, Self::Pending { target, .. } | Self::Showing { target, .. } => Some(target) }
    }
}

#[derive(Default)]
pub struct CapsuleScheduler {
    pub preview: PreviewState,
    pub rail_over: Option<Target>,
    pub preview_over: bool,
    pub editing: bool,
    pub menu_open: bool,
    pub dragging: bool,
    pub first_visible: usize,
    pub rail_instance: u64,
    pub preview_instance: u64,
    pub toward_preview: f32,
    ticket: u64,
    timer: Option<(u64, Timer)>,
    sample: Option<(f32, f32)>,
}

#[derive(PartialEq, Eq)]
enum Timer { Open, Leave, Diagonal(Target) }

#[derive(Debug)]
pub enum Event {
    RailSlotEnter { target: Target, instance: u64, pointer_x: f32, pointer_y: f32 },
    RailSlotMove { target: Target, instance: u64, pointer_x: f32, pointer_y: f32 },
    RailSlotLeave { target: Target, instance: u64 },
    PreviewEnter { instance: u64 },
    PreviewLeave { instance: u64 },
    PreviewBlurred { instance: u64 },
    TimerFired { ticket: u64 },
    HoldChanged(bool),
    EditingChanged(bool),
    MenuOpenChanged(bool),
    OpenExplicit { target: Target, held: bool },
    EscapePressed,
    DragStarted,
    DragEnded,
    QueueToggled { folded: bool },
    ScrollSlots { delta: isize, total: usize, max_visible: usize },
    TargetRemoved(Target),
    RailHidden,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    ShowOrRetarget { target: Target, held: bool },
    DismissPreview,
    ArmTimer { ticket: u64, delay_ms: u64 },
    CancelTimer,
    InvalidateRail,
    InvalidatePreview,
}

type Effects = SmallVec<[Effect; 3]>;

impl CapsuleScheduler {
    fn locked(&self) -> bool {
        self.editing || self.menu_open || matches!(self.preview, PreviewState::Showing { held: true, .. })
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
    fn show(&mut self, target: Target, held: bool, out: &mut Effects) {
        self.cancel(out);
        if self.preview.target() != Some(&target) {
            self.preview_over = false;
            self.editing = false;
            self.menu_open = false;
        }
        self.preview = PreviewState::Showing { target: target.clone(), held };
        out.push(Effect::ShowOrRetarget { target, held });
    }
    fn close(&mut self, out: &mut Effects) {
        self.cancel(out);
        if matches!(self.preview, PreviewState::Showing { .. }) { out.push(Effect::DismissPreview); }
        self.preview = PreviewState::Closed;
        self.preview_over = false;
        self.editing = false;
        self.menu_open = false;
    }
    fn maybe_leave(&mut self, out: &mut Effects) {
        if self.locked() || self.rail_over.is_some() || self.preview_over { return; }
        match self.preview {
            PreviewState::Pending { .. } => self.close(out),
            PreviewState::Showing { .. } => { self.arm(Timer::Leave, LEAVE_GRACE_MS, out); }
            PreviewState::Closed => {}
        }
    }
    fn clear_rail(&mut self) {
        self.rail_over = None;
        self.sample = None;
    }
}

pub fn reduce(s: &mut CapsuleScheduler, event: Event) -> Effects {
    let mut out = Effects::new();
    match event {
        Event::RailSlotEnter { target, instance, pointer_x, pointer_y } if instance == s.rail_instance && !s.dragging => {
            let diagonal = s.sample.replace((pointer_x, pointer_y)).is_some_and(|(x, y)| {
                (pointer_x - x) * s.toward_preview >= 2. && (pointer_y - y).abs() >= 1.
            });
            s.rail_over = Some(target.clone());
            s.cancel(&mut out);
            if !s.locked() {
                match &s.preview {
                    PreviewState::Showing { target: current, .. } if *current != target => {
                        if diagonal { s.arm(Timer::Diagonal(target), DIAGONAL_DEFER_MS, &mut out); }
                        else { s.show(target, false, &mut out); }
                    }
                    PreviewState::Showing { .. } => {}
                    _ => {
                        let ticket = s.arm(Timer::Open, HOVER_OPEN_MS, &mut out);
                        s.preview = PreviewState::Pending { target, ticket };
                    }
                }
            }
        }
        Event::RailSlotMove { target, instance, pointer_x, pointer_y }
            if instance == s.rail_instance && !s.dragging && s.rail_over.as_ref() == Some(&target) => {
            let vertical = s.sample.replace((pointer_x, pointer_y)).is_some_and(|(x, y)| {
                (pointer_y - y).abs() >= 2. && (pointer_y - y).abs() >= (pointer_x - x).abs() * 2.
            });
            if vertical && !s.locked() && matches!(&s.timer, Some((_, Timer::Diagonal(t))) if *t == target) {
                s.show(target, false, &mut out);
            }
        }
        Event::RailSlotLeave { target, instance } if instance == s.rail_instance && s.rail_over.as_ref() == Some(&target) => {
            s.rail_over = None;
            s.maybe_leave(&mut out);
        }
        Event::PreviewEnter { instance } if instance == s.preview_instance && matches!(s.preview, PreviewState::Showing { .. }) => {
            s.preview_over = true;
            s.cancel(&mut out);
        }
        Event::PreviewLeave { instance } if instance == s.preview_instance => {
            s.preview_over = false;
            s.maybe_leave(&mut out);
        }
        Event::PreviewBlurred { instance } if instance == s.preview_instance => {
            s.preview_over = false;
            s.editing = false;
            s.menu_open = false;
            if !s.locked() {
                if s.rail_over.is_none() { s.close(&mut out); }
                else { s.maybe_leave(&mut out); }
            }
        }
        Event::TimerFired { ticket } if s.timer.as_ref().is_some_and(|(current, _)| *current == ticket) => {
            let (_, timer) = s.timer.take().unwrap();
            if !s.dragging && !s.locked() {
                match timer {
                    Timer::Open if let PreviewState::Pending { target, ticket: t } = &s.preview
                        && *t == ticket && s.rail_over.as_ref() == Some(target) => s.show(target.clone(), false, &mut out),
                    Timer::Diagonal(target) if s.rail_over.as_ref() == Some(&target) && !s.preview_over => s.show(target, false, &mut out),
                    Timer::Leave if s.rail_over.is_none() && !s.preview_over => { s.sample = None; s.close(&mut out); }
                    _ => {}
                }
            }
        }
        Event::HoldChanged(held) => {
            if let PreviewState::Showing { held: current, .. } = &mut s.preview {
                *current = held;
                out.push(Effect::InvalidatePreview);
                if held { s.cancel(&mut out); } else { s.maybe_leave(&mut out); }
            }
        }
        Event::EditingChanged(editing) => {
            s.editing = editing;
            if editing { s.cancel(&mut out); } else { s.maybe_leave(&mut out); }
        }
        Event::MenuOpenChanged(open) => {
            s.menu_open = open;
            if open {
                if matches!(s.preview, PreviewState::Pending { .. }) { s.close(&mut out); } else { s.cancel(&mut out); }
            } else { s.maybe_leave(&mut out); }
        }
        Event::OpenExplicit { target, held } if !s.dragging => s.show(target, held, &mut out),
        Event::EscapePressed => s.close(&mut out),
        Event::DragStarted => { s.dragging = true; s.clear_rail(); s.close(&mut out); }
        Event::DragEnded => { s.dragging = false; }
        Event::QueueToggled { folded } => {
            s.clear_rail();
            if folded && !s.locked() { s.close(&mut out); }
            else { s.maybe_leave(&mut out); }
            out.push(Effect::InvalidateRail);
        }
        Event::ScrollSlots { delta, total, max_visible } => {
            let next = s.first_visible.saturating_add_signed(delta).min(total.saturating_sub(max_visible));
            if next != s.first_visible {
                s.first_visible = next;
                s.clear_rail();
                if matches!(s.preview.target(), Some(Target::Note(_))) && !s.locked() { s.close(&mut out); }
                else { s.maybe_leave(&mut out); }
                out.push(Effect::InvalidateRail);
            }
        }
        Event::TargetRemoved(target) => {
            if s.rail_over.as_ref() == Some(&target) { s.clear_rail(); }
            if s.preview.target() == Some(&target) { s.close(&mut out); }
            else if matches!(&s.timer, Some((_, Timer::Diagonal(t))) if *t == target) { s.cancel(&mut out); s.maybe_leave(&mut out); }
            out.push(Effect::InvalidateRail);
        }
        Event::RailHidden => {
            s.rail_instance = u64::MAX;
            s.clear_rail();
            s.dragging = false;
            s.menu_open = false;
            s.close(&mut out);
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

pub struct RailLayout { pub rect: RectF, pub master_h: f32, pub visible_slots: usize, pub pager: bool }

impl RailLayout {
    pub fn slot(&self, index: usize) -> RectF {
        let y = if index == 0 { 0. } else { self.master_h + (index - 1) as f32 * SLOT_H };
        RectF { y: self.rect.y + y, h: if index == 0 { self.master_h } else { SLOT_H }, ..self.rect }
    }
}

#[cfg(test)]
pub fn rail_layout(area: WorkArea, dock: DockSide, anchor_y: f32, anchor_x: f32, slot_count: usize, folded: bool, compact_w: f32) -> RailLayout {
    rail_layout_sized(area, dock, anchor_y, anchor_x, slot_count, folded, compact_w, MASTER_H)
}

pub fn rail_layout_sized(area: WorkArea, dock: DockSide, anchor_y: f32, anchor_x: f32, slot_count: usize, folded: bool, compact_w: f32, master_h: f32) -> RailLayout {
    let count = if folded { 0 } else { slot_count };
    let head = master_h.min(area.height.max(0.));
    let room = (area.height - head).max(0.);
    let limit = ((room / SLOT_H) as usize).min(MAX_VISIBLE_SLOTS);
    let pager = count > limit && room >= PAGER_H;
    let visible_slots = count.min(if pager { (((room - PAGER_H) / SLOT_H) as usize).min(limit) } else { limit });
    let w = compact_w.min(area.width);
    let x = match dock { DockSide::Left => 0., DockSide::Right => area.width - w, DockSide::Float => anchor_x };
    let h = head + visible_slots as f32 * SLOT_H + if pager { PAGER_H } else { 0. };
    RailLayout { rect: RectF { x, y: anchor_y, w, h }.clamped(area), master_h: head, visible_slots, pager }
}

pub fn preview_rect(area: WorkArea, rail: RectF, slot: RectF, dock: DockSide, pref_w: f32, pref_h: f32) -> RectF {
    let left = (rail.x - PREVIEW_GAP_PX).max(0.);
    let right = (area.width - rail.x - rail.w - PREVIEW_GAP_PX).max(0.);
    let to_right = match dock { DockSide::Left => true, DockSide::Right => false, DockSide::Float => right >= left };
    let w = pref_w.min(if to_right { right } else { left });
    let x = if to_right { rail.x + rail.w + PREVIEW_GAP_PX } else { rail.x - PREVIEW_GAP_PX - w };
    RectF { x, y: slot.y, w, h: pref_h }.clamped(area)
}

pub fn snap_after_drag(area: WorkArea, rail: RectF) -> (DockSide, f32, f32) {
    let left = rail.x.abs();
    let right = (area.width - rail.x - rail.w).abs();
    let clamped = rail.clamped(area);
    if left <= EDGE_SNAP_PX && left <= right { (DockSide::Left, 0., clamped.y) }
    else if right <= EDGE_SNAP_PX { (DockSide::Right, area.width - clamped.w, clamped.y) }
    else { (DockSide::Float, clamped.x, clamped.y) }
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
                if let Effect::ArmTimer { ticket, delay_ms } = *effect { self.timers.push((self.now + delay_ms, ticket)); }
            }
            effects
        }
        fn advance(&mut self, delta: u64) {
            self.now += delta;
            // Deliver cancelled timers too: reducer tickets, not task cancellation, protect the state.
            let due = self.timers.extract_if(.., |(when, _)| *when <= self.now).collect::<Vec<_>>();
            for (_, ticket) in due { self.send(Event::TimerFired { ticket }); }
        }
        fn enter(&mut self, target: Target, x: f32, y: f32) -> Effects {
            self.send(Event::RailSlotEnter { target, instance: 0, pointer_x: x, pointer_y: y })
        }
        fn leave(&mut self, target: Target) {
            self.send(Event::RailSlotLeave { target, instance: 0 });
        }
        fn showing(&self, expected: Target) {
            assert!(matches!(&self.scheduler.preview, PreviewState::Showing { target, .. } if *target == expected));
        }
    }

    fn note(id: &str) -> Target { Target::Note(Arc::from(id)) }

    #[test]
    fn cold_hover_opens_at_hover_delay_and_rejects_old_ticket() {
        let mut clock = Clock::default();
        clock.enter(Target::Master, 1., 0.);
        clock.advance(HOVER_OPEN_MS - 10);
        clock.enter(note("a"), 1., 12.);
        clock.advance(HOVER_OPEN_MS - 1);
        assert!(matches!(clock.scheduler.preview, PreviewState::Pending { .. }));
        clock.advance(1);
        clock.showing(note("a"));
    }

    #[test]
    fn sweep_retargets_in_place_and_late_leave_is_ignored() {
        let mut c = Clock::default();
        c.enter(note("a"), 1., 0.);
        c.advance(HOVER_OPEN_MS);
        let effect = c.enter(note("b"), 1., 34.);
        assert_eq!(effect.as_slice(), &[Effect::ShowOrRetarget { target: note("b"), held: false }]);
        c.leave(note("a"));
        c.advance(500);
        assert_eq!(c.scheduler.rail_over, Some(note("b")));
        c.showing(note("b"));
    }

    #[test]
    fn gap_crossing_cancels_leave_and_leaving_both_dismisses() {
        let mut c = Clock::default();
        c.enter(Target::Master, 1., 0.);
        c.advance(HOVER_OPEN_MS);
        c.leave(Target::Master);
        c.advance(LEAVE_GRACE_MS - 1);
        c.showing(Target::Master);
        c.send(Event::PreviewEnter { instance: 0 });
        c.advance(1);
        c.showing(Target::Master);
        c.send(Event::PreviewLeave { instance: 0 });
        c.advance(LEAVE_GRACE_MS - 1);
        c.showing(Target::Master);
        c.advance(1);
        assert_eq!(c.scheduler.preview, PreviewState::Closed);
    }

    #[test]
    fn diagonal_entry_can_cancel_commit_vertically_or_expire() {
        for path in 0..3 {
            let mut c = Clock::default();
            c.scheduler.toward_preview = 1.;
            c.enter(note("a"), 5., 29.);
            c.advance(HOVER_OPEN_MS);
            c.enter(note("b"), 9., 35.);
            c.advance(DIAGONAL_DEFER_MS - 1);
            c.showing(note("a"));
            match path {
                0 => { c.send(Event::PreviewEnter { instance: 0 }); c.advance(1); c.showing(note("a")); }
                1 => {
                    c.send(Event::RailSlotMove { target: note("b"), instance: 0, pointer_x: 9., pointer_y: 43. });
                    c.showing(note("b"));
                }
                _ => { c.advance(1); c.showing(note("b")); }
            }
        }
    }

    #[test]
    fn pin_edit_and_menu_each_lock_the_target() {
        for event in [Event::HoldChanged(true), Event::EditingChanged(true), Event::MenuOpenChanged(true)] {
            let mut c = Clock::default();
            c.enter(note("a"), 1., 0.);
            c.advance(HOVER_OPEN_MS);
            c.send(event);
            c.enter(note("b"), 1., 30.);
            c.leave(note("b"));
            c.advance(500);
            c.showing(note("a"));
        }
    }

    #[test]
    fn overview_blur_and_fold_dismiss_unless_held() {
        let mut c = Clock::default();
        c.send(Event::OpenExplicit { target: Target::Master, held: false });
        c.send(Event::MenuOpenChanged(true));
        c.send(Event::PreviewBlurred { instance: 0 });
        assert_eq!(c.scheduler.preview, PreviewState::Closed);

        let mut c = Clock::default();
        c.send(Event::OpenExplicit { target: Target::Master, held: true });
        c.send(Event::PreviewBlurred { instance: 0 });
        c.showing(Target::Master);

        let mut c = Clock::default();
        c.send(Event::OpenExplicit { target: Target::Master, held: false });
        c.send(Event::QueueToggled { folded: true });
        assert_eq!(c.scheduler.preview, PreviewState::Closed);
    }

    #[test]
    fn drag_removal_hide_and_old_window_events_cannot_reopen() {
        for event in [Event::DragStarted, Event::TargetRemoved(note("a")), Event::RailHidden] {
            let mut c = Clock::default();
            c.enter(note("a"), 1., 0.);
            c.send(event);
            c.advance(140);
            assert_eq!(c.scheduler.preview, PreviewState::Closed);
        }
        let mut c = Clock::default();
        c.send(Event::OpenExplicit { target: Target::Master, held: true });
        c.send(Event::DragStarted);
        assert!(c.enter(note("b"), 1., 0.).is_empty());
        c.send(Event::DragEnded);
        c.scheduler.rail_instance = 1;
        assert!(c.enter(note("b"), 1., 0.).is_empty());
        assert_eq!(c.scheduler.preview, PreviewState::Closed);
    }

    #[test]
    fn paging_and_last_slot_preserve_exact_gap() {
        let mut c = Clock::default();
        c.send(Event::ScrollSlots { delta: 20, total: 9, max_visible: 6 });
        assert_eq!(c.scheduler.first_visible, 3);
        c.send(Event::ScrollSlots { delta: -20, total: 9, max_visible: 6 });
        assert_eq!(c.scheduler.first_visible, 0);
        let area = WorkArea { width: 1200., height: 900. };
        for side in [DockSide::Left, DockSide::Right, DockSide::Float] {
            let layout = rail_layout(area, side, 10., 400., 9, false, 196.);
            assert_eq!(layout.visible_slots, 6);
            assert!(layout.pager);
            let slot = layout.slot(6);
            let preview = preview_rect(area, layout.rect, slot, side, 350., 404.);
            assert_eq!(preview.y, slot.y);
            let gap = if preview.x > layout.rect.x { preview.x - layout.rect.x - layout.rect.w }
                else { layout.rect.x - preview.x - preview.w };
            assert_eq!(gap, PREVIEW_GAP_PX);
        }
    }

    #[test]
    fn clamps_size_before_position_and_snaps_nearest_edge() {
        let small = WorkArea { width: 130., height: 102. };
        let rail = rail_layout(small, DockSide::Right, 900., -800., 12, false, 196.);
        assert_eq!(rail.visible_slots, 1);
        assert_eq!(rail.rect.w, small.width);
        assert!(rail.rect.y + rail.rect.h <= small.height);
        let area = WorkArea { width: 300., height: 200. };
        let rail = rail_layout(area, DockSide::Left, -20., -500., 3, true, 130.);
        let preview = preview_rect(area, rail.rect, rail.slot(0), DockSide::Left, 350., 404.);
        assert_eq!(preview, RectF { x: 136., y: 0., w: 164., h: 200. });
        assert_eq!(snap_after_drag(area, RectF { x: -8., ..rail.rect }), (DockSide::Left, 0., 0.));
        assert_eq!(snap_after_drag(area, RectF { x: 180., ..rail.rect }), (DockSide::Right, 170., 0.));
        assert_eq!(snap_after_drag(area, RectF { x: 70., ..rail.rect }), (DockSide::Float, 70., 0.));
    }

    #[test]
    fn closing_preview_with_open_menu_clears_menu_lock() {
        let mut c = Clock::default();
        c.send(Event::OpenExplicit { target: Target::Master, held: true });
        c.send(Event::MenuOpenChanged(true));
        c.send(Event::EscapePressed);
        assert_eq!(c.scheduler.preview, PreviewState::Closed);
        assert!(!c.scheduler.menu_open);
        c.enter(note("a"), 1., 0.);
        c.advance(HOVER_OPEN_MS);
        assert_eq!(c.scheduler.preview, PreviewState::Showing { target: note("a"), held: false });
    }

    #[test]
    fn retracted_vertical_capsule_docks_flush_with_exact_preview_gap() {
        let area = WorkArea { width: 1440., height: 900. };
        let right = rail_layout_sized(area, DockSide::Right, 240., 0., 4, true, RETRACTED_W, RETRACTED_H);
        assert_eq!(right.rect, RectF { x: 1416., y: 240., w: RETRACTED_W, h: RETRACTED_H });
        assert_eq!(right.visible_slots, 0);
        let preview = preview_rect(area, right.rect, right.slot(0), DockSide::Right, 350., 404.);
        assert_eq!(right.rect.x - (preview.x + preview.w), PREVIEW_GAP_PX);
        assert_eq!(preview.y, 240.);
    }
}

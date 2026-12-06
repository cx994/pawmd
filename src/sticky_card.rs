use crate::capsule_scheduler::RectF;
use crate::design::{Button, ButtonSize, MenuItem, Popover, color};
use crate::on_top::{self, DisplayArea};
use crate::settings::tr;
use crate::sticky_content::{self, StickyNoteBody};
use crate::sticky_store::{self, MAX_CARD_H, MAX_CARD_W, MIN_CARD_H, MIN_CARD_W};
use crate::ui::{TipExt, TitleBarExt};
use gpui::*;
use std::time::Duration;

pub struct StickyCardView {
    doc_id: String,
    body: Entity<StickyNoteBody>,
    focus: FocusHandle,
    menu: bool,
    resize: Option<(Point<Pixels>, RectF)>,
    save: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl StickyCardView {
    pub fn new(doc_id: String, d: &DisplayArea, rect: RectF, on_top: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        on_top::make_sticky_surface(window);
        on_top::set_bounds_on_display(window, d, rect, cx);
        on_top::set(window, on_top);
        let focus = cx.focus_handle();
        if window.is_window_active() { focus.focus(window, cx); }
        let body = cx.new(|cx| StickyNoteBody::new(doc_id.clone(), focus.clone(), window, cx));
        let id = doc_id.clone();
        let instance = window.window_handle().window_id();
        window.on_window_should_close(cx, move |_, cx| {
            let id = id.clone();
            cx.defer(move |cx| crate::sticky_note::fold_card_instance(&id, instance, cx));
            false
        });
        let bounds = cx.observe_window_bounds(window, move |v, window, cx| {
            if !crate::sticky_note::is_card_instance(&v.doc_id, window.window_handle().window_id(), cx) { return; }
            v.capture_geometry(window, cx);
            v.save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(350)).await;
                let _ = this.update(cx, |v, cx| {
                    if crate::sticky_note::is_card_instance(&v.doc_id, instance, cx) { sticky_store::flush_state(cx); }
                });
            }));
        });
        let activation = cx.observe_window_activation(window, |v, window, cx| {
            if window.is_window_active() && window.focused(cx).is_none() { v.focus.focus(window, cx); }
            else if !window.is_window_active() && v.menu { v.menu = false; cx.notify(); }
        });
        Self { doc_id, body, focus, menu: false, resize: None, save: None, _subs: vec![bounds, activation] }
    }

    pub fn capture_geometry(&mut self, window: &Window, cx: &mut App) {
        let Some((d, rect)) = on_top::window_anchor_on_display(window, cx) else { return };
        sticky_store::mutate_in_memory(cx, |s| {
            if let Some(pin) = s.get_pinned_mut(&self.doc_id) { pin.set_placement(d.legacy_bounds(rect), Some(d.anchor(rect))); }
        });
    }

    pub fn invalidate(&self, cx: &mut Context<Self>) {
        self.body.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub fn finish_geometry(&mut self, window: &Window, cx: &mut App) {
        self.save = None;
        self.capture_geometry(window, cx);
        sticky_store::flush_state(cx);
    }

    fn fold(&self, window: &Window, cx: &mut Context<Self>) {
        let id = self.doc_id.clone();
        let instance = window.window_handle().window_id();
        cx.defer(move |cx| crate::sticky_note::fold_card_instance(&id, instance, cx));
    }
}

impl Render for StickyCardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = sticky_content::card(&self.doc_id, cx).map_or_else(|| tr("便签", "Sticky").into(), |c| c.title.clone());
        let (opacity, top) = sticky_store::with_state(cx, |s| s.get_pinned(&self.doc_id).map_or((94, true), |p| (p.opacity, p.on_top)));
        let more = self.menu.then(|| {
            let mut menu = Popover::new("desktop-card-menu").menu().fit((f32::from(window.viewport_size().height) - 42.).max(0.)).absolute().top(px(36.)).right(px(6.)).w(px(158.))
                .child(MenuItem::new("card-on-top").label(tr("窗口置顶", "Always on top")).checked(top)
                    .on_click(cx.listener(move |v, _, window, cx| {
                        sticky_store::mutate(cx, |s| if let Some(p) = s.get_pinned_mut(&v.doc_id) { p.on_top = !top; });
                        on_top::set(window, !top);
                        v.menu = false; cx.notify();
                    })));
            for value in [65, 80, 90, 100] {
                menu = menu.child(MenuItem::new(("card-opacity", value as usize)).label(format!("{value}%")).checked(opacity == value)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        sticky_store::mutate(cx, |s| if let Some(p) = s.get_pinned_mut(&v.doc_id) { p.opacity = value; });
                        v.menu = false; cx.notify();
                    })));
            }
            menu
        });
        let (accent, _) = crate::sticky_note::sticky_accent(&self.doc_id, crate::theme::dark());
        let (surface_bg, surface_rim) = crate::sticky_note::surface_chrome(opacity);
        let drag_title = div().h_full().flex_1().min_w_0().flex().items_center().gap(px(7.)).pl(px(6.))
            .child(div().w(px(3.5)).h(px(15.)).flex_none().rounded_full().bg(accent))
            .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(title));
        let drag_title = if cfg!(target_os = "windows") {
            drag_title.title_bar()
        } else {
            drag_title.on_mouse_down(MouseButton::Left, |ev, w, _| { if ev.click_count == 1 { w.start_window_move(); } })
        };
        div().size_full().flex().flex_col().overflow_hidden().rounded(px(14.)).border_1().border_color(surface_rim)
            .font_family(crate::theme::ui_family()).text_color(color::foreground()).bg(surface_bg)
            .track_focus(&self.focus).key_context("StickyCard")
            .on_action(cx.listener(|v, _: &crate::app::CloseWindow, window, cx| v.fold(window, cx)))
            .id("desktop-card")
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if v.menu { v.menu = false; cx.notify(); }
                    else { v.fold(window, cx); }
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, window, cx| {
                let Some((cursor, start)) = v.resize else { return };
                if ev.pressed_button != Some(MouseButton::Left) { v.resize = None; return; }
                if let Some((d, rect)) = on_top::window_anchor_on_display(window, cx) {
                    let w = (start.w + f32::from(ev.position.x - cursor.x)).clamp(MIN_CARD_W, MAX_CARD_W)
                        .min((d.area.width - rect.x).max(1.));
                    let h = (start.h + f32::from(ev.position.y - cursor.y)).clamp(MIN_CARD_H, MAX_CARD_H)
                        .min((d.area.height - rect.y).max(1.));
                    let next = RectF { w, h, ..rect };
                    if !rect.near(next) { on_top::set_bounds_on_display(window, &d, next, cx); }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, _| { v.resize = None; }))
            .child(div().h(px(40.)).flex_none().flex().items_center().px(px(6.)).gap(px(4.)).border_b_1().border_color(color::border())
                .child(drag_title)
                .child(Button::ghost("card-more").sized(ButtonSize::Xs).icon("ellipsis").on_click(cx.listener(|v, _, _, cx| { v.menu = !v.menu; cx.notify(); })))
                .child(Button::ghost("card-fold").sized(ButtonSize::Xs).icon("minus").tip(tr("收回胶囊", "Fold into capsule"), None)
                    .on_click(cx.listener(|v, _, window, cx| v.fold(window, cx))))
                .child(Button::ghost("card-unpin").sized(ButtonSize::Xs).icon("x").tip(tr("取消贴到桌面", "Unpin from desktop"), None)
                    .on_click(cx.listener(|v, _, _, cx| { let id = v.doc_id.clone(); cx.defer(move |cx| crate::sticky_note::unpin_from_desktop(&id, cx)); }))))
            .child(self.body.clone())
            .child(div().absolute().bottom_0().right_0().size(px(15.)).flex().items_end().justify_end().cursor_nwse_resize()
                .on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, w, cx| {
                    v.resize = on_top::window_anchor_on_display(w, cx).map(|(_, r)| (ev.position, r));
                    cx.stop_propagation();
                }))
                .p(px(3.)).child(div().size(px(6.)).border_r_2().border_b_2().border_color(color::border())))
            .children(more)
    }
}

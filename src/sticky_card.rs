use crate::capsule_scheduler::RectF;
use crate::design::{Button, ButtonSize, MenuItem, MenuLabel, MenuSeparator, Popover, color};
use crate::on_top::{self, DisplayArea};
use crate::settings::tr;
use crate::sticky_content::{self, StickyNoteBody};
use crate::sticky_store::{self, MAX_CARD_H, MAX_CARD_W, MIN_CARD_H, MIN_CARD_W};
use crate::ui::{TipExt, TitleBarExt};
use gpui::{prelude::FluentBuilder, *};
use std::time::Duration;

pub struct StickyCardView {
    doc_id: String,
    source: Option<String>,
    body: Entity<StickyNoteBody>,
    focus: FocusHandle,
    menu: bool,
    resize: Option<(Point<Pixels>, RectF)>,
    programmatic_until: Option<web_time::Instant>,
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
            if v.programmatic_until.is_some_and(|t| web_time::Instant::now() < t) && !on_top::primary_mouse_down() { return; }
            v.capture_geometry(window, cx);
            v.save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(350)).await;
                let _ = this.update(cx, |v, cx| {
                    if crate::sticky_note::is_card_instance(&v.doc_id, instance, cx) { sticky_store::schedule_save(cx); }
                });
            }));
        });
        let activation = cx.observe_window_activation(window, |v, window, cx| {
            if window.is_window_active() && window.focused(cx).is_none() { v.focus.focus(window, cx); }
            else if !window.is_window_active() && v.menu { v.menu = false; cx.notify(); }
        });
        let source = sticky_store::collected_label(&doc_id, cx);
        Self { doc_id, source, body, focus, menu: false, resize: None,
            programmatic_until: Some(web_time::Instant::now() + Duration::from_millis(240)),
            save: None, _subs: vec![bounds, activation] }
    }

    fn move_to_display(&mut self, target: DisplayArea, window: &mut Window, cx: &mut Context<Self>) {
        let cur = on_top::window_anchor_on_display(window, cx).map(|(_, r)| r);
        let w = cur.map_or(sticky_store::DEFAULT_CARD_W, |r| r.w);
        let h = cur.map_or(sticky_store::DEFAULT_CARD_H, |r| r.h);
        let area = Bounds::new(point(px(0.), px(0.)), size(px(target.area.width), px(target.area.height)));
        let raw_x = cur.map_or((target.area.width - w) / 2., |r| r.x);
        let raw_y = cur.map_or(64., |r| r.y);
        let [x, y, w, h] = sticky_store::clamp_card_bounds([raw_x, raw_y, w, h], area);
        let rect = RectF { x, y, w, h }.clamped(target.area);
        self.programmatic_until = Some(web_time::Instant::now() + Duration::from_millis(260));
        on_top::set_bounds_on_display(window, &target, rect, cx);
        let legacy = target.legacy_bounds(rect);
        let anchor = target.anchor(rect);
        let doc_id = self.doc_id.clone();
        sticky_store::mutate_deferred(cx, |s| {
            if let Some(pin) = s.get_pinned_mut(&doc_id) { pin.set_placement(legacy, Some(anchor)); }
        });
    }

    pub fn capture_geometry(&mut self, window: &Window, cx: &mut App) {
        let Some((d, rect)) = on_top::window_anchor_on_display(window, cx) else { return };
        sticky_store::mutate_in_memory(cx, |s| {
            if let Some(pin) = s.get_pinned_mut(&self.doc_id) { pin.set_placement(d.legacy_bounds(rect), Some(d.anchor(rect))); }
        });
    }

    pub fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.source = sticky_store::collected_label(&self.doc_id, cx);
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
        let source = self.source.clone();
        let more = self.menu.then(|| {
            let displays = on_top::list_displays(cx);
            let current_display = on_top::window_anchor_on_display(window, cx).map(|(d, _)| d.id());
            let mut menu = Popover::new("desktop-card-menu").menu().fit((f32::from(window.viewport_size().height) - 42.).max(0.)).absolute().top(px(36.)).right(px(6.)).w(px(if displays.len() > 1 { 224. } else { 158. }))
                .child(MenuItem::new("card-on-top").label(tr("窗口置顶", "Always on top")).checked(top)
                    .on_click(cx.listener(move |v, _, window, cx| {
                        sticky_store::mutate_deferred(cx, |s| if let Some(p) = s.get_pinned_mut(&v.doc_id) { p.on_top = !top; });
                        on_top::set(window, !top);
                        v.menu = false; cx.notify();
                    })));
            for value in [65, 80, 90, 100] {
                menu = menu.child(MenuItem::new(("card-opacity", value as usize)).label(format!("{value}%")).checked(opacity == value)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        sticky_store::mutate_deferred(cx, |s| if let Some(p) = s.get_pinned_mut(&v.doc_id) { p.opacity = value; });
                        v.menu = false; cx.notify();
                    })));
            }
            if displays.len() > 1 {
                menu = menu.child(MenuSeparator::new()).child(MenuLabel::new(tr("移动到屏幕", "Move to Display")));
                for (ix, d) in displays.into_iter().enumerate() {
                    let id = d.id;
                    menu = menu.child(MenuItem::new(("card-display", ix)).label(d.label).checked(current_display == Some(id))
                        .on_click(cx.listener(move |v, _, window, cx| {
                            v.menu = false;
                            if let Some(target) = on_top::display_by_id(id, cx) {
                                v.move_to_display(target, window, cx);
                            }
                            cx.notify();
                        })));
                }
            }
            menu.child(MenuSeparator::new())
                .child(MenuItem::new("card-open-main").label(tr("在主窗打开", "Open in main window"))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.menu = false;
                        let id = v.doc_id.clone();
                        cx.defer(move |cx| crate::reminder_service::jump_to_item(id, String::new(), cx));
                        cx.notify();
                    })))
                .child(MenuItem::new("card-menu-fold").label(tr("折叠为独立胶囊", "Fold into capsule"))
                    .on_click(cx.listener(|v, _, w, cx| v.fold(w, cx))))
                .child(MenuItem::new("card-menu-unpin").label(tr("取消贴到桌面", "Unpin from Desktop"))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let id = v.doc_id.clone();
                        cx.defer(move |cx| crate::sticky_note::unpin_from_desktop(&id, cx));
                    })))
                .when(source.is_some(), |m| m.child(MenuItem::new("card-remove-sticky").label(tr("移出便签", "Remove from Stickies"))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let id = v.doc_id.clone();
                        cx.defer(move |cx| sticky_store::change_collection(vec![id], false, cx));
                    }))))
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
                .on_mouse_down(MouseButton::Right, cx.listener(|v, _, _, cx| { v.menu = !v.menu; cx.notify(); cx.stop_propagation(); }))
                .child(drag_title)
                .children(source.map(|path| div().max_w(px(100.)).overflow_hidden().child(crate::design::Badge::chip(path, 2))))
                .child(Button::ghost("card-more").sized(ButtonSize::Xs).icon("ellipsis").on_click(cx.listener(|v, _, _, cx| { v.menu = !v.menu; cx.notify(); })))
                .child(Button::ghost("card-fold").sized(ButtonSize::Xs).icon("minus").tip(tr("折叠为独立胶囊", "Fold into capsule"), None)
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

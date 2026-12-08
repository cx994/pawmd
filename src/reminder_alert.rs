//! Strong reminder popup window: always-on-top (`on_top::set`), calm editorial
//! layout matching PawMD's shadcn Nova + Vega design system, with one-click
//! Complete, unified borderless Snooze strip, Jump-to-Block, and Dismiss.

use crate::design::{Badge, Button, ButtonSize, Separator, color, focus, geo, icon};
use crate::reminder_service::{self, DueAlert};
use crate::settings::tr;
use crate::ui::{TipExt, TitleBarExt};
use fdl_core::tasks::{HOUR_MS, MINUTE_MS};
use gpui::{prelude::FluentBuilder, *};

struct AlertHandle(Option<WindowHandle<ReminderAlertView>>);
impl Global for AlertHandle {}

pub struct ReminderAlertView {
    scroll: ScrollHandle,
    focus: FocusHandle,
}

fn close_and_snooze_all(cx: &mut App) {
    if cx.has_global::<AlertHandle>()
        && let Some(h) = cx.global_mut::<AlertHandle>().0.take()
    {
        let _ = h.update(cx, |_, window, _| window.remove_window());
    }
    let now_ms = crate::time::now_ms() as i64;
    reminder_service::snooze_all_alerts(now_ms + 15 * MINUTE_MS, cx);
}

impl ReminderAlertView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::on_top::set(window, true);
        reminder_service::flash_window(window);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        window.on_window_should_close(cx, |_, cx| {
            if cx.has_global::<AlertHandle>() {
                cx.global_mut::<AlertHandle>().0 = None;
            }
            cx.defer(|cx| {
                let now_ms = crate::time::now_ms() as i64;
                reminder_service::snooze_all_alerts(now_ms + 15 * MINUTE_MS, cx);
            });
            true
        });
        Self { scroll: ScrollHandle::new(), focus }
    }
}

/// Show (or bring to front & refresh) the strong reminder alert window.
pub fn show(cx: &mut App) {
    if crate::devtools::scripted() { return; }
    let alerts = reminder_service::pending_alerts(cx);
    if alerts.is_empty() { return; }

    if let Some(handle) = cx.try_global::<AlertHandle>().and_then(|h| h.0)
        && handle.update(cx, |_, window, cx| {
            crate::on_top::set(window, true);
            reminder_service::flash_window(window);
            window.activate_window();
            cx.notify();
        }).is_ok()
    {
        cx.activate(true);
        return;
    }

    let wanted_h = (94. + alerts.len().min(3) as f32 * 124.).clamp(220., 480.);
    let wanted = size(px(440.), px(wanted_h));
    let display = crate::on_top::active_or_cursor_display(cx);
    let (window_bounds, display_id) = match &display {
        Some(d) => {
            let w = 440.0_f32.min((d.area.width - 32.).max(320.));
            let h = wanted_h.min((d.area.height - 64.).max(200.));
            let x = (d.area.width - w - 24.).max(16.).round();
            let y = (d.area.height - h - 24.).max(16.).round();
            let rect = crate::capsule_scheduler::RectF { x, y, w, h }.clamped(d.area);
            (d.initial_bounds(rect), Some(d.id()))
        }
        None => (WindowBounds::Windowed(Bounds::centered(None, wanted, cx)), None),
    };

    let res = cx.open_window(WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        window_background: crate::theme::window_background(),
        app_id: Some(crate::APP_ID.into()),
        window_decorations: if cfg!(target_os = "linux") { Some(WindowDecorations::Client) } else { None },
        titlebar: Some(TitlebarOptions {
            title: Some(tr("到期提醒", "Reminders Due").into()),
            appears_transparent: cfg!(any(target_os = "macos", target_os = "windows")),
            traffic_light_position: Some(crate::focus::lights_at()),
        }),
        window_min_size: Some(size(px(380.), px(210.))),
        app_owns_titlebar_drag: true,
        focus: true,
        ..Default::default()
    }, |window, cx| cx.new(|cx| ReminderAlertView::new(window, cx)));

    if let Ok(handle) = res {
        cx.set_global(AlertHandle(Some(handle)));
        cx.activate(true);
    }
}

/// Refresh the alert window if it is currently open.
pub fn refresh(cx: &mut App) {
    if let Some(handle) = cx.try_global::<AlertHandle>().and_then(|h| h.0) {
        let _ = handle.update(cx, |_, _, cx| cx.notify());
    }
}

/// Close the alert window when no pending alerts remain.
pub fn close_if_empty(cx: &mut App) {
    if !reminder_service::pending_alerts(cx).is_empty() { return; }
    if cx.has_global::<AlertHandle>()
        && let Some(handle) = cx.global_mut::<AlertHandle>().0.take()
    {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

fn overdue_text(expire_ms: i64, now_ms: i64) -> (String, bool) {
    let diff = now_ms - expire_ms;
    if diff <= MINUTE_MS {
        (tr("刚刚到期", "Due now").into(), false)
    } else if diff < HOUR_MS {
        let m = diff / MINUTE_MS;
        (crate::localized_format!("已逾期 {m} 分钟", "Overdue {m}m"), true)
    } else if diff < fdl_core::tasks::DAY_MS {
        let h = diff / HOUR_MS;
        (crate::localized_format!("已逾期 {h} 小时", "Overdue {h}h"), true)
    } else {
        let d = diff / fdl_core::tasks::DAY_MS;
        (crate::localized_format!("已逾期 {d} 天", "Overdue {d}d"), true)
    }
}

/// Reusable alert item row (used by both the live alert window and 组件库).
pub fn render_alert_row(
    ix: usize,
    alert: &DueAlert,
    now_ms: i64,
    on_done: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_snooze: impl Fn(&'static str, i64, &mut Window, &mut App) + Clone + 'static,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let g = geo();
    let is_todo = alert.item.is_todo;
    let expire = alert.item.reminder.map_or(alert.effective_notify_ms, |r| r.expire);
    let (due_label, overdue) = overdue_text(expire, now_ms);
    let repeat_label = alert.item.reminder.and_then(|r| r.repeat).map(|rep| format!("↻ {}", rep.format_token()));
    let nag = alert.nag_count;
    let body = if alert.item.text.is_empty() { tr("（无内容）", "(No text)").to_string() } else { alert.item.text.clone() };

    let snooze_chip = |slot: usize, label: &'static str, target_ms: i64| {
        let on_snooze = on_snooze.clone();
        Button::ghost(("al-snz", ix * 10 + slot))
            .sized(ButtonSize::Xs)
            .label(label)
            .on_click(move |_, window, cx| on_snooze(label, target_ms, window, cx))
    };

    let accent_color = if overdue { color::destructive() } else { color::warning() };

    div()
        .id(("al-item", ix))
        .w_full()
        .px(px(18.))
        .py(px(15.))
        .flex()
        .gap(px(12.))
        .child(
            div()
                .w(px(3.))
                .flex_none()
                .my(px(2.))
                .rounded_full()
                .bg(accent_color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .text_size(px(g.text_xs))
                                .text_color(color::muted_foreground())
                                .child(icon("file-text", 12., color::muted_foreground()))
                                .child(div().truncate().child(alert.item.doc_title.clone()))
                                .when_some(repeat_label, |d, rep| {
                                    d.child(div().flex_none().text_size(px(g.text_xs)).text_color(color::muted_foreground()).child(format!("· {rep}")))
                                }),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when(nag > 1, |d| {
                                    d.child(Badge::colored(
                                        crate::localized_format!("第 {nag} 次", "#{nag}"),
                                        (color::warning_soft(), color::warning_foreground()),
                                    ))
                                })
                                .child(
                                    div()
                                        .text_size(px(g.text_xs))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if overdue { color::destructive() } else { color::warning_foreground() })
                                        .child(due_label),
                                ),
                        ),
                )
                .child(
                    div()
                        .pt(px(6.))
                        .pb(px(12.))
                        .text_size(px(g.text))
                        .line_height(px(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::foreground())
                        .child(body),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .when(is_todo, |d| {
                                    d.child(
                                        Button::primary(("al-done", ix))
                                            .sized(ButtonSize::Tool)
                                            .icon("check")
                                            .label(tr("完成", "Done"))
                                            .on_click(on_done),
                                    )
                                })
                                .child(
                                    div()
                                        .h(px(28.))
                                        .px(px(2.))
                                        .rounded(px(g.menu_row_r))
                                        .bg(color::muted())
                                        .flex()
                                        .items_center()
                                        .gap(px(2.))
                                        .child(snooze_chip(1, "5m", now_ms + 5 * MINUTE_MS))
                                        .child(snooze_chip(2, "15m", now_ms + 15 * MINUTE_MS))
                                        .child(snooze_chip(3, "1h", now_ms + HOUR_MS))
                                        .child(snooze_chip(4, tr("明早", "Tomorrow"), reminder_service::tomorrow_morning_ms(now_ms))),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .child(
                                    Button::ghost(("al-open", ix))
                                        .sized(ButtonSize::Tool)
                                        .icon("arrow-right")
                                        .tip(tr("跳到原文", "Open in note"), None)
                                        .on_click(on_open),
                                )
                                .child(
                                    Button::ghost(("al-dismiss", ix))
                                        .sized(ButtonSize::Tool)
                                        .label(tr("忽略", "Dismiss"))
                                        .on_click(on_dismiss),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn alert_item(ix: usize, alert: &DueAlert, now_ms: i64, cx: &mut Context<ReminderAlertView>) -> AnyElement {
    let doc_id = alert.item.doc_id.clone();
    let block_ref = alert.item.block_ref.clone();
    let prev_rem = alert.item.reminder;
    let key = alert.key.clone();

    let d_done = doc_id.clone();
    let r_done = block_ref.clone();
    let d_snz = doc_id.clone();
    let r_snz = block_ref.clone();
    let d_open = doc_id;
    let r_open = block_ref;

    render_alert_row(
        ix,
        alert,
        now_ms,
        cx.listener(move |_, _, _, cx| {
            let d = d_done.clone();
            let r = r_done.clone();
            cx.defer(move |cx| reminder_service::toggle_todo_with_feedback(d, r, true, prev_rem, false, cx));
        }),
        move |label, target_ms, _, cx| {
            let d = d_snz.clone();
            let r = r_snz.clone();
            let msg = crate::localized_format!("已推迟（{label}）", "Snoozed ({label})");
            cx.defer(move |cx| reminder_service::snooze_with_feedback(d, r, target_ms, prev_rem, msg, false, false, cx));
        },
        cx.listener(move |_, _, _, cx| {
            let d = d_open.clone();
            let r = r_open.clone();
            cx.defer(move |cx| reminder_service::jump_to_item(d, r, cx));
        }),
        cx.listener(move |_, _, _, cx| {
            let k = key.clone();
            cx.defer(move |cx| reminder_service::dismiss_alert(&k, cx));
        }),
    )
}

impl Render for ReminderAlertView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let g = geo();
        let alerts = reminder_service::pending_alerts(cx);
        let now_ms = crate::time::now_ms() as i64;
        let count = alerts.len();
        let any_overdue = alerts.iter().any(|a| {
            let expire = a.item.reminder.map_or(a.effective_notify_ms, |r| r.expire);
            now_ms - expire > MINUTE_MS
        });
        let (dot_soft, dot_fg) = if any_overdue {
            (color::destructive_soft(), color::destructive())
        } else {
            (color::warning_soft(), color::warning())
        };

        // Clean single-purpose header: only the left title area is draggable so
        // HTCAPTION never steals clicks from the close button; on Windows the
        // close button uses native WindowControlArea::Close (async WM_CLOSE) so
        // closing never races with WM_LBUTTONUP or tooltips.
        let close_btn: AnyElement = if cfg!(target_os = "windows") {
            let (close_hover, close_active) = crate::design::toolbar::ghost_fills(false);
            div()
                .id("al-close")
                .size(px(28.))
                .rounded(px(g.menu_row_r))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .occlude()
                .window_control_area(WindowControlArea::Close)
                .hover(move |s| s.bg(close_hover))
                .active(move |s| s.bg(close_active))
                .child(icon("x", 16., color::muted_foreground()))
                .into_any_element()
        } else {
            Button::ghost("al-close")
                .sized(ButtonSize::Tool)
                .icon("x")
                .tip(tr("关闭并推迟 15 分钟", "Close & snooze 15m"), None)
                .on_click(cx.listener(|_, _, _, cx| cx.defer(close_and_snooze_all)))
                .into_any_element()
        };

        let header = div()
            .h(px(48.))
            .pr(px(12.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl(px(18.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .title_bar()
                    .child(
                        div()
                            .size(px(22.))
                            .rounded_full()
                            .bg(dot_soft)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(px(7.)).rounded_full().bg(dot_fg)),
                    )
                    .child(
                        div()
                            .text_size(px(g.text))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color::foreground())
                            .child(tr("到期提醒", "Reminders Due")),
                    )
                    .when(count > 0, |d| {
                        d.child(Badge::new(count.to_string()))
                    }),
            )
            .child(close_btn);

        let mut list = div().flex().flex_col();
        if alerts.is_empty() {
            list = list.child(
                div()
                    .py(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(g.text))
                    .text_color(color::muted_foreground())
                    .child(tr("暂无待处理提醒", "All reminders handled")),
            );
        } else {
            let n = alerts.len();
            for (ix, a) in alerts.iter().enumerate() {
                list = list.child(alert_item(ix, a, now_ms, cx));
                if ix + 1 < n {
                    list = list.child(div().px(px(18.)).child(Separator::new()));
                }
            }
        }

        let footer = (count > 1).then(|| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .child(Separator::new())
                .child(
                    div()
                        .h(px(42.))
                        .px(px(16.))
                        .bg(color::muted_half())
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(4.))
                        .child(
                            Button::ghost("al-snooze-all")
                                .sized(ButtonSize::Xs)
                                .label(tr("全部推迟 15m", "Snooze all 15m"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.defer(move |cx| reminder_service::snooze_all_alerts(now_ms + 15 * MINUTE_MS, cx));
                                })),
                        )
                        .child(
                            Button::ghost("al-dismiss-all")
                                .sized(ButtonSize::Xs)
                                .label(tr("全部忽略", "Dismiss all"))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.defer(reminder_service::dismiss_all_alerts);
                                })),
                        ),
                )
        });

        focus::root(
            div()
                .id("reminder-alert-root")
                .size_full()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" && !ev.keystroke.modifiers.modified() {
                        cx.stop_propagation();
                        cx.defer(close_and_snooze_all);
                    }
                }))
                .flex()
                .flex_col()
                .bg(color::background())
                .border_1()
                .border_color(color::border())
                .text_color(color::foreground())
                .font_family(crate::theme::ui_family())
                .child(header)
                .child(Separator::new())
                .child(
                    div()
                        .id("al-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(list)
                        .child(crate::design::scroll::bar("al-scroll", &self.scroll, 0.)),
                )
                .children(footer),
        )
    }
}

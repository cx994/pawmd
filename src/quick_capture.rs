//! Bottom-Center Global Quick Capture Bar (`Alt+Q` / `⌥ Q`):
//! transient frameless floating HUD (`WindowKind::PopUp` + `WindowBackgroundAppearance::Transparent`),
//! 520×48px concentric Vega geometry (`16px` outer / `6px` pad / `10px` inner controls), centered
//! `48px` above the bottom of the active display's work area.
//!
//! - Press `Alt+Q` anywhere to summon & focus immediately
//! - Press `Tab` to flip between 待办 (Todo) and 便签 (Sticky `.md`) without losing typed text
//! - Live natural-time recognition (`18:30`, `明天 10:00`, `15m后`) renders a dismissible sky pill
//! - Press `Enter` to save, auto-close, restore focus to the previous app, and flash a 2.6s receipt
//!   directly inside the edge-docked sticky capsule; press `Shift+Enter` to save and stay open
//! - Press `Esc` or click outside to dismiss cleanly without stealing workflow focus

use crate::design::{Button, ButtonSize, Kbd, chip, color, icon};
use crate::input::{TextField, TextFieldEvent};
use crate::reminder_service;
use crate::settings::tr;
use fdl_core::tasks;
use gpui::*;

const BAR_W: f32 = 520.;
const BAR_H: f32 = 48.;
const BOTTOM_OFFSET: f32 = 48.;
const GUTTER_X: f32 = 0.;
const GUTTER_TOP: f32 = 0.;
const GUTTER_BOT: f32 = 0.;

struct CaptureHandle(Option<WindowHandle<QuickCaptureView>>);
impl Global for CaptureHandle {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Todo,
    Note,
}

impl CaptureMode {
    fn from_pref(s: &str) -> Self {
        if s == "note" { Self::Note } else { Self::Todo }
    }
    fn as_pref(self) -> &'static str {
        match self {
            Self::Todo => "todos",
            Self::Note => "note",
        }
    }
}

pub struct QuickCaptureView {
    mode: CaptureMode,
    input: Entity<TextField>,
    suppress_time_for: Option<String>,
    prev_hwnd: usize,
    closing: bool,
    _subs: Vec<Subscription>,
}

fn time_chip_label(expire_ms: i64, whole_day: bool, now_ms: i64) -> String {
    let today = tasks::local_day(now_ms);
    let day = tasks::local_day(expire_ms);
    if whole_day {
        if day <= today {
            return tr("今天", "Today").into();
        }
        if day == today + 1 {
            return tr("明天", "Tomorrow").into();
        }
        return crate::editor::reminder::time_string(expire_ms, false, now_ms);
    }
    let (_, _, _, h, m) = crate::time::civil(expire_ms.max(0) as u64 / 1000);
    if day <= today {
        format!("{h:02}:{m:02}")
    } else if day == today + 1 {
        crate::localized_format!("明天 {h:02}:{m:02}", "Tom {h:02}:{m:02}")
    } else {
        crate::editor::reminder::time_string(expire_ms, true, now_ms)
    }
}

fn placeholder_for(mode: CaptureMode, cx: &App) -> String {
    match mode {
        CaptureMode::Todo => tr("输入待办，如 18:30 发会议纪要…", "Add to-do, e.g. 18:30 send notes…").to_string(),
        CaptureMode::Note => {
            let target = crate::sticky_store::default_sticky_label(cx);
            crate::localized_format!("随手记一行到 {target}…", "Jot a line to {target}…")
        }
    }
}

/// Reusable visual shell for the Quick Capture Bar (used by both the live HUD window and 组件库).
pub fn render_capture_shell(
    id: impl Into<ElementId>,
    mode: CaptureMode,
    input_el: AnyElement,
    has_text: bool,
    time_chip: Option<String>,
    on_toggle_mode: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_clear_time: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_submit: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let dark = crate::theme::dark();
    let is_todo = mode == CaptureMode::Todo;
    // Elevated neutral control on #262626 in dark mode (DESIGN_SYSTEM.md 偏差 C)
    let mode_bg: Hsla = rgb(if dark { 0x363636 } else { 0xf3f3f2 }).into();
    let mode_hover: Hsla = rgb(if dark { 0x424242 } else { 0xe8e8e6 }).into();
    let (sky_bg, sky_fg) = chip::colors(8);

    let mode_btn = div()
        .id("qc-mode-btn")
        .flex_none()
        .h(px(36.))
        .pl(px(10.))
        .pr(px(8.))
        .rounded(px(10.))
        .bg(mode_bg)
        .border_1()
        .border_color(color::input())
        .hover(move |s| s.bg(mode_hover))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .on_click(on_toggle_mode)
        .child(icon(if is_todo { "todo-check" } else { "file-text" }, 14., color::muted_foreground()))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::foreground())
                .child(if is_todo { tr("待办", "Todo") } else { tr("便签", "Note") }),
        )
        .child(Kbd::new("Tab"));

    let chip_el = time_chip.map(|t| {
        div()
            .id("qc-time-chip")
            .flex_none()
            .h(px(24.))
            .pl(px(8.))
            .pr(px(4.))
            .rounded_full()
            .bg(sky_bg)
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(sky_fg)
            .child(icon("ft-date", 12., sky_fg))
            .child(t)
            .child(
                div()
                    .id("qc-time-clear")
                    .size(px(16.))
                    .rounded_full()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(color::accent_hover()))
                    .on_click(on_clear_time)
                    .child(icon("x", 10., sky_fg)),
            )
    });

    let right_el: AnyElement = if has_text {
        Button::primary("qc-submit")
            .sized(ButtonSize::Default)
            .label(if is_todo { tr("记入待办 ↵", "Save Todo ↵") } else { tr("记入便签 ↵", "Save Note ↵") })
            .on_click(on_submit)
            .into_any_element()
    } else {
        div()
            .flex_none()
            .pr(px(6.))
            .flex()
            .items_center()
            .child(Kbd::new("Esc"))
            .into_any_element()
    };

    div()
        .id(id)
        .w(px(BAR_W))
        .min_h(px(BAR_H))
        .p(px(6.))
        .rounded(px(16.))
        .bg(color::popover())
        .border_1()
        .border_color(color::border())
        .flex()
        .items_center()
        .gap(px(8.))
        .child(mode_btn)
        .child(div().flex_1().min_w_0().px(px(2.)).child(input_el))
        .children(chip_el)
        .child(right_el)
}

impl QuickCaptureView {
    fn new(prev_hwnd: usize, display: Option<&crate::on_top::DisplayArea>, local_rect: crate::capsule_scheduler::RectF, fallback_bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mode = CaptureMode::from_pref(&crate::settings::prefs().quick_capture_mode);
        crate::on_top::make_borderless_transparent(window);
        if let Some(d) = display {
            crate::on_top::set_bounds_on_display(window, d, local_rect, cx);
        } else {
            crate::on_top::set_bounds(window, fallback_bounds.origin, fallback_bounds.size);
        }
        crate::on_top::set(window, true);
        crate::on_top::force_foreground(window);

        let ph = placeholder_for(mode, cx);
        let input = cx.new(|cx| {
            let mut f = TextField::new(ph, cx);
            f.size = 14.;
            f.line_height = 22.;
            f.tab_events = true;
            f
        });
        let focus_h = input.read(cx).focus_handle(cx);
        window.focus(&focus_h, cx);

        let s1 = cx.subscribe_in(&input, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
            TextFieldEvent::Changed => {
                let raw = v.input.read(cx).text.trim();
                if v.suppress_time_for.as_deref().is_some_and(|s| s != raw) {
                    v.suppress_time_for = None;
                }
                cx.notify();
            }
            TextFieldEvent::Tab | TextFieldEvent::ShiftTab => {
                v.toggle_mode(window, cx);
            }
            TextFieldEvent::Submit => {
                v.submit(false, window, cx);
            }
            TextFieldEvent::ShiftSubmit => {
                v.submit(true, window, cx);
            }
            TextFieldEvent::Cancel => {
                v.dismiss(window, cx);
            }
            _ => {}
        });

        let s2 = cx.observe_window_activation(window, |v, window, cx| {
            if !window.is_window_active() && !v.closing {
                v.dismiss_without_restore(window, cx);
            }
        });

        window.on_window_should_close(cx, |_, cx| {
            cx.set_global(CaptureHandle(None));
            true
        });

        Self {
            mode,
            input,
            suppress_time_for: None,
            prev_hwnd,
            closing: false,
            _subs: vec![s1, s2],
        }
    }

    fn toggle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = match self.mode {
            CaptureMode::Todo => CaptureMode::Note,
            CaptureMode::Note => CaptureMode::Todo,
        };
        let ph = placeholder_for(self.mode, cx);
        self.input.update(cx, |f, cx| f.set_placeholder(ph, cx));
        let focus_h = self.input.read(cx).focus_handle(cx);
        window.focus(&focus_h, cx);

        let mut p = crate::settings::prefs();
        p.quick_capture_mode = self.mode.as_pref().into();
        let _ = crate::settings::save(&p);
        cx.notify();
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing { return; }
        self.closing = true;
        let prev = self.prev_hwnd;
        cx.set_global(CaptureHandle(None));
        window.remove_window();
        cx.defer(move |_| crate::on_top::restore_foreground(prev));
    }

    fn dismiss_without_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing { return; }
        self.closing = true;
        cx.set_global(CaptureHandle(None));
        window.remove_window();
    }

    fn submit(&mut self, keep_open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).text.trim().to_string();
        if raw.is_empty() { return; }
        let mode = self.mode;
        let parse_time = self.suppress_time_for.as_deref() != Some(raw.as_str());
        let now_ms = crate::time::now_ms() as i64;
        let parsed_label = if mode == CaptureMode::Todo && parse_time {
            tasks::extract_natural_reminder(&raw, now_ms).1.map(|r| time_chip_label(r.expire, r.whole_day, now_ms))
        } else {
            None
        };

        let handle = window.window_handle().downcast::<QuickCaptureView>();
        cx.defer(move |cx| {
            let result = match mode {
                CaptureMode::Todo => reminder_service::quick_add_todo_opts(&raw, parse_time, cx).map(|_| {
                    match parsed_label {
                        Some(t) => crate::localized_format!("已记待办 · {t}", "Saved · {t}"),
                        None => tr("已记入待办", "Saved to todos").to_string(),
                    }
                }),
                CaptureMode::Note => crate::sticky_note::append_sticky_line(&raw, cx)
                    .map(|()| tr("已记入便签", "Saved to note").to_string()),
            };
            match result {
                Ok(msg) => {
                    crate::sticky_note::show_receipt(msg, cx);
                    if let Some(handle) = handle {
                        let _ = handle.update(cx, |v, window, cx| {
                            v.input.update(cx, |f, cx| f.set_text("", cx));
                            v.suppress_time_for = None;
                            if keep_open {
                                let focus_h = v.input.read(cx).focus_handle(cx);
                                window.focus(&focus_h, cx);
                                cx.notify();
                            } else {
                                v.dismiss(window, cx);
                            }
                        });
                    }
                }
                Err(e) => {
                    crate::sticky_note::show_receipt(crate::settings::diagnostic(&e.to_string()), cx);
                }
            }
        });
    }
}

/// Toggle the Bottom-Center Quick Capture Bar open or closed (`Alt+Q` / `⌥ Q`).
pub fn toggle(cx: &mut App) {
    if crate::devtools::scripted() { return; }
    if let Some(handle) = cx.try_global::<CaptureHandle>().and_then(|h| h.0) {
        let closed = handle.update(cx, |v, window, cx| {
            v.dismiss(window, cx);
            true
        }).unwrap_or(false);
        if closed { return; }
        cx.set_global(CaptureHandle(None));
    }

    let prev_hwnd = crate::on_top::capture_foreground();
    let win_w = BAR_W + GUTTER_X * 2.;
    let win_h = BAR_H + GUTTER_TOP + GUTTER_BOT;
    let display = crate::on_top::active_or_cursor_display(cx);
    let (local_rect, window_bounds, display_id, fallback_bounds) = match &display {
        Some(d) => {
            let x = ((d.area.width - win_w) / 2.).max(0.).round();
            let y = (d.area.height - BOTTOM_OFFSET - BAR_H - GUTTER_TOP).max(16.).round();
            let rect = crate::capsule_scheduler::RectF { x, y, w: win_w, h: win_h }.clamped(d.area);
            let wb = d.initial_bounds(rect);
            let fb = Bounds { origin: point(px(x), px(y)), size: size(px(win_w), px(win_h)) };
            (rect, wb, Some(d.id()), fb)
        }
        None => {
            let x = ((1440. - win_w) / 2.).round();
            let y = (900. - BOTTOM_OFFSET - BAR_H - GUTTER_TOP).max(16.).round();
            let rect = crate::capsule_scheduler::RectF { x, y, w: win_w, h: win_h };
            let fb = Bounds { origin: point(px(x), px(y)), size: size(px(win_w), px(win_h)) };
            (rect, WindowBounds::Windowed(fb), None, fb)
        }
    };

    let res = cx.open_window(WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::PopUp,
        app_id: Some(crate::APP_ID.into()),
        window_decorations: Some(WindowDecorations::Client),
        titlebar: None,
        is_resizable: false,
        is_minimizable: false,
        focus: true,
        ..Default::default()
    }, |window, cx| cx.new(|cx| QuickCaptureView::new(prev_hwnd, display.as_ref(), local_rect, fallback_bounds, window, cx)));

    if let Ok(handle) = res {
        cx.set_global(CaptureHandle(Some(handle)));
        cx.activate(true);
    }
}

impl Render for QuickCaptureView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let raw = self.input.read(cx).text.trim().to_string();
        let has_text = !raw.is_empty();
        let time_chip = if self.mode == CaptureMode::Todo
            && has_text
            && self.suppress_time_for.as_deref() != Some(raw.as_str())
        {
            let now_ms = crate::time::now_ms() as i64;
            tasks::extract_natural_reminder(&raw, now_ms)
                .1
                .map(|r| time_chip_label(r.expire, r.whole_day, now_ms))
        } else {
            None
        };

        let bar = render_capture_shell(
            "qc-bar",
            self.mode,
            self.input.clone().into_any_element(),
            has_text,
            time_chip,
            cx.listener(|v, _, window, cx| v.toggle_mode(window, cx)),
            cx.listener(|v, _, window, cx| {
                let cur = v.input.read(cx).text.trim().to_string();
                v.suppress_time_for = Some(cur);
                let focus_h = v.input.read(cx).focus_handle(cx);
                window.focus(&focus_h, cx);
                cx.notify();
            }),
            cx.listener(|v, _, window, cx| v.submit(false, window, cx)),
        );

        div()
            .size_full()
            .pt(px(GUTTER_TOP))
            .pb(px(GUTTER_BOT))
            .px(px(GUTTER_X))
            .flex()
            .items_start()
            .justify_center()
            .font_family(crate::theme::ui_family())
            .text_color(color::foreground())
            .child(bar)
    }
}

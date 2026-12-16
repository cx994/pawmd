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

use crate::design::{Button, ButtonSize, Kbd, Toast, ToastTone, chip, color, geo, icon};
use crate::input::{TextField, TextFieldEvent};
use crate::reminder_service;
use crate::settings::tr;
use crate::ui::TipExt;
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
    category: Option<tasks::TaskCategory>,
    target: Option<(String, String)>,
    default_label: String,
    prev_hwnd: usize,
    closing: bool,
    _subs: Vec<Subscription>,
}

pub(crate) fn time_chip_label(expire_ms: i64, whole_day: bool, now_ms: i64) -> String {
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
        crate::localized_format!("明天 {h:02}:{m:02}", "Tomorrow {h:02}:{m:02}")
    } else {
        crate::editor::reminder::time_string(expire_ms, true, now_ms)
    }
}

fn tr_target(target: &str) -> String { crate::localized_format!("随手记一行到 {target}…", "Jot a line to {target}…") }

fn default_label(mode: CaptureMode, cx: &App) -> String {
    if mode == CaptureMode::Note { crate::sticky_store::default_sticky_label(cx) } else { String::new() }
}

fn placeholder_for(mode: CaptureMode, label: &str) -> String {
    match mode {
        CaptureMode::Todo => tr("输入待办，如 18:30 发会议纪要…", "Add to-do, e.g. 18:30 send notes…").to_string(),
        CaptureMode::Note => tr_target(label),
    }
}

/// Reusable visual shell for the Quick Capture Bar (used by both the live HUD window and 组件库).
#[allow(clippy::too_many_arguments)]
pub fn render_capture_shell(
    id: impl Into<ElementId>,
    mode: CaptureMode,
    input_el: AnyElement,
    has_text: bool,
    time_chip: Option<String>,
    target_chip: Option<AnyElement>,
    on_toggle_mode: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_clear_time: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_submit: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let g = geo();
    let is_todo = mode == CaptureMode::Todo;
    let (sky_bg, sky_fg) = chip::colors(8);

    let mode_btn = Button::outline("qc-mode-btn")
        .sized(ButtonSize::Default)
        .w_auto()
        .pl(px(10.))
        .pr(px(8.))
        .gap(px(6.))
        .on_click(on_toggle_mode)
        .child(icon(if is_todo { "todo-check" } else { "file-text" }, 14., color::muted_foreground()))
        .child(
            div()
                .text_size(px(g.text_xs))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::foreground())
                .child(if is_todo { tr("待办", "Todo") } else { tr("便签", "Note") }),
        )
        .child(Kbd::new("Tab"));

    let chip_el = time_chip.map(|t| {
        div()
            .id("qc-time-chip")
            .flex_none()
            .h(px(26.))
            .pl(px(8.))
            .pr(px(2.))
            .rounded_full()
            .bg(sky_bg)
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(g.text_xs))
            .font_weight(FontWeight::MEDIUM)
            .text_color(sky_fg)
            .child(icon("ft-date", 12., sky_fg))
            .child(t)
            .child(
                Button::ghost("qc-time-clear")
                    .sized(ButtonSize::Xs)
                    .rounded_full()
                    .icon("x")
                    .on_click(on_clear_time),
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
        .children(target_chip)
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

        let default_label = default_label(mode, cx);
        let ph = placeholder_for(mode, &default_label);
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
                v.submit(false, false, window, cx);
            }
            TextFieldEvent::ShiftSubmit => {
                v.submit(true, false, window, cx);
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
            category: None,
            target: None,
            default_label,
            prev_hwnd,
            closing: false,
            _subs: vec![s1, s2],
        }
    }

    fn cycle_category(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let catalog = crate::sticky_content::category_catalog(cx);
        let keys: Vec<String> = catalog.0.iter().take(8).map(|c| c.key.clone()).collect();
        if keys.is_empty() {
            self.category = None;
        } else {
            let next = self.category.as_ref()
                .and_then(|c| c.tag_key())
                .and_then(|k| keys.iter().position(|x| x == k))
                .map_or(0, |i| i + 1);
            self.category = keys.get(next).map(|k| tasks::TaskCategory::Tag(k.clone()));
        }
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn toggle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = match self.mode {
            CaptureMode::Todo => CaptureMode::Note,
            CaptureMode::Note => CaptureMode::Todo,
        };
        self.target = None;
        self.refresh_target_label(cx);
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

    fn cycle_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default = crate::sticky_store::default_sticky_id(cx);
        let notes = crate::sticky_store::library_members(cx).into_iter()
            .filter(|(id, _)| default.as_ref() != Some(id)).take(8).collect::<Vec<_>>();
        let next = self.target.as_ref().and_then(|(id, _)| notes.iter().position(|(key, _)| key == id)).map_or(0, |i| i + 1);
        self.target = notes.get(next).map(|(id, title)| (id.clone(), fdl_core::model::display_title(title)));
        self.refresh_target_label(cx);
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn refresh_target_label(&mut self, cx: &mut Context<Self>) {
        self.default_label = default_label(self.mode, cx);
        let label = self.target.as_ref().map_or(self.default_label.as_str(), |(_, title)| title);
        let ph = placeholder_for(self.mode, label);
        self.input.update(cx, |f, cx| f.set_placeholder(ph, cx));
    }

    fn submit(&mut self, keep_open: bool, separate: bool, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).text.trim().to_string();
        if raw.is_empty() { return; }
        let mode = self.mode;
        let target = self.target.as_ref().map(|(id, _)| id.clone());
        let category = self.category.clone();
        let cat_pref = category.as_ref().map(|c| {
            let scope = crate::sticky_store::CategoryScope::all(c.clone());
            crate::sticky_store::with_state(cx, |s| s.category_pref(&scope))
        });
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
                CaptureMode::Todo => reminder_service::quick_add_category_todo(
                    category.as_ref(),
                    cat_pref.as_ref().and_then(|p| p.target_doc_id.as_deref()),
                    cat_pref.as_ref().and_then(|p| p.target_top.as_deref()),
                    &raw,
                    parse_time,
                    cx,
                ).map(|_| {
                    match parsed_label {
                        Some(t) => crate::localized_format!("已记待办 · {t}", "Saved · {t}"),
                        None => tr("已记入待办", "Saved to todos").to_string(),
                    }
                }),
                CaptureMode::Note if separate => {
                    let title: String = raw.lines().next().unwrap_or_default().chars().take(60).collect();
                    crate::sticky_store::create_sticky_note(Some(&title), Some(&raw), cx)
                        .map(|_| tr("已新建便签", "New sticky created").to_string())
                }
                CaptureMode::Note => {
                    let valid = target.as_ref().filter(|id| crate::sticky_store::is_library_member(id, cx));
                    let fallback = (target.is_some() && valid.is_none()) || (target.is_none() && crate::sticky_store::default_target_missing(cx));
                    let saved = if let Some(id) = valid { crate::sticky_store::append_line_to_doc(id, &raw, cx) }
                        else { crate::sticky_note::append_sticky_line(&raw, cx) };
                    saved.map(|()| if fallback { tr("原速记目标不可用，已记入默认便签", "Original target unavailable. Saved to the default sticky.") }
                        else { tr("已记入便签", "Saved to note") }.to_string())
                },
            };
            match result {
                Ok(msg) => {
                    reminder_service::report_feedback(Toast::new(ToastTone::Success, msg.clone()), msg, true, cx);
                    if let Some(handle) = handle {
                        let _ = handle.update(cx, |v, window, cx| {
                            v.input.update(cx, |f, cx| f.set_text("", cx));
                            v.suppress_time_for = None;
                            if v.target.as_ref().is_some_and(|(id, _)| !crate::sticky_store::is_library_member(id, cx)) {
                                v.target = None;
                            }
                            if keep_open {
                                v.refresh_target_label(cx);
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
                    let desc = crate::settings::diagnostic(&e.to_string());
                    reminder_service::report_feedback(
                        Toast::new(ToastTone::Error, tr("保存失败", "Couldn't save")).description(desc.clone()),
                        desc,
                        true,
                        cx,
                    );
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

        let target_chip = match self.mode {
            CaptureMode::Note => {
                let label = self.target.as_ref().map_or(&self.default_label, |(_, title)| title);
                let caption: String = if label.chars().count() > 15 { label.chars().take(14).chain(['…']).collect() } else { label.to_string() };
                Some(Button::outline("qc-target").sized(ButtonSize::Sm).icon("sticky-note").label(caption)
                    .tip(&format!("{label} · {}\n{}", tr("切换最近便签", "Switch recent sticky"), tr("新建独立便签", "New separate sticky")),
                        Some(if cfg!(target_os = "macos") { "⌘ + Enter" } else { "Ctrl + Enter" }))
                    .on_click(cx.listener(|v, _, window, cx| v.cycle_target(window, cx))).into_any_element())
            }
            CaptureMode::Todo => {
                let has_cats = !crate::sticky_content::category_catalog(cx).0.is_empty() || self.category.is_some();
                has_cats.then(|| {
                    let label = self.category.as_ref()
                        .and_then(|c| c.tag_key())
                        .map(|k| format!("#{k}"))
                        .unwrap_or_else(|| tr("分类", "Category").to_string());
                    Button::outline("qc-category").sized(ButtonSize::Sm).icon("ft-number").label(label)
                        .selected(self.category.is_some())
                        .tip(tr("点击切换任务分类（也支持直接输入 #分类）", "Cycle task category (or type #tag)"), None)
                        .on_click(cx.listener(|v, _, window, cx| v.cycle_category(window, cx)))
                        .into_any_element()
                })
            }
        };

        let bar = render_capture_shell(
            "qc-bar",
            self.mode,
            self.input.clone().into_any_element(),
            has_text,
            time_chip,
            target_chip,
            cx.listener(|v, _, window, cx| v.toggle_mode(window, cx)),
            cx.listener(|v, _, window, cx| {
                let cur = v.input.read(cx).text.trim().to_string();
                v.suppress_time_for = Some(cur);
                let focus_h = v.input.read(cx).focus_handle(cx);
                window.focus(&focus_h, cx);
                cx.notify();
            }),
            cx.listener(|v, _, window, cx| v.submit(false, false, window, cx)),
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
            .capture_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                let key = &ev.keystroke;
                if v.mode == CaptureMode::Note && key.key == "enter" && (key.modifiers.control || key.modifiers.platform) {
                    v.submit(false, true, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(bar)
    }
}

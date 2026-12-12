//! Sidebar "待办与提醒" aggregated view (`View::Todos`): filters across all
//! documents (`.md` and `.xml`) by Today / Upcoming / All Pending / Completed,
//! with inline quick-add, checkbox write-back, quick snooze and jump-to-block
//! navigation.

use crate::app::{View, Workspace};
use crate::design::{Button, ButtonSize, Card, Checkbox, Field, FieldSize, Segment, Segmented, Separator, Toast, ToastTone, chip, color, focus, geo, icon};
use crate::input::{TextField, TextFieldEvent};
use crate::reminder_service;
use crate::settings::tr;
use crate::ui::{TipExt, TitleBarExt};
use fdl_core::model::{BlockKind, Inline, InlineReminder, TodoReminderItem};
use fdl_core::tasks::{self, HOUR_MS, MINUTE_MS};
use gpui::{prelude::FluentBuilder, *};
use std::collections::HashSet;

const MAX_W: f32 = 860.;
const PAD_X: f32 = 24.;
const INLINE_CHIP_MIN_W: f32 = 460.;

fn content_width(viewport_w: f32, sidebar_room: f32) -> f32 {
    ((viewport_w - sidebar_room).clamp(0., MAX_W) - PAD_X * 2.).max(0.)
}

fn should_parse_time(trimmed: &str, suppressed: Option<&str>) -> bool {
    !trimmed.is_empty() && suppressed != Some(trimmed)
}

fn clear_if_unchanged(current: &str, submitted: &str) -> bool {
    current == submitted
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TodoFilter {
    #[default]
    Today,
    Upcoming,
    All,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuickAddOutcome {
    Visible,
    SwitchFilter(TodoFilter),
    OpenDoc,
}

fn quick_add_outcome(
    filter: TodoFilter,
    rem: Option<InlineReminder>,
    today: i64,
    excluded_by_tag: bool,
) -> (QuickAddOutcome, TodoFilter, bool) {
    let filter_matches = match filter {
        TodoFilter::Today => rem.is_some_and(|r| tasks::local_day(r.expire) <= today),
        TodoFilter::Upcoming => rem.is_some_and(|r| tasks::local_day(r.expire) > today),
        TodoFilter::All => true,
        TodoFilter::Done => false,
    };
    let target = if rem.is_some_and(|r| tasks::local_day(r.expire) > today) {
        TodoFilter::Upcoming
    } else if rem.is_none() {
        TodoFilter::All
    } else {
        TodoFilter::Today
    };
    let outcome = if excluded_by_tag {
        QuickAddOutcome::OpenDoc
    } else if filter_matches {
        QuickAddOutcome::Visible
    } else {
        QuickAddOutcome::SwitchFilter(target)
    };
    (outcome, target, filter_matches)
}

fn show_toast_in(ws: Option<WindowHandle<Workspace>>, toast: Toast, receipt: String, cx: &mut App) {
    if let Some(ws) = ws {
        crate::design::toast::show(ws.into(), toast, cx);
    } else {
        reminder_service::report_feedback(toast, receipt, false, cx);
    }
}

fn submit_quick_add(
    raw: String,
    trimmed: String,
    parse_time: bool,
    fallback_filter: TodoFilter,
    ws_handle: Option<WindowHandle<Workspace>>,
    cx: &mut App,
) {
    let now_ms = crate::time::now_ms() as i64;
    let today = tasks::local_day(now_ms);
    let rem = parse_time.then(|| tasks::extract_natural_reminder(&trimmed, now_ms).1).flatten();
    match reminder_service::quick_add_todo_opts(&trimmed, parse_time, cx) {
        Ok((doc_id, block_ref)) => {
            let (filter, excluded_by_tag) = ws_handle
                .and_then(|ws| {
                    ws.update(cx, |w, _, cx| {
                        w.todos.submitting = false;
                        if clear_if_unchanged(&w.todos.input.read(cx).text, &raw) {
                            w.todos.input.update(cx, |f, cx| f.set_text("", cx));
                            w.todos.suppress_time_for = None;
                        }
                        let excluded = w.todos.tags.selected.as_deref().is_some_and(|k| !w.tag_index().has(k, &doc_id));
                        let filter = w.todos.filter;
                        cx.notify();
                        (filter, excluded)
                    }).ok()
                })
                .unwrap_or((fallback_filter, false));
            let (outcome, target, filter_matches) = quick_add_outcome(filter, rem, today, excluded_by_tag);
            match outcome {
                QuickAddOutcome::Visible => {
                    let msg: String = tr("已添加待办", "To-do added").into();
                    show_toast_in(ws_handle, Toast::new(ToastTone::Success, msg.clone()), msg, cx);
                }
                QuickAddOutcome::SwitchFilter(target) => {
                    let msg: String = match target {
                        TodoFilter::Upcoming => tr("已加入「即将到来」", "Added to Upcoming").into(),
                        TodoFilter::All => tr("已加入收件箱（无提醒时间）", "Added to Inbox (no time)").into(),
                        _ => tr("已加入「今日」", "Added to Today").into(),
                    };
                    // The toast already has this window borrowed: update its root directly.
                    let toast = Toast::new(ToastTone::Success, msg.clone()).action(tr("查看", "View"), move |window, cx| {
                        if let Some(ws) = window.root::<Workspace>().flatten() {
                            ws.update(cx, |w, cx| {
                                w.todos.filter = target;
                                if w.view != View::Todos {
                                    w.show_view(View::Todos, cx);
                                } else {
                                    cx.notify();
                                }
                            });
                        }
                    });
                    show_toast_in(ws_handle, toast, msg, cx);
                }
                QuickAddOutcome::OpenDoc => {
                    let msg: String = if filter_matches {
                        tr("已添加待办", "To-do added").into()
                    } else {
                        match target {
                            TodoFilter::Upcoming => tr("已加入「即将到来」", "Added to Upcoming").into(),
                            TodoFilter::All => tr("已加入收件箱（无提醒时间）", "Added to Inbox (no time)").into(),
                            _ => tr("已加入「今日」", "Added to Today").into(),
                        }
                    };
                    let url = fdl_core::app_url::Target::Doc {
                        top: None,
                        doc: doc_id,
                        block: (!block_ref.is_empty()).then_some(block_ref),
                    }.to_url();
                    let toast = Toast::new(ToastTone::Success, msg.clone()).action(tr("查看", "View"), move |window, cx| {
                        if let Some(ws) = window.root::<Workspace>().flatten() {
                            ws.update(cx, |w, cx| w.open_link(&url, window, cx));
                        }
                    });
                    show_toast_in(ws_handle, toast, msg, cx);
                }
            }
        }
        Err(e) => {
            if let Some(ws) = ws_handle {
                let _ = ws.update(cx, |w, _, cx| {
                    w.todos.submitting = false;
                    cx.notify();
                });
            }
            let desc = crate::settings::diagnostic(&e.to_string());
            show_toast_in(
                ws_handle,
                Toast::new(ToastTone::Error, tr("添加待办失败", "Couldn't add to-do")).description(desc.clone()),
                desc,
                cx,
            );
        }
    }
}

#[derive(Default)]
struct AttentionCache {
    entries_gen: u64,
    doc_id: Option<String>,
    editor_gen: u64,
    minute_bucket: i64,
    counts: (usize, usize),
}

pub struct TodosState {
    pub filter: TodoFilter,
    pub(crate) tags: crate::tags_view::TagFilter,
    pub input: Entity<TextField>,
    suppress_time_for: Option<String>,
    submitting: bool,
    pub scroll: ScrollHandle,
    attention_cache: AttentionCache,
    _sub: Subscription,
}

impl TodosState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| {
            let mut f = TextField::new(tr("快速添加待办（支持 15:00 / 明天 9:00）…", "Quick add to-do (e.g. 15:00 / tomorrow 9:00)…"), cx);
            f.size = geo().text;
            f.line_height = 20.;
            f
        });
        let sub = cx.subscribe_in(&input, window, |w: &mut Workspace, field, ev: &TextFieldEvent, window, cx| match ev {
            TextFieldEvent::Changed => {
                let raw = field.read(cx).text.trim();
                if w.todos.suppress_time_for.as_deref().is_some_and(|s| s != raw) {
                    w.todos.suppress_time_for = None;
                }
                cx.notify();
            }
            TextFieldEvent::Submit => w.submit_quick_todo(window, cx),
            _ => {}
        });
        Self { filter: TodoFilter::Today, tags: crate::tags_view::TagFilter::new(crate::tags_view::TagFilterPage::Todos, cx), input, suppress_time_for: None, submitting: false, scroll: ScrollHandle::new(), attention_cache: AttentionCache::default(), _sub: sub }
    }
}

/// Partition items for badge counts and filtering.
pub fn filter_items(items: &[TodoReminderItem], filter: TodoFilter, now_ms: i64) -> Vec<TodoReminderItem> {
    let today = tasks::local_day(now_ms);
    let mut out: Vec<TodoReminderItem> = items.iter().filter(|it| match filter {
        TodoFilter::Today => !it.done && it.reminder.is_some_and(|r| tasks::local_day(r.expire) <= today),
        TodoFilter::Upcoming => !it.done && it.reminder.is_some_and(|r| tasks::local_day(r.expire) > today),
        TodoFilter::All => !it.done,
        TodoFilter::Done => it.is_todo && it.done,
    }).cloned().collect();
    out.sort_by_key(|it| (it.reminder.map_or(i64::MAX, |r| r.expire), it.doc_title.clone(), it.block_ref.clone()));
    out
}

/// Count of overdue + today pending items for the sidebar badge, cached by
/// `(entries_gen, current_doc, editor_gen, minute_bucket)` so per-frame sidebar renders are O(1).
pub fn attention_count_for(ws: &mut Workspace, cx: &App) -> (usize, usize) {
    let now_ms = crate::time::now_ms() as i64;
    let minute_bucket = now_ms / MINUTE_MS;
    let entries_gen = ws.entries.generation();
    let editor_gen = ws.editor.as_ref().map_or(0, |ed| ed.read(cx).core.generation);
    let cache = &ws.todos.attention_cache;
    if cache.entries_gen == entries_gen
        && cache.editor_gen == editor_gen
        && cache.minute_bucket == minute_bucket
        && cache.doc_id == ws.current
    {
        return cache.counts;
    }

    let today = tasks::local_day(now_ms);
    let mut overdue = 0usize;
    let mut today_n = 0usize;
    let current_id = ws.current.as_deref();

    if let Some(ed) = &ws.editor {
        let doc = &ed.read(cx).core.doc;
        doc.for_each_block(|b| {
            let done = matches!(b.kind, BlockKind::Todo { done: true });
            if done { return; }
            for run in &b.text.runs {
                if let Some(r) = run.marks.inline.as_ref().and_then(Inline::reminder) {
                    if r.expire < now_ms {
                        overdue += 1;
                    } else if tasks::local_day(r.expire) == today {
                        today_n += 1;
                    }
                }
            }
        });
    }

    let mut seen: HashSet<&str> = HashSet::new();
    for e in ws.entries.iter() {
        if e.meta.folder.is_some() || !seen.insert(e.id.as_str()) { continue; }
        if current_id == Some(e.id.as_str()) && ws.editor.is_some() { continue; }
        for t in &e.tasks {
            if t.done { continue; }
            if let Some(r) = t.reminder {
                if r.expire < now_ms {
                    overdue += 1;
                } else if tasks::local_day(r.expire) == today {
                    today_n += 1;
                }
            }
        }
    }

    let counts = (overdue, today_n);
    ws.todos.attention_cache = AttentionCache {
        entries_gen,
        doc_id: ws.current.clone(),
        editor_gen,
        minute_bucket,
        counts,
    };
    counts
}

/// Reusable to-do row (used by both `View::Todos` and 组件库).
#[allow(clippy::too_many_arguments)]
pub fn render_todo_row(
    ix: usize,
    it: &TodoReminderItem,
    now_ms: i64,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_snooze_1h: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_snooze_tmr: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_clear: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let g = geo();
    let done = it.done;
    let is_todo = it.is_todo;
    let has_rem = it.reminder.is_some();
    let text = if it.text.is_empty() { tr("（无内容）", "(Empty)").to_string() } else { it.text.clone() };

    let rem_meta = it.reminder.map(|r| {
        let chip = crate::editor::reminder::chip_text(&r, now_ms);
        let label = match r.repeat {
            Some(rep) => format!("{chip} · ↻{}", rep.format_token()),
            None => chip,
        };
        let tone = if r.expire < now_ms && !done {
            color::destructive()
        } else if tasks::local_day(r.expire) == tasks::local_day(now_ms) && !done {
            color::warning_foreground()
        } else {
            color::muted_foreground()
        };
        div().flex_none().text_size(px(g.text_xs)).font_weight(FontWeight::MEDIUM).text_color(tone).child(label)
    });

    let row_group = SharedString::from(format!("todo-row-{ix}"));
    let mut on_clear = Some(on_clear);

    div()
        .id(("todo-row", ix))
        .group(row_group.clone())
        .px(px(16.))
        .py(px(12.))
        .flex()
        .items_center()
        .gap(px(12.))
        .hover(|s| s.bg(color::muted_half()))
        .child(if is_todo {
            focus::focusable(div().id(("todo-chk", ix)).cursor_default().child(Checkbox::new(done)), 4.)
                .on_click(on_toggle)
                .into_any_element()
        } else {
            icon("ft-date", 15., color::muted_foreground()).into_any_element()
        })
        .child(
            div()
                .id(("todo-main", ix))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .cursor_default()
                .on_click(on_open)
                .child(
                    div()
                        .truncate()
                        .text_size(px(g.text))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if done { color::muted_foreground() } else { color::foreground() })
                        .when(done, |d| d.line_through())
                        .child(text),
                )
                .child(
                    div().flex().items_center().gap(px(8.))
                        .child(
                            div().flex().items_center().gap(px(4.)).text_size(px(g.text_xs)).text_color(color::muted_foreground())
                                .child(icon("file-text", 12., color::muted_foreground()))
                                .child(div().truncate().child(it.doc_title.clone())),
                        )
                        .children(rem_meta),
                ),
        )
        .when(!done, |d| {
            let hover_clear = (is_todo && has_rem).then(|| {
                let clear = on_clear.take().unwrap();
                Button::ghost(("todo-clr-hover", ix))
                    .sized(ButtonSize::Xs)
                    .icon("x")
                    .opacity(0.)
                    .group_hover(row_group.clone(), |s| s.opacity(1.))
                    .tip(tr("清除日期提醒", "Clear reminder"), None)
                    .on_click(clear)
            });
            let direct_clear = (!is_todo && has_rem).then(|| {
                let clear = on_clear.take().unwrap();
                Button::ghost(("todo-clear-rem", ix))
                    .sized(ButtonSize::Xs)
                    .icon("x")
                    .label(tr("清除提醒", "Clear"))
                    .tip(tr("清除日期提醒", "Clear reminder"), None)
                    .on_click(clear)
            });
            d.child(
                div().flex_none().flex().items_center().gap(px(2.))
                    .child(
                        Button::ghost(("todo-1h", ix))
                            .sized(ButtonSize::Xs)
                            .label("+1h")
                            .opacity(0.)
                            .group_hover(row_group.clone(), |s| s.opacity(1.))
                            .tip(tr("推迟 1 小时", "Snooze 1 hour"), None)
                            .on_click(on_snooze_1h),
                    )
                    .child(
                        Button::ghost(("todo-tmr", ix))
                            .sized(ButtonSize::Xs)
                            .label(tr("明早", "Tomorrow"))
                            .opacity(0.)
                            .group_hover(row_group.clone(), |s| s.opacity(1.))
                            .tip(tr("推迟到明早 09:00", "Snooze to tomorrow 09:00"), None)
                            .on_click(on_snooze_tmr),
                    )
                    .children(hover_clear)
                    .children(direct_clear),
            )
        })
        .into_any_element()
}

impl Workspace {
    fn submit_quick_todo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.todos.submitting { return; }
        let raw = self.todos.input.read(cx).text.clone();
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() { return; }
        let parse_time = should_parse_time(&trimmed, self.todos.suppress_time_for.as_deref());
        let filter = self.todos.filter;
        let ws_handle = window.window_handle().downcast::<Workspace>();
        self.todos.submitting = true;
        cx.defer(move |cx| submit_quick_add(raw, trimmed, parse_time, filter, ws_handle, cx));
    }

    pub(crate) fn render_todos_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let g = geo();
        let now_ms = crate::time::now_ms() as i64;
        let today = tasks::local_day(now_ms);
        let content_w = content_width(f32::from(window.viewport_size().width), self.sidebar_room(window));
        let live = self.current.as_deref().zip(self.editor.as_ref()).map(|(id, ed)| {
            let doc = &ed.read(cx).core.doc;
            (id, fdl_core::model::display_title(&doc.title.text), doc.tasks_and_reminders())
        });
        let all = reminder_service::all_items_with_live(live, cx);
        let filter = self.todos.filter;
        let tags = self.tag_index();
        let (mut today_n, mut upcoming_n, mut all_n, mut done_n) = (0usize, 0usize, 0usize, 0usize);
        let mut list = Vec::new();
        for it in all {
            if self.todos.tags.selected.as_deref().is_some_and(|k| !tags.has(k, &it.doc_id)) { continue; }
            if it.done {
                if it.is_todo {
                    done_n += 1;
                    if filter == TodoFilter::Done {
                        list.push(it);
                    }
                }
                continue;
            }
            all_n += 1;
            let is_today = it.reminder.is_some_and(|r| tasks::local_day(r.expire) <= today);
            let is_upcoming = it.reminder.is_some_and(|r| tasks::local_day(r.expire) > today);
            if is_today { today_n += 1; }
            if is_upcoming { upcoming_n += 1; }
            let keep = match filter {
                TodoFilter::Today => is_today,
                TodoFilter::Upcoming => is_upcoming,
                TodoFilter::All => true,
                TodoFilter::Done => false,
            };
            if keep {
                list.push(it);
            }
        }
        list.sort_by(|a, b| {
            a.reminder.map_or(i64::MAX, |r| r.expire)
                .cmp(&b.reminder.map_or(i64::MAX, |r| r.expire))
                .then_with(|| a.doc_title.cmp(&b.doc_title))
                .then_with(|| a.block_ref.cmp(&b.block_ref))
        });

        let compact_header = content_w + PAD_X * 2. - crate::ui::header_right_inset() < 360.;
        let title = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(9.))
            .child(icon("list-todo", 18., color::foreground()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(17.))
                    .line_height(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color::foreground())
                    .child(tr("待办与提醒", "Todos & Reminders")),
            );
        let header = crate::trash::page_header_with(self, title, 28., cx)
            .pr(px(crate::ui::header_right_inset() + 12.))
            .when(!cfg!(target_family = "wasm"), |d| {
                d.child(
                    div().no_drag().flex_none().flex().items_center().gap(px(8.)).child(
                        Button::ghost("todos-sticky-btn")
                            .sized(ButtonSize::Tool)
                            .icon("sticky-note")
                            .when(!compact_header, |b| b.label(tr("胶囊", "Capsule")))
                            .tip(tr("显示或隐藏贴边胶囊", "Show or hide edge capsule"), None)
                            .on_click(cx.listener(|_, _, _, cx| cx.defer(crate::sticky_note::toggle))),
                    ),
                )
            });

        let seg_min = (if crate::settings::english() { 440f32 } else { 410f32 }).min(content_w);
        let seg = Segmented::new().named("todos-filter")
            .flex_1()
            .min_w(px(seg_min))
            .child(Segment::new("tf-today", format!("{} ({today_n})", tr("今日", "Today"))).selected(filter == TodoFilter::Today).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Today; cx.notify(); })))
            .child(Segment::new("tf-upcoming", format!("{} ({upcoming_n})", tr("即将到来", "Upcoming"))).selected(filter == TodoFilter::Upcoming).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Upcoming; cx.notify(); })))
            .child(Segment::new("tf-all", format!("{} ({all_n})", tr("全部未完成", "All Pending"))).selected(filter == TodoFilter::All).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::All; cx.notify(); })))
            .child(Segment::new("tf-done", format!("{} ({done_n})", tr("已完成", "Done"))).selected(filter == TodoFilter::Done).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Done; cx.notify(); })));
        let filter_bar = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(seg)
            .child(self.tag_filter(crate::tags_view::TagFilterPage::Todos, cx));

        let input_focused = self.todos.input.read(cx).is_focused(window);
        let raw_trimmed = self.todos.input.read(cx).text.trim().to_string();
        let time_chip = should_parse_time(&raw_trimmed, self.todos.suppress_time_for.as_deref())
            .then(|| {
                tasks::extract_natural_reminder(&raw_trimmed, now_ms)
                    .1
                    .map(|r| crate::quick_capture::time_chip_label(r.expire, r.whole_day, now_ms))
            })
            .flatten();
        let (sky_bg, sky_fg) = chip::colors(8);
        let chip_el = time_chip.map(|t| {
            div()
                .id("todos-time-chip")
                .flex_none()
                .h(px(24.))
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
                    Button::ghost("todos-time-clear")
                        .sized(ButtonSize::Xs)
                        .rounded_full()
                        .icon("x")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|w, _, window, cx| {
                            let cur = w.todos.input.read(cx).text.trim().to_string();
                            w.todos.suppress_time_for = Some(cur);
                            let focus_h = w.todos.input.read(cx).focus_handle(cx);
                            window.focus(&focus_h, cx);
                            cx.notify();
                        })),
                )
        });
        let (inline_chip, below_chip) = if content_w >= INLINE_CHIP_MIN_W { (chip_el, None) } else { (None, chip_el) };
        let quick_row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Field::new("todos-quick-field")
                    .sized(FieldSize::Sm)
                    .focused(input_focused)
                    .flex_1()
                    .min_w_0()
                    .child(div().flex_1().min_w(px(if inline_chip.is_some() { 180. } else { 0. })).child(self.todos.input.clone()))
                    .children(inline_chip),
            )
            .child(
                Button::primary("todos-quick-add")
                    .sized(ButtonSize::Sm)
                    .label(tr("添加", "Add"))
                    .on_click(cx.listener(|w, _, window, cx| w.submit_quick_todo(window, cx))),
            );
        let quick_bar = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(quick_row)
            .when_some(below_chip, |d, chip| d.child(div().flex().items_center().child(chip)));

        let mut rows = Card::new("todos-list-card").w_full().overflow_hidden();
        if list.is_empty() {
            rows = rows.child(
                div().py(px(40.)).flex().items_center().justify_center().text_size(px(14.)).text_color(color::muted_foreground())
                    .child(tr("当前筛选下没有待办或提醒", "No tasks or reminders in this view")),
            );
        } else {
            let n = list.len();
            for (ix, it) in list.into_iter().enumerate() {
                let doc_id = it.doc_id.clone();
                let block_ref = it.block_ref.clone();
                let prev_rem = it.reminder;
                let done = it.done;
                let base_ms = it.reminder.map_or(now_ms, |rem| rem.expire.max(now_ms));

                let d_tog = doc_id.clone();
                let r_tog = block_ref.clone();
                let d_open = doc_id.clone();
                let r_open = block_ref.clone();
                let d_1h = doc_id.clone();
                let r_1h = block_ref.clone();
                let d_tmr = doc_id.clone();
                let r_tmr = block_ref.clone();
                let d_clr = doc_id;
                let r_clr = block_ref;

                let row = render_todo_row(
                    ix,
                    &it,
                    now_ms,
                    cx.listener(move |_, _, _, cx| {
                        let d = d_tog.clone();
                        let r = r_tog.clone();
                        cx.defer(move |cx| reminder_service::toggle_todo_with_feedback(d, r, !done, prev_rem, false, cx));
                    }),
                    cx.listener(move |_, _, _, cx| {
                        let d = d_open.clone();
                        let r = r_open.clone();
                        cx.defer(move |cx| reminder_service::jump_to_item(d, r, cx));
                    }),
                    cx.listener(move |_, _, _, cx| {
                        let d = d_1h.clone();
                        let r = r_1h.clone();
                        let t = base_ms + HOUR_MS;
                        let msg: String = tr("已推迟 1 小时", "Snoozed for 1 hour").into();
                        cx.defer(move |cx| reminder_service::snooze_with_feedback(d, r, t, prev_rem, msg, true, false, cx));
                    }),
                    cx.listener(move |_, _, _, cx| {
                        let d = d_tmr.clone();
                        let r = r_tmr.clone();
                        let t = reminder_service::tomorrow_morning_ms(now_ms);
                        let msg: String = tr("已推迟到明早 09:00", "Snoozed to tomorrow 09:00").into();
                        cx.defer(move |cx| reminder_service::snooze_with_feedback(d, r, t, prev_rem, msg, true, false, cx));
                    }),
                    cx.listener(move |_, _, _, cx| {
                        let d = d_clr.clone();
                        let r = r_clr.clone();
                        cx.defer(move |cx| reminder_service::clear_reminder_with_feedback(d, r, prev_rem, cx));
                    }),
                );

                rows = rows.child(row);
                if ix + 1 < n { rows = rows.child(Separator::new()); }
            }
        }

        let content = div()
            .w_full()
            .max_w(px(MAX_W))
            .mx_auto()
            .px(px(PAD_X))
            .pt(px(16.))
            .pb(px(48.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(filter_bar)
            .child(quick_bar)
            .child(rows);

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(color::background())
            .child(header)
            .child(
                div()
                    .id("todos-view-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.todos.scroll)
                    .child(content)
                    .child(crate::design::scroll::bar("todos-view-scroll", &self.todos.scroll, 0.)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{QuickAddOutcome, TodoFilter, clear_if_unchanged, quick_add_outcome, should_parse_time};
    use fdl_core::model::InlineReminder;
    use fdl_core::tasks;

    #[test]
    fn suppressed_time_stays_disabled_for_same_text() {
        assert!(should_parse_time("15:00 开会", None));
        assert!(!should_parse_time("15:00 开会", Some("15:00 开会")));
        assert!(should_parse_time("15:00 开会！", Some("15:00 开会")));
        assert!(!should_parse_time("", None));
        assert!(clear_if_unchanged("15:00 开会", "15:00 开会"));
        assert!(!clear_if_unchanged("下一条待办", "15:00 开会"));
    }

    #[test]
    fn quick_add_outcome_handles_tag_exclusion_and_filters() {
        let now_ms = crate::time::local_to_unix(2026, 12, 12, 10, 0) * 1000;
        let today = tasks::local_day(now_ms);
        let rem_today = Some(InlineReminder { expire: now_ms + tasks::HOUR_MS, notify: now_ms + tasks::HOUR_MS, should_notify: true, whole_day: false, repeat: None });
        let rem_tmr = Some(InlineReminder { expire: now_ms + tasks::DAY_MS, notify: now_ms + tasks::DAY_MS, should_notify: true, whole_day: false, repeat: None });

        assert_eq!(quick_add_outcome(TodoFilter::Today, rem_today, today, false).0, QuickAddOutcome::Visible);
        assert_eq!(quick_add_outcome(TodoFilter::Today, rem_tmr, today, false).0, QuickAddOutcome::SwitchFilter(TodoFilter::Upcoming));
        assert_eq!(quick_add_outcome(TodoFilter::Today, None, today, false).0, QuickAddOutcome::SwitchFilter(TodoFilter::All));
        assert_eq!(quick_add_outcome(TodoFilter::All, None, today, true).0, QuickAddOutcome::OpenDoc);
        assert_eq!(quick_add_outcome(TodoFilter::Today, rem_today, today, true).0, QuickAddOutcome::OpenDoc);
    }
}

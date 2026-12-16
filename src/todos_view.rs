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
    category: Option<tasks::TaskCategory>,
    subtask_parent: Option<(String, String)>,
    ws_handle: Option<WindowHandle<Workspace>>,
    cx: &mut App,
) {
    if let Some((doc_id, parent_ref)) = subtask_parent {
        match reminder_service::append_subtask(&doc_id, &parent_ref, &trimmed, cx) {
            Ok(_) => {
                if let Some(ws) = ws_handle {
                    let _ = ws.update(cx, |w, _, cx| {
                        w.todos.submitting = false;
                        if clear_if_unchanged(&w.todos.input.read(cx).text, &raw) {
                            w.todos.input.update(cx, |f, cx| f.set_text("", cx));
                            w.todos.suppress_time_for = None;
                        }
                        cx.notify();
                    });
                }
                let msg: String = tr("已添加子任务", "Subtask added").into();
                show_toast_in(ws_handle, Toast::new(ToastTone::Success, msg.clone()), msg, cx);
            }
            Err(e) => {
                if let Some(ws) = ws_handle {
                    let _ = ws.update(cx, |w, _, cx| { w.todos.submitting = false; cx.notify(); });
                }
                let desc = crate::settings::diagnostic(&e.to_string());
                show_toast_in(ws_handle, Toast::new(ToastTone::Error, tr("添加子任务失败", "Couldn't add subtask")).description(desc.clone()), desc, cx);
            }
        }
        return;
    }
    let now_ms = crate::time::now_ms() as i64;
    let today = tasks::local_day(now_ms);
    let rem = parse_time.then(|| tasks::extract_natural_reminder(&trimmed, now_ms).1).flatten();
    let pref = category.as_ref().map(|c| {
        let scope = crate::sticky_store::CategoryScope::all(c.clone());
        crate::sticky_store::with_state(cx, |s| s.category_pref(&scope))
    });
    match reminder_service::quick_add_category_todo(
        category.as_ref(),
        pref.as_ref().and_then(|p| p.target_doc_id.as_deref()),
        pref.as_ref().and_then(|p| p.target_top.as_deref()),
        &trimmed,
        parse_time,
        cx,
    ) {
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
    pub category: Option<tasks::TaskCategory>,
    pub(crate) tags: crate::tags_view::TagFilter,
    pub input: Entity<TextField>,
    suppress_time_for: Option<String>,
    subtask_parent: Option<(String, String, String)>,
    collapsed: HashSet<tasks::TaskKey>,
    submitting: bool,
    pub scroll: ScrollHandle,
    attention_cache: AttentionCache,
    _sub: Subscription,
}

impl TodosState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| {
            let mut f = TextField::new(tr("快速添加待办（支持 15:00 / 明天 9:00 / #分类）…", "Quick add to-do (e.g. 15:00 / #work)…"), cx);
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
            TextFieldEvent::Cancel if w.todos.subtask_parent.is_some() => {
                w.todos.subtask_parent = None;
                cx.notify();
            }
            _ => {}
        });
        Self {
            filter: TodoFilter::Today,
            category: None,
            tags: crate::tags_view::TagFilter::new(crate::tags_view::TagFilterPage::Todos, cx),
            input,
            suppress_time_for: None,
            subtask_parent: None,
            collapsed: HashSet::new(),
            submitting: false,
            scroll: ScrollHandle::new(),
            attention_cache: AttentionCache::default(),
            _sub: sub,
        }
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
    out.sort_by_key(|it| (it.reminder.map_or(i64::MAX, |r| r.expire), it.doc_title.clone(), tasks::block_ref_order(&it.block_ref)));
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
        let category = self.todos.category.clone();
        let subtask_parent = self.todos.subtask_parent.as_ref().map(|(d, r, _)| (d.clone(), r.clone()));
        let ws_handle = window.window_handle().downcast::<Workspace>();
        self.todos.submitting = true;
        cx.defer(move |cx| submit_quick_add(raw, trimmed, parse_time, filter, category, subtask_parent, ws_handle, cx));
    }

    pub(crate) fn render_todos_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let g = geo();
        let now_ms = crate::time::now_ms() as i64;
        let content_w = content_width(f32::from(window.viewport_size().width), self.sidebar_room(window));
        let live = self.current.as_deref().zip(self.editor.as_ref()).map(|(id, ed)| {
            let doc = &ed.read(cx).core.doc;
            (id, fdl_core::model::display_title(&doc.title.text), doc.tasks_and_reminders())
        });
        let all = reminder_service::all_items_with_live(live, cx);
        let filter = self.todos.filter;
        let tags = self.tag_index();
        let doc_filtered: Vec<TodoReminderItem> = all.into_iter()
            .filter(|it| self.todos.tags.selected.as_deref().is_none_or(|k| tags.has(k, &it.doc_id)))
            .collect();
        let forest = tasks::build_forest(&doc_filtered);
        let (cat_stats, untagged_n) = tasks::category_catalog(&forest, now_ms);
        let active_cat = self.todos.category.clone();
        let todos_only = active_cat.is_some();

        let (_, today_n) = tasks::project_tasks(&forest, &tasks::TaskQuery { category: active_cat.as_ref(), status: tasks::TaskStatus::Today, now_ms, include_overdue_today: true, todos_only }, &HashSet::new());
        let (_, upcoming_n) = tasks::project_tasks(&forest, &tasks::TaskQuery { category: active_cat.as_ref(), status: tasks::TaskStatus::Upcoming, now_ms, include_overdue_today: true, todos_only }, &HashSet::new());
        let (_, all_n) = tasks::project_tasks(&forest, &tasks::TaskQuery { category: active_cat.as_ref(), status: tasks::TaskStatus::Pending, now_ms, include_overdue_today: true, todos_only }, &HashSet::new());
        let (_, done_n) = tasks::project_tasks(&forest, &tasks::TaskQuery { category: active_cat.as_ref(), status: tasks::TaskStatus::Done, now_ms, include_overdue_today: true, todos_only }, &HashSet::new());

        let status = match filter {
            TodoFilter::Today => tasks::TaskStatus::Today,
            TodoFilter::Upcoming => tasks::TaskStatus::Upcoming,
            TodoFilter::All => tasks::TaskStatus::Pending,
            TodoFilter::Done => tasks::TaskStatus::Done,
        };
        let (projected_rows, _) = tasks::project_tasks(
            &forest,
            &tasks::TaskQuery { category: active_cat.as_ref(), status, now_ms, include_overdue_today: true, todos_only },
            &self.todos.collapsed,
        );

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

        let mut cat_bar = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(
                Button::ghost("todos-cat-all")
                    .sized(ButtonSize::Xs)
                    .label(tr("全部分类", "All categories"))
                    .selected(active_cat.is_none())
                    .on_click(cx.listener(|w, _, _, cx| { w.todos.category = None; cx.notify(); })),
            )
            .child(
                Button::ghost("todos-cat-untagged")
                    .sized(ButtonSize::Xs)
                    .label(format!("{} ({untagged_n})", tr("未分类", "Untagged")))
                    .selected(active_cat == Some(tasks::TaskCategory::Untagged))
                    .on_click(cx.listener(|w, _, _, cx| {
                        w.todos.category = Some(tasks::TaskCategory::Untagged);
                        cx.notify();
                    })),
            );
        for (cix, stat) in cat_stats.iter().take(12).enumerate() {
            let cat = tasks::TaskCategory::Tag(stat.key.clone());
            let selected = active_cat.as_ref() == Some(&cat);
            cat_bar = cat_bar.child(
                Button::ghost(("todos-cat-item", cix))
                    .sized(ButtonSize::Xs)
                    .label(format!("#{} ({})", stat.key, stat.pending))
                    .selected(selected)
                    .on_click(cx.listener(move |w, _, _, cx| {
                        w.todos.category = Some(cat.clone());
                        cx.notify();
                    })),
            );
        }
        if let Some(cat) = active_cat.clone() && !cfg!(target_family = "wasm") {
            let scope_cap = crate::sticky_store::CategoryScope::all(cat.clone());
            let scope_card = scope_cap.clone();
            let has_cap = crate::sticky_store::with_state(cx, |s| s.has_category_capsule(&scope_cap));
            let has_card = crate::sticky_store::with_state(cx, |s| {
                let cid = crate::sticky_store::category_capsule_id(&scope_card);
                !s.desktop_hidden && s.get_pinned_category(&cid).is_some_and(|p| p.mode == crate::sticky_store::StickyDisplayMode::PoppedOut)
            });
            cat_bar = cat_bar
                .child(div().flex_1())
                .child(
                    Button::outline("todos-cat-pin-capsule")
                        .sized(ButtonSize::Xs)
                        .icon("sticky-note")
                        .selected(has_cap)
                        .label(if has_cap { tr("已固定胶囊", "Capsule pinned") } else { tr("固定为桌面胶囊", "Pin as capsule") })
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let s = scope_cap.clone();
                            cx.defer(move |cx| crate::sticky_note::add_category_capsule(s, None, true, cx));
                        })),
                )
                .child(
                    Button::outline("todos-cat-pop-card")
                        .sized(ButtonSize::Xs)
                        .icon("layer-front")
                        .selected(has_card)
                        .label(if has_card { tr("聚焦桌面卡片", "Focus card") } else { tr("弹出桌面卡片", "Pop out card") })
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let s = scope_card.clone();
                            cx.defer(move |cx| { crate::sticky_note::open_or_focus_category_card(s, cx); });
                        })),
                );
        }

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
        let active_cat_badge = (self.todos.subtask_parent.is_none())
            .then(|| active_cat.as_ref().and_then(|c| c.tag_key()).map(|k| format!("#{k}")))
            .flatten();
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
                    .when_some(active_cat_badge, |d, badge| {
                        d.child(div().flex_none().px(px(6.)).py(px(1.)).rounded(px(5.)).bg(color::muted())
                            .text_size(px(g.text_xs)).text_color(color::muted_foreground()).child(badge))
                    })
                    .children(inline_chip),
            )
            .child(
                Button::primary("todos-quick-add")
                    .sized(ButtonSize::Sm)
                    .label(if self.todos.subtask_parent.is_some() { tr("添加子任务", "Add subtask") } else { tr("添加", "Add") })
                    .on_click(cx.listener(|w, _, window, cx| w.submit_quick_todo(window, cx))),
            );
        let sub_banner = self.todos.subtask_parent.as_ref().map(|(_, _, lbl)| {
            div().flex().items_center().justify_between().gap(px(8.))
                .px(px(10.)).py(px(5.)).rounded(px(7.)).bg(color::muted_half())
                .text_size(px(g.text_xs)).text_color(color::primary())
                .child(div().truncate().child(format!("↳ {}：{lbl}", tr("正在为任务添加子任务", "Adding subtask to"))))
                .child(Button::ghost("todos-sub-cancel").sized(ButtonSize::Xs).icon("x")
                    .label(tr("取消", "Cancel"))
                    .on_click(cx.listener(|w, _, _, cx| { w.todos.subtask_parent = None; cx.notify(); })))
        });
        let quick_bar = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(sub_banner)
            .child(quick_row)
            .when_some(below_chip, |d, chip| d.child(div().flex().items_center().child(chip)));

        let active_tag_key = active_cat.as_ref().and_then(|c| c.tag_key()).map(str::to_string);
        let mut rows = Card::new("todos-list-card").w_full().overflow_hidden();
        if projected_rows.is_empty() {
            rows = rows.child(
                div().py(px(40.)).flex().items_center().justify_center().text_size(px(14.)).text_color(color::muted_foreground())
                    .child(tr("当前筛选下没有待办或提醒", "No tasks or reminders in this view")),
            );
        } else {
            let n = projected_rows.len();
            for (ix, trow) in projected_rows.into_iter().enumerate() {
                let node = &forest.nodes[trow.node];
                let doc_id = node.key.doc_id.clone();
                let block_ref = node.key.block_ref.clone();
                let prev_rem = node.earliest_reminder;
                let done = node.done;
                let is_todo = node.is_todo;
                let has_rem = prev_rem.is_some();
                let base_ms = prev_rem.map_or(now_ms, |rem| rem.expire.max(now_ms));
                let display_text = tasks::strip_redundant_category_tag(&node.text, active_tag_key.as_deref());
                let text = if display_text.is_empty() { tr("（无内容）", "(Empty)").to_string() } else { display_text };
                let extra_tags: Vec<String> = node.effective_tags.iter()
                    .filter(|t| active_tag_key.as_deref() != Some(t.as_str()))
                    .take(3)
                    .cloned()
                    .collect();
                let has_children = trow.total_children > 0;
                let is_collapsed = self.todos.collapsed.contains(&node.key);
                let toggle_key = node.key.clone();
                let indent = (trow.depth.min(3) as f32) * 20.;

                let d_tog = doc_id.clone();
                let r_tog = block_ref.clone();
                let d_open = doc_id.clone();
                let r_open = block_ref.clone();
                let d_1h = doc_id.clone();
                let r_1h = block_ref.clone();
                let d_tmr = doc_id.clone();
                let r_tmr = block_ref.clone();
                let d_clr = doc_id.clone();
                let r_clr = block_ref.clone();
                let d_sub = doc_id.clone();
                let r_sub = block_ref.clone();
                let d_rmtag = doc_id;
                let r_rmtag = block_ref;
                let own_active_tag = active_tag_key.as_deref()
                    .filter(|k| node.own_tags.iter().any(|t| t == k))
                    .map(str::to_string);
                let sub_lbl: String = text.chars().take(24).collect();
                let row_group = SharedString::from(format!("todo-row-{ix}"));

                let rem_meta = prev_rem.map(|r| {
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

                let row = div()
                    .id(("todo-row", ix))
                    .group(row_group.clone())
                    .pl(px(16. + indent))
                    .pr(px(16.))
                    .py(px(11.))
                    .when(trow.context_only, |d| d.opacity(0.62))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .hover(|s| s.bg(color::muted_half()))
                    .when(has_children, |d| {
                        d.child(
                            Button::ghost(("todo-exp", ix))
                                .sized(ButtonSize::Xs)
                                .label(if is_collapsed { "▸" } else { "▾" })
                                .on_click(cx.listener(move |w, _, _, cx| {
                                    if !w.todos.collapsed.remove(&toggle_key) {
                                        w.todos.collapsed.insert(toggle_key.clone());
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .child(if is_todo {
                        focus::focusable(div().id(("todo-chk", ix)).cursor_default().child(Checkbox::new(done)), 4.)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let d = d_tog.clone();
                                let r = r_tog.clone();
                                cx.defer(move |cx| reminder_service::toggle_todo_with_feedback(d, r, !done, prev_rem, false, cx));
                            }))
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
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let d = d_open.clone();
                                let r = r_open.clone();
                                cx.defer(move |cx| reminder_service::jump_to_item(d, r, cx));
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(g.text))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if done { color::muted_foreground() } else { color::foreground() })
                                            .when(done, |d| d.line_through())
                                            .child(text),
                                    )
                                    .when(has_children, |d| {
                                        d.child(
                                            div().flex_none().px(px(6.)).py(px(1.)).rounded_full().bg(color::muted())
                                                .text_size(px(10.5)).font_weight(FontWeight::MEDIUM).text_color(color::muted_foreground())
                                                .child(format!("{}/{}", trow.done_children, trow.total_children)),
                                        )
                                    }),
                            )
                            .child(
                                div().flex().flex_wrap().items_center().gap(px(8.))
                                    .child(
                                        div().flex().items_center().gap(px(4.)).text_size(px(g.text_xs)).text_color(color::muted_foreground())
                                            .child(icon("file-text", 12., color::muted_foreground()))
                                            .child(div().truncate().child(node.doc_title.clone())),
                                    )
                                    .children(extra_tags.into_iter().map(|t| {
                                        div().px(px(5.)).py(px(0.5)).rounded(px(4.)).bg(color::muted())
                                            .text_size(px(10.5)).text_color(color::muted_foreground())
                                            .child(format!("#{t}"))
                                    }))
                                    .children(rem_meta),
                            ),
                    )
                    .when(!done, |d| {
                        let add_sub = is_todo.then(|| {
                            Button::ghost(("todo-add-sub", ix))
                                .sized(ButtonSize::Xs)
                                .icon("plus")
                                .opacity(0.)
                                .group_hover(row_group.clone(), |s| s.opacity(1.))
                                .tip(tr("添加子任务", "Add subtask"), None)
                                .on_click(cx.listener(move |w, _, window, cx| {
                                    w.todos.subtask_parent = Some((d_sub.clone(), r_sub.clone(), sub_lbl.clone()));
                                    let fh = w.todos.input.read(cx).focus_handle(cx);
                                    window.focus(&fh, cx);
                                    cx.notify();
                                }))
                        });
                        let clr_btn = has_rem.then(|| {
                            Button::ghost(("todo-clr", ix))
                                .sized(ButtonSize::Xs)
                                .icon("x")
                                .opacity(if is_todo { 0. } else { 1. })
                                .when(is_todo, |b| b.group_hover(row_group.clone(), |s| s.opacity(1.)))
                                .tip(tr("清除日期提醒", "Clear reminder"), None)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let d = d_clr.clone();
                                    let r = r_clr.clone();
                                    cx.defer(move |cx| reminder_service::clear_reminder_with_feedback(d, r, prev_rem, cx));
                                }))
                        });
                        let rm_tag_btn = own_active_tag.map(|tag_key| {
                            Button::ghost(("todo-rm-tag", ix))
                                .sized(ButtonSize::Xs)
                                .label(format!("-#{tag_key}"))
                                .opacity(0.)
                                .group_hover(row_group.clone(), |s| s.opacity(1.))
                                .tip(tr("从当前分类移除", "Remove from category"), None)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let d = d_rmtag.clone();
                                    let r = r_rmtag.clone();
                                    let tk = tag_key.clone();
                                    cx.defer(move |cx| { let _ = reminder_service::set_todo_tags(&d, &r, &[], &[tk], cx); });
                                }))
                        });
                        d.child(
                            div().flex_none().flex().items_center().gap(px(2.))
                                .children(add_sub)
                                .children(rm_tag_btn)
                                .child(
                                    Button::ghost(("todo-1h", ix))
                                        .sized(ButtonSize::Xs)
                                        .label("+1h")
                                        .opacity(0.)
                                        .group_hover(row_group.clone(), |s| s.opacity(1.))
                                        .tip(tr("推迟 1 小时", "Snooze 1 hour"), None)
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            let d = d_1h.clone();
                                            let r = r_1h.clone();
                                            let t = base_ms + HOUR_MS;
                                            let msg: String = tr("已推迟 1 小时", "Snoozed for 1 hour").into();
                                            cx.defer(move |cx| reminder_service::snooze_with_feedback(d, r, t, prev_rem, msg, true, false, cx));
                                        })),
                                )
                                .child(
                                    Button::ghost(("todo-tmr", ix))
                                        .sized(ButtonSize::Xs)
                                        .label(tr("明早", "Tomorrow"))
                                        .opacity(0.)
                                        .group_hover(row_group.clone(), |s| s.opacity(1.))
                                        .tip(tr("推迟到明早 09:00", "Snooze to tomorrow 09:00"), None)
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            let d = d_tmr.clone();
                                            let r = r_tmr.clone();
                                            let t = reminder_service::tomorrow_morning_ms(now_ms);
                                            let msg: String = tr("已推迟到明早 09:00", "Snoozed to tomorrow 09:00").into();
                                            cx.defer(move |cx| reminder_service::snooze_with_feedback(d, r, t, prev_rem, msg, true, false, cx));
                                        })),
                                )
                                .children(clr_btn),
                        )
                    })
                    .into_any_element();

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
            .gap(px(14.))
            .child(filter_bar)
            .child(cat_bar)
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

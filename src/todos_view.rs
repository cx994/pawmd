//! Sidebar "待办与提醒" aggregated view (`View::Todos`): filters across all
//! documents (`.md` and `.xml`) by Overdue / Today / Upcoming / All Pending /
//! Completed, with inline quick-add, checkbox write-back, quick snooze and
//! jump-to-block navigation.

use crate::app::Workspace;
use crate::design::{Button, ButtonSize, Card, Checkbox, Field, FieldSize, Segment, Segmented, Separator, color, icon};
use crate::input::{TextField, TextFieldEvent};
use crate::reminder_service;
use crate::settings::tr;
use crate::ui::{TipExt, TitleBarExt};
use fdl_core::model::{BlockKind, Inline, TodoReminderItem};
use fdl_core::tasks::{self, HOUR_MS, MINUTE_MS};
use gpui::{prelude::FluentBuilder, *};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TodoFilter {
    Overdue,
    #[default]
    Today,
    Upcoming,
    All,
    Done,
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
    pub input: Entity<TextField>,
    pub scroll: ScrollHandle,
    attention_cache: AttentionCache,
    _sub: Subscription,
}

impl TodosState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| {
            let mut f = TextField::new(tr("快速添加待办（支持 15:00 / 明天 9:00）…", "Quick add to-do (e.g. 15:00 / tomorrow 9:00)…"), cx);
            f.size = 13.;
            f.line_height = 20.;
            f
        });
        let sub = cx.subscribe_in(&input, window, |_w: &mut Workspace, field, ev: &TextFieldEvent, _window, cx| {
            if matches!(ev, TextFieldEvent::Submit) {
                let text = field.read(cx).text.clone();
                if !text.trim().is_empty() {
                    field.update(cx, |f, cx| f.set_text("", cx));
                    cx.defer(move |cx| {
                        let _ = reminder_service::quick_add_todo(&text, cx);
                    });
                }
            }
        });
        Self { filter: TodoFilter::Today, input, scroll: ScrollHandle::new(), attention_cache: AttentionCache::default(), _sub: sub }
    }
}

/// Partition items for badge counts and filtering.
pub fn filter_items(items: &[TodoReminderItem], filter: TodoFilter, now_ms: i64) -> Vec<TodoReminderItem> {
    let today = tasks::local_day(now_ms);
    let mut out: Vec<TodoReminderItem> = items.iter().filter(|it| match filter {
        TodoFilter::Overdue => !it.done && it.reminder.is_some_and(|r| r.expire < now_ms),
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

impl Workspace {
    pub(crate) fn render_todos_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let now_ms = crate::time::now_ms() as i64;
        let today = tasks::local_day(now_ms);
        let live = self.current.as_deref().zip(self.editor.as_ref()).map(|(id, ed)| {
            let doc = &ed.read(cx).core.doc;
            (id, fdl_core::model::display_title(&doc.title.text), doc.tasks_and_reminders())
        });
        let all = reminder_service::all_items_with_live(live, cx);
        let filter = self.todos.filter;
        let (mut overdue_n, mut today_n, mut upcoming_n, mut all_n, mut done_n) = (0usize, 0usize, 0usize, 0usize, 0usize);
        let mut list = Vec::new();
        for it in all {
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
            let is_overdue = it.reminder.is_some_and(|r| r.expire < now_ms);
            let is_today = it.reminder.is_some_and(|r| tasks::local_day(r.expire) <= today);
            let is_upcoming = it.reminder.is_some_and(|r| tasks::local_day(r.expire) > today);
            if is_overdue { overdue_n += 1; }
            if is_today { today_n += 1; }
            if is_upcoming { upcoming_n += 1; }
            let keep = match filter {
                TodoFilter::Overdue => is_overdue,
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

        let header = div()
            .h(px(crate::app::HEADER_H))
            .pl(px(28.))
            .pr(px(crate::ui::header_right_inset() + 12.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .title_bar()
            .child(
                div().flex().items_center().gap(px(9.))
                    .child(icon("list-todo", 18., color::foreground()))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(color::foreground()).child(tr("待办与提醒", "Todos & Reminders"))),
            )
            .child(
                div().no_drag().flex().items_center().gap(px(8.))
                    .when(!cfg!(target_family = "wasm"), |d| {
                        d.child(
                            Button::ghost("todos-sticky-btn")
                                .sized(ButtonSize::Tool)
                                .icon("sticky-note")
                                .label(tr("胶囊", "Capsule"))
                                .tip(tr("显示或隐藏贴边胶囊", "Show or hide edge capsule"), None)
                                .on_click(cx.listener(|_, _, _, cx| cx.defer(crate::sticky_note::toggle))),
                        )
                    }),
            );

        let seg = Segmented::new()
            .child(Segment::new("tf-overdue", format!("{} ({overdue_n})", tr("逾期", "Overdue"))).selected(filter == TodoFilter::Overdue).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Overdue; cx.notify(); })))
            .child(Segment::new("tf-today", format!("{} ({today_n})", tr("今日", "Today"))).selected(filter == TodoFilter::Today).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Today; cx.notify(); })))
            .child(Segment::new("tf-upcoming", format!("{} ({upcoming_n})", tr("即将到来", "Upcoming"))).selected(filter == TodoFilter::Upcoming).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Upcoming; cx.notify(); })))
            .child(Segment::new("tf-all", format!("{} ({all_n})", tr("全部未完成", "All Pending"))).selected(filter == TodoFilter::All).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::All; cx.notify(); })))
            .child(Segment::new("tf-done", format!("{} ({done_n})", tr("已完成", "Done"))).selected(filter == TodoFilter::Done).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Done; cx.notify(); })));

        let input_focused = self.todos.input.read(cx).is_focused(window);
        let quick_bar = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Field::new("todos-quick-field")
                    .sized(FieldSize::Sm)
                    .focused(input_focused)
                    .flex_1()
                    .child(div().flex_1().min_w_0().child(self.todos.input.clone())),
            )
            .child(
                Button::primary("todos-quick-add")
                    .sized(ButtonSize::Sm)
                    .label(tr("添加", "Add"))
                    .on_click(cx.listener(|w, _, _, cx| {
                        let text = w.todos.input.read(cx).text.clone();
                        if !text.trim().is_empty() {
                            w.todos.input.update(cx, |f, cx| f.set_text("", cx));
                            cx.defer(move |cx| { let _ = reminder_service::quick_add_todo(&text, cx); });
                        }
                    })),
            );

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
                let doc_jump = doc_id.clone();
                let ref_jump = block_ref.clone();
                let doc_snz = doc_id.clone();
                let ref_snz = block_ref.clone();
                let doc_tmr = doc_id.clone();
                let ref_tmr = block_ref.clone();
                let doc_clr = doc_id.clone();
                let ref_clr = block_ref.clone();
                let rem_expire = it.reminder.map(|r| r.expire);
                let done = it.done;
                let is_todo = it.is_todo;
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
                    div().flex_none().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(tone).child(label)
                });

                let row_group = SharedString::from(format!("todo-row-{ix}"));
                let base_ms = it.reminder.map_or(now_ms, |rem| rem.expire.max(now_ms));

                let row = div()
                    .id(("todo-row", ix))
                    .group(row_group.clone())
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .hover(|s| s.bg(color::muted_half()))
                    .child(if is_todo {
                        div()
                            .id(("todo-chk", ix))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                let d = doc_id.clone();
                                let r = block_ref.clone();
                                cx.defer(move |cx| { let _ = reminder_service::toggle_todo(&d, &r, !done, cx); });
                            }))
                            .child(Checkbox::new(done))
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
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let d = doc_jump.clone();
                                let r = ref_jump.clone();
                                cx.defer(move |cx| reminder_service::jump_to_item(d, r, cx));
                            }))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if done { color::muted_foreground() } else { color::foreground() })
                                    .when(done, |d| d.line_through())
                                    .child(text),
                            )
                            .child(
                                div().flex().items_center().gap(px(8.))
                                    .child(
                                        div().flex().items_center().gap(px(4.)).text_size(px(12.)).text_color(color::muted_foreground())
                                            .child(icon("file-text", 12., color::muted_foreground()))
                                            .child(div().truncate().child(it.doc_title.clone())),
                                    )
                                    .children(rem_meta),
                            ),
                    )
                    .when(!done, |d| {
                        let clear_btn = rem_expire.map(|exp| {
                            let d = doc_clr.clone();
                            let r = ref_clr.clone();
                            Button::ghost(("todo-clear-rem", ix))
                                .sized(ButtonSize::Xs)
                                .icon("x")
                                .when(!is_todo, |b| b.label(tr("清除提醒", "Clear")))
                                .tip(tr("清除日期提醒", "Clear reminder"), None)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let d = d.clone();
                                    let r = r.clone();
                                    cx.defer(move |cx| { let _ = reminder_service::clear_item_reminder(&d, &r, Some(exp), cx); });
                                }))
                        });
                        d.child(
                            div().flex_none().flex().items_center().gap(px(2.))
                                .child(
                                    div().flex().items_center().gap(px(2.))
                                        .invisible()
                                        .group_hover(row_group, |s| s.visible())
                                        .child(
                                            Button::ghost(("todo-1h", ix))
                                                .sized(ButtonSize::Xs)
                                                .label("+1h")
                                                .tip(tr("推迟 1 小时", "Snooze 1 hour"), None)
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    let d = doc_snz.clone();
                                                    let r = ref_snz.clone();
                                                    let t = base_ms + HOUR_MS;
                                                    cx.defer(move |cx| {
                                                        let rem = tasks::make_reminder(t, false, None, None);
                                                        let _ = reminder_service::set_item_reminder(&d, &r, Some(rem), cx);
                                                    });
                                                })),
                                        )
                                        .child(
                                            Button::ghost(("todo-tmr", ix))
                                                .sized(ButtonSize::Xs)
                                                .label(tr("明早", "Tmr"))
                                                .tip(tr("推迟到明早 09:00", "Snooze to tomorrow 09:00"), None)
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    let d = doc_tmr.clone();
                                                    let r = ref_tmr.clone();
                                                    let t = reminder_service::tomorrow_morning_ms(now_ms);
                                                    cx.defer(move |cx| {
                                                        let rem = tasks::make_reminder(t, false, None, None);
                                                        let _ = reminder_service::set_item_reminder(&d, &r, Some(rem), cx);
                                                    });
                                                })),
                                        )
                                        .when(is_todo, |d| d.children(clear_btn.as_ref().map(|_| {
                                            let d = doc_clr.clone();
                                            let r = ref_clr.clone();
                                            let exp = rem_expire;
                                            Button::ghost(("todo-clr-hover", ix))
                                                .sized(ButtonSize::Xs)
                                                .icon("x")
                                                .tip(tr("清除日期提醒", "Clear reminder"), None)
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    let d = d.clone();
                                                    let r = r.clone();
                                                    cx.defer(move |cx| { let _ = reminder_service::clear_item_reminder(&d, &r, exp, cx); });
                                                }))
                                        }))),
                                )
                                .when(!is_todo, |d| d.children(clear_btn)),
                        )
                    });

                rows = rows.child(row);
                if ix + 1 < n { rows = rows.child(Separator::new()); }
            }
        }

        let content = div()
            .w_full()
            .max_w(px(760.))
            .mx_auto()
            .px(px(24.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(seg)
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

//! Sidebar "待办与提醒" aggregated view (`View::Todos`): filters across all
//! documents (`.md` and `.xml`) by Overdue / Today / Upcoming / All Pending /
//! Completed, with inline quick-add, checkbox write-back, quick snooze and
//! jump-to-block navigation.

use crate::app::Workspace;
use crate::design::{Button, ButtonSize, Card, Checkbox, Field, FieldSize, Segment, Segmented, Separator, color, icon};
use crate::input::{TextField, TextFieldEvent};
use crate::reminder_service;
use crate::settings::tr;
use crate::ui::TitleBarExt;
use fdl_core::model::TodoReminderItem;
use fdl_core::tasks::{self, HOUR_MS};
use gpui::{prelude::FluentBuilder, *};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TodoFilter {
    Overdue,
    #[default]
    Today,
    Upcoming,
    All,
    Done,
}

pub struct TodosState {
    pub filter: TodoFilter,
    pub input: Entity<TextField>,
    pub scroll: ScrollHandle,
    _sub: Subscription,
}

impl TodosState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| {
            let mut f = TextField::new("快速添加待办（支持 15:00 / 明天 9:00）…", cx);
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
        Self { filter: TodoFilter::Today, input, scroll: ScrollHandle::new(), _sub: sub }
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

/// Count of overdue + today pending items for the sidebar badge.
pub fn attention_count_for(ws: &Workspace, cx: &App) -> (usize, usize) {
    let now_ms = crate::time::now_ms() as i64;
    let today = tasks::local_day(now_ms);
    let live = ws.current.as_deref().zip(ws.editor.as_ref()).map(|(id, ed)| {
        let doc = &ed.read(cx).core.doc;
        (id, fdl_core::model::display_title(&doc.title.text), doc.tasks_and_reminders())
    });
    let items = reminder_service::all_items_with_live(live, cx);
    let mut overdue = 0usize;
    let mut today_n = 0usize;
    for it in &items {
        if it.done { continue; }
        if let Some(r) = it.reminder {
            if r.expire < now_ms { overdue += 1; }
            else if tasks::local_day(r.expire) == today { today_n += 1; }
        }
    }
    (overdue, today_n)
}

impl Workspace {
    pub(crate) fn render_todos_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let now_ms = crate::time::now_ms() as i64;
        let live = self.current.as_deref().zip(self.editor.as_ref()).map(|(id, ed)| {
            let doc = &ed.read(cx).core.doc;
            (id, fdl_core::model::display_title(&doc.title.text), doc.tasks_and_reminders())
        });
        let all = reminder_service::all_items_with_live(live, cx);
        let filter = self.todos.filter;
        let list = filter_items(&all, filter, now_ms);
        let overdue_n = filter_items(&all, TodoFilter::Overdue, now_ms).len();
        let today_n = filter_items(&all, TodoFilter::Today, now_ms).len();
        let upcoming_n = filter_items(&all, TodoFilter::Upcoming, now_ms).len();
        let all_n = filter_items(&all, TodoFilter::All, now_ms).len();
        let done_n = filter_items(&all, TodoFilter::Done, now_ms).len();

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
                    .when(cfg!(target_os = "windows"), |d| {
                        d.child(
                            Button::outline("todos-sticky-btn")
                                .sized(ButtonSize::Tool)
                                .icon("sticky-note")
                                .label(tr("桌面便签", "Sticky Note"))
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

                let row = div()
                    .id(("todo-row", ix))
                    .group("todo-row")
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .hover(|s| s.bg(color::muted_half()))
                    .child(if is_todo {
                        div()
                            .id(("todo-chk", ix))
                            .cursor_default()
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
                        d.child(
                            div().flex_none().flex().items_center().gap(px(2.))
                                .invisible()
                                .group_hover("todo-row", |s| s.visible())
                                .child(
                                    Button::ghost(("todo-1h", ix))
                                        .sized(ButtonSize::Xs)
                                        .label("+1h")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            let d = doc_snz.clone();
                                            let r = ref_snz.clone();
                                            let t = now_ms + HOUR_MS;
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
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            let d = doc_tmr.clone();
                                            let r = ref_tmr.clone();
                                            let t = reminder_service::tomorrow_morning_ms(now_ms);
                                            cx.defer(move |cx| {
                                                let rem = tasks::make_reminder(t, false, None, None);
                                                let _ = reminder_service::set_item_reminder(&d, &r, Some(rem), cx);
                                            });
                                        })),
                                ),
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

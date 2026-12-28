//! Sidebar "待办与提醒" aggregated view (`View::Todos`): filters across all
//! documents (`.md` and `.xml`) by Today / Upcoming / All Pending / Completed,
//! with inline quick-add, checkbox write-back, quick snooze and jump-to-block
//! navigation.

use crate::app::{View, Workspace};
use crate::design::{Button, ButtonSize, Card, Checkbox, Dialog, Field, FieldSize, Segment, Segmented, Separator, Toast, ToastTone, chip, color, focus, geo, icon, scrim};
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
const MAX_DELETE_PREVIEW: usize = 8;

/// Snapshot of one task about to be removed, shown in the pre-delete impact review dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingDeletePreview {
    pub doc_id: String,
    pub block_ref: String,
    pub doc_title: String,
    pub text: String,
}

#[derive(Clone, Debug)]
struct VisibleTaskRow {
    key: tasks::TaskKey,
    doc_title: String,
    text: String,
    is_todo: bool,
    context_only: bool,
}

/// Compute contiguous `Shift`-click selection keys between `anchor` and `target` in visual row order.
/// Intermediate `context_only` placeholder ancestor rows are skipped unless explicitly clicked as `target`.
pub(crate) fn range_select_keys(
    rows: &[(tasks::TaskKey, bool)],
    anchor: Option<&tasks::TaskKey>,
    target: &tasks::TaskKey,
) -> Vec<tasks::TaskKey> {
    let Some(target_idx) = rows.iter().position(|(k, _)| k == target) else {
        return Vec::new();
    };
    let Some(anchor_idx) = anchor.and_then(|a| rows.iter().position(|(k, _)| k == a)) else {
        return vec![target.clone()];
    };
    let (lo, hi) = if anchor_idx <= target_idx { (anchor_idx, target_idx) } else { (target_idx, anchor_idx) };
    rows[lo..=hi]
        .iter()
        .enumerate()
        .filter_map(|(off, (k, context_only))| {
            let idx = lo + off;
            (!*context_only || idx == target_idx).then(|| k.clone())
        })
        .collect()
}

/// Remove any selected keys or anchor no longer present in `visible_keys`.
pub(crate) fn prune_stale_selection(
    selected: &mut HashSet<tasks::TaskKey>,
    anchor: &mut Option<tasks::TaskKey>,
    visible_keys: &HashSet<tasks::TaskKey>,
) -> bool {
    let before = selected.len();
    selected.retain(|k| visible_keys.contains(k));
    let mut pruned = selected.len() != before;
    if anchor.as_ref().is_some_and(|a| !visible_keys.contains(a)) {
        *anchor = None;
        pruned = true;
    }
    pruned
}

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
    batch_mode: bool,
    selected: HashSet<tasks::TaskKey>,
    anchor: Option<tasks::TaskKey>,
    pub(crate) delete_confirm: Option<Vec<PendingDeletePreview>>,
    visible_rows: Vec<VisibleTaskRow>,
    submitting: bool,
    pub scroll: ScrollHandle,
    attention_cache: AttentionCache,
    _sub: Subscription,
}

impl TodosState {
    pub(crate) fn clear_selection(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.delete_confirm = None;
    }

    pub(crate) fn exit_batch(&mut self) {
        self.batch_mode = false;
        self.clear_selection();
    }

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
            batch_mode: false,
            selected: HashSet::new(),
            anchor: None,
            delete_confirm: None,
            visible_rows: Vec::new(),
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
    fn handle_todo_row_select(&mut self, key: tasks::TaskKey, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if modifiers.shift {
            let visible: Vec<(tasks::TaskKey, bool)> = self.todos.visible_rows.iter().map(|r| (r.key.clone(), r.context_only)).collect();
            let keys = range_select_keys(&visible, self.todos.anchor.as_ref(), &key);
            for k in keys {
                self.todos.selected.insert(k);
            }
            if self.todos.anchor.is_none() {
                self.todos.anchor = Some(key);
            }
        } else {
            if !self.todos.selected.remove(&key) {
                self.todos.selected.insert(key.clone());
            }
            self.todos.anchor = Some(key);
        }
        cx.notify();
    }

    fn select_all_visible_todos(&mut self, cx: &mut Context<Self>) {
        self.todos.selected.clear();
        let mut first = None;
        for row in &self.todos.visible_rows {
            if row.context_only { continue; }
            if first.is_none() { first = Some(row.key.clone()); }
            self.todos.selected.insert(row.key.clone());
        }
        if first.is_some() {
            self.todos.anchor = first;
        }
        cx.notify();
    }

    fn selected_delete_previews(&self) -> Vec<PendingDeletePreview> {
        self.todos.visible_rows.iter()
            .filter(|r| self.todos.selected.contains(&r.key))
            .map(|r| PendingDeletePreview {
                doc_id: r.key.doc_id.clone(),
                block_ref: r.key.block_ref.clone(),
                doc_title: r.doc_title.clone(),
                text: r.text.clone(),
            })
            .collect()
    }

    fn open_todos_delete_confirm(&mut self, cx: &mut Context<Self>) {
        let previews = self.selected_delete_previews();
        if !previews.is_empty() {
            self.todos.delete_confirm = Some(previews);
            cx.notify();
        }
    }

    fn confirm_todos_batch_delete(&mut self, cx: &mut Context<Self>) {
        let Some(items) = self.todos.delete_confirm.take() else { return };
        let pairs: Vec<(String, String)> = items.into_iter().map(|it| (it.doc_id, it.block_ref)).collect();
        self.todos.exit_batch();
        cx.notify();
        if !pairs.is_empty() {
            cx.defer(move |cx| reminder_service::batch_delete_todos_with_feedback(pairs, false, cx));
        }
    }

    pub(crate) fn handle_todos_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer_open(window) || self.search_open || self.rename.is_some() || self.todos.tags.open || self.todos.input.read(cx).is_focused(window) {
            return false;
        }
        let m = &ev.keystroke.modifiers;
        match ev.keystroke.key.as_str() {
            "escape" if self.todos.batch_mode || !self.todos.selected.is_empty() => {
                self.todos.exit_batch();
                cx.notify();
                true
            }
            "delete" if !m.modified() && !self.todos.selected.is_empty() => {
                self.open_todos_delete_confirm(cx);
                true
            }
            "a" if (m.control || m.platform) && !m.alt && !m.shift => {
                if !self.todos.visible_rows.is_empty() {
                    self.select_all_visible_todos(cx);
                }
                true
            }
            _ => false,
        }
    }

    pub(crate) fn render_todos_delete_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let items = self.todos.delete_confirm.as_ref()?;
        let total = items.len();
        if total == 0 { return None; }
        let g = geo();
        let ws_esc = cx.entity().downgrade();
        let ws_ok = cx.entity().downgrade();
        let title = crate::localized_count!(total, "删除这 {} 项待办？", "Delete {} task?", "Delete {} tasks?", total);
        let desc = tr(
            "将从对应笔记中移除所选条目，未选中的子任务会自动保留（可通过通知一键撤销）。",
            "Selected items will be removed from their notes. Unselected subtasks are kept and can be undone from the toast.",
        );

        let mut list_box = div()
            .id("todos-del-preview-list")
            .w_full()
            .max_h(px(264.))
            .overflow_hidden()
            .rounded(px(g.button_r))
            .bg(color::muted_half())
            .border_1()
            .border_color(color::border())
            .flex()
            .flex_col();
        let shown = total.min(MAX_DELETE_PREVIEW);
        for (i, it) in items.iter().take(shown).enumerate() {
            if i > 0 { list_box = list_box.child(Separator::new()); }
            let preview_text = if it.text.is_empty() { tr("（无内容）", "(Empty)").to_string() } else { it.text.clone() };
            list_box = list_box.child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(g.text_xs))
                    .child(icon("file-text", 12., color::muted_foreground()))
                    .child(div().flex_none().max_w(px(140.)).truncate().text_color(color::muted_foreground()).child(it.doc_title.clone()))
                    .child(div().flex_none().text_color(color::muted_foreground()).child("·"))
                    .child(div().flex_1().min_w_0().truncate().text_color(color::foreground()).child(preview_text)),
            );
        }
        if total > MAX_DELETE_PREVIEW {
            list_box = list_box
                .child(Separator::new())
                .child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .text_size(px(g.text_xs))
                        .text_color(color::muted_foreground())
                        .child(crate::localized_format!("…等共 {total} 项", "…and more ({total} total)")),
                );
        }

        let vw = f32::from(window.viewport_size().width);
        let dialog_w = if crate::theme::compact(vw) { 460f32.min(vw - 32.) } else { 460. };
        let dialog = Dialog::alert("todos-batch-delete-confirm")
            .keys(
                &self.dialog_focus,
                move |_: &mut Window, cx: &mut App| { let _ = ws_esc.update(cx, |w, cx| { w.todos.delete_confirm = None; cx.notify(); }); },
                Some(move |_: &mut Window, cx: &mut App| { let _ = ws_ok.update(cx, |w, cx| w.confirm_todos_batch_delete(cx)); }),
            )
            .w(px(dialog_w))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .title(title)
            .description(desc)
            .child(list_box)
            .footer(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::outline("todos-del-confirm-cancel")
                            .label(tr("取消", "Cancel"))
                            .on_click(cx.listener(|w, _, _, cx| {
                                w.todos.delete_confirm = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::destructive("todos-del-confirm-ok")
                            .label(tr("确认删除", "Delete"))
                            .autofocus()
                            .on_click(cx.listener(|w, _, _, cx| w.confirm_todos_batch_delete(cx))),
                    ),
            );
        Some(
            deferred(
                scrim()
                    .id("todos-batch-delete-mask")
                    .on_mouse_down(MouseButton::Left, cx.listener(|w, _, _, cx| {
                        w.todos.delete_confirm = None;
                        cx.notify();
                    }))
                    .child(dialog),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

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
        let active_tag_key = active_cat.as_ref().and_then(|c| c.tag_key()).map(str::to_string);
        let mut visible_rows = Vec::with_capacity(projected_rows.len());
        let mut visible_keys = HashSet::with_capacity(projected_rows.len());
        for trow in &projected_rows {
            let node = &forest.nodes[trow.node];
            let display_text = tasks::strip_redundant_category_tag(&node.text, active_tag_key.as_deref());
            visible_keys.insert(node.key.clone());
            visible_rows.push(VisibleTaskRow {
                key: node.key.clone(),
                doc_title: node.doc_title.clone(),
                text: display_text,
                is_todo: node.is_todo,
                context_only: trow.context_only,
            });
        }
        prune_stale_selection(&mut self.todos.selected, &mut self.todos.anchor, &visible_keys);
        self.todos.visible_rows = visible_rows;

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
            .child(Segment::new("tf-today", format!("{} ({today_n})", tr("今日", "Today"))).selected(filter == TodoFilter::Today).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Today; w.todos.clear_selection(); cx.notify(); })))
            .child(Segment::new("tf-upcoming", format!("{} ({upcoming_n})", tr("即将到来", "Upcoming"))).selected(filter == TodoFilter::Upcoming).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Upcoming; w.todos.clear_selection(); cx.notify(); })))
            .child(Segment::new("tf-all", format!("{} ({all_n})", tr("全部未完成", "All Pending"))).selected(filter == TodoFilter::All).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::All; w.todos.clear_selection(); cx.notify(); })))
            .child(Segment::new("tf-done", format!("{} ({done_n})", tr("已完成", "Done"))).selected(filter == TodoFilter::Done).on_click(cx.listener(|w, _, _, cx| { w.todos.filter = TodoFilter::Done; w.todos.clear_selection(); cx.notify(); })));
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
                    .on_click(cx.listener(|w, _, _, cx| { w.todos.category = None; w.todos.clear_selection(); cx.notify(); })),
            )
            .child(
                Button::ghost("todos-cat-untagged")
                    .sized(ButtonSize::Xs)
                    .label(format!("{} ({untagged_n})", tr("未分类", "Untagged")))
                    .selected(active_cat == Some(tasks::TaskCategory::Untagged))
                    .on_click(cx.listener(|w, _, _, cx| {
                        w.todos.category = Some(tasks::TaskCategory::Untagged);
                        w.todos.clear_selection();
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
                        w.todos.clear_selection();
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

        let batch_active = self.todos.batch_mode || !self.todos.selected.is_empty();
        let sel_count = self.todos.selected.len();
        let selectable_count = self.todos.visible_rows.iter().filter(|r| !r.context_only).count();
        let all_selectable_selected = selectable_count > 0
            && self.todos.visible_rows.iter().filter(|r| !r.context_only).all(|r| self.todos.selected.contains(&r.key));
        let selected_todo_pairs: Vec<(String, String)> = self.todos.visible_rows.iter()
            .filter(|r| r.is_todo && self.todos.selected.contains(&r.key))
            .map(|r| (r.key.doc_id.clone(), r.key.block_ref.clone()))
            .collect();
        let selected_all_pairs: Vec<(String, String)> = self.todos.visible_rows.iter()
            .filter(|r| self.todos.selected.contains(&r.key))
            .map(|r| (r.key.doc_id.clone(), r.key.block_ref.clone()))
            .collect();

        let batch_bar = if batch_active {
            let todo_pairs_toggle = selected_todo_pairs.clone();
            let target_done = filter != TodoFilter::Done;
            let pairs_1h = selected_all_pairs.clone();
            let pairs_tmr = selected_all_pairs.clone();
            div()
                .id("todos-batch-bar")
                .w_full()
                .px(px(12.))
                .py(px(7.))
                .rounded(px(g.button_r))
                .bg(color::muted())
                .border_1()
                .border_color(color::border())
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div().flex().flex_wrap().items_center().gap(px(6.))
                        .child(
                            div().text_size(px(g.text_xs)).font_weight(FontWeight::MEDIUM).text_color(color::foreground())
                                .child(crate::localized_format!("已选 {sel_count} 项", "{sel_count} selected")),
                        )
                        .child(if all_selectable_selected {
                            Button::ghost("todos-sel-clear")
                                .sized(ButtonSize::Xs)
                                .label(tr("清空选择", "Clear"))
                                .on_click(cx.listener(|w, _, _, cx| { w.todos.clear_selection(); cx.notify(); }))
                        } else {
                            Button::ghost("todos-sel-all")
                                .sized(ButtonSize::Xs)
                                .label(tr("全选", "Select all"))
                                .disabled(selectable_count == 0)
                                .on_click(cx.listener(|w, _, _, cx| w.select_all_visible_todos(cx)))
                        })
                        .when(sel_count > 0 && !all_selectable_selected, |d| {
                            d.child(
                                Button::ghost("todos-sel-clear-extra")
                                    .sized(ButtonSize::Xs)
                                    .label(tr("清空选择", "Clear"))
                                    .on_click(cx.listener(|w, _, _, cx| { w.todos.clear_selection(); cx.notify(); })),
                            )
                        })
                        .child(
                            Button::ghost("todos-batch-exit")
                                .sized(ButtonSize::Xs)
                                .icon("x")
                                .label(tr("退出批量", "Done"))
                                .on_click(cx.listener(|w, _, _, cx| { w.todos.exit_batch(); cx.notify(); })),
                        ),
                )
                .child(
                    div().flex().flex_wrap().items_center().gap(px(6.))
                        .child(
                            Button::outline(if target_done { "todos-batch-complete" } else { "todos-batch-reopen" })
                                .sized(ButtonSize::Xs)
                                .icon(if target_done { "check" } else { "restore" })
                                .label(if target_done { tr("标为完成", "Complete") } else { tr("恢复未完成", "Reopen") })
                                .disabled(todo_pairs_toggle.is_empty())
                                .on_click(cx.listener(move |w, _, _, cx| {
                                    let pairs = todo_pairs_toggle.clone();
                                    w.todos.exit_batch();
                                    cx.notify();
                                    cx.defer(move |cx| reminder_service::batch_toggle_todos_with_feedback(pairs, target_done, false, cx));
                                })),
                        )
                        .when(filter != TodoFilter::Done, |d| {
                            d.child(
                                Button::outline("todos-batch-1h")
                                    .sized(ButtonSize::Xs)
                                    .label("+1h")
                                    .disabled(pairs_1h.is_empty())
                                    .tip(tr("批量推迟 1 小时", "Snooze selected 1 hour"), None)
                                    .on_click(cx.listener(move |w, _, _, cx| {
                                        let pairs = pairs_1h.clone();
                                        let n = pairs.len();
                                        let t = now_ms + HOUR_MS;
                                        let msg = crate::localized_count!(n, "已将 {} 条待办推迟 1 小时", "Snoozed {} to-do for 1 hour", "Snoozed {} to-dos for 1 hour", n);
                                        w.todos.exit_batch();
                                        cx.notify();
                                        cx.defer(move |cx| reminder_service::batch_snooze_todos_with_feedback(pairs, t, msg, true, false, cx));
                                    })),
                            )
                            .child(
                                Button::outline("todos-batch-tmr")
                                    .sized(ButtonSize::Xs)
                                    .label(tr("明早", "Tomorrow"))
                                    .disabled(pairs_tmr.is_empty())
                                    .tip(tr("批量推迟到明早 09:00", "Snooze selected to tomorrow 09:00"), None)
                                    .on_click(cx.listener(move |w, _, _, cx| {
                                        let pairs = pairs_tmr.clone();
                                        let n = pairs.len();
                                        let t = reminder_service::tomorrow_morning_ms(now_ms);
                                        let msg = crate::localized_count!(n, "已将 {} 条待办推迟到明早 09:00", "Snoozed {} to-do to tomorrow 09:00", "Snoozed {} to-dos to tomorrow 09:00", n);
                                        w.todos.exit_batch();
                                        cx.notify();
                                        cx.defer(move |cx| reminder_service::batch_snooze_todos_with_feedback(pairs, t, msg, true, false, cx));
                                    })),
                            )
                        })
                        .child(
                            Button::destructive("todos-batch-delete")
                                .sized(ButtonSize::Xs)
                                .icon("bin")
                                .label(tr("删除", "Delete"))
                                .disabled(sel_count == 0)
                                .on_click(cx.listener(|w, _, _, cx| w.open_todos_delete_confirm(cx))),
                        ),
                )
        } else {
            let hint = if cfg!(target_os = "macos") {
                tr("点击跳转原文 · ⌘ 多选 · Shift 连选", "Click to open · ⌘ multi-select · Shift range")
            } else {
                tr("点击跳转原文 · Ctrl 多选 · Shift 连选", "Click to open · Ctrl multi-select · Shift range")
            };
            div()
                .id("todos-utility-bar")
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(div().text_size(px(g.text_xs)).text_color(color::muted_foreground()).child(hint))
                .child(
                    div().flex().items_center().gap(px(6.))
                        .when(filter == TodoFilter::Done && done_n > 0, |d| {
                            d.child(
                                Button::ghost("todos-clear-done")
                                    .sized(ButtonSize::Xs)
                                    .icon("bin")
                                    .label(tr("清理已完成", "Clear completed"))
                                    .on_click(cx.listener(|w, _, _, cx| {
                                        w.select_all_visible_todos(cx);
                                        w.open_todos_delete_confirm(cx);
                                    })),
                            )
                        })
                        .when(!self.todos.visible_rows.is_empty(), |d| {
                            d.child(
                                Button::outline("todos-batch-toggle")
                                    .sized(ButtonSize::Xs)
                                    .icon("batch")
                                    .label(tr("批量选择", "Select"))
                                    .on_click(cx.listener(|w, _, window, cx| {
                                        w.todos.batch_mode = true;
                                        window.focus(&w.focus, cx);
                                        cx.notify();
                                    })),
                            )
                        }),
                )
        };

        let mut rows = Card::new("todos-list-card").w_full().overflow_hidden();
        if projected_rows.is_empty() {
            rows = rows.child(
                div().py(px(40.)).flex().items_center().justify_center().text_size(px(14.)).text_color(color::muted_foreground())
                    .child(tr("当前筛选下没有待办或提醒", "No tasks or reminders in this view")),
            );
        } else {
            let n = projected_rows.len();
            let in_batch_mode = self.todos.batch_mode;
            for (ix, trow) in projected_rows.into_iter().enumerate() {
                let node = &forest.nodes[trow.node];
                let doc_id = node.key.doc_id.clone();
                let block_ref = node.key.block_ref.clone();
                let row_key = node.key.clone();
                let is_selected = self.todos.selected.contains(&row_key);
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
                let sel_key = row_key.clone();
                let chk_key = row_key.clone();
                let main_key = row_key;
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
                let d_rmtag = doc_id.clone();
                let r_rmtag = block_ref.clone();
                let d_del = doc_id;
                let r_del = block_ref;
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

                let del_btn = is_todo.then(|| {
                    Button::ghost(("todo-del", ix))
                        .sized(ButtonSize::Xs)
                        .icon("bin")
                        .opacity(0.)
                        .group_hover(row_group.clone(), |s| s.opacity(1.))
                        .tip(tr("删除待办", "Delete task"), None)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let d = d_del.clone();
                            let r = r_del.clone();
                            cx.defer(move |cx| reminder_service::batch_delete_todos_with_feedback(vec![(d, r)], false, cx));
                        }))
                });

                let actions = if !done {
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
                    Some(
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
                            .children(clr_btn)
                            .children(del_btn),
                    )
                } else {
                    del_btn.map(|btn| div().flex_none().flex().items_center().gap(px(2.)).child(btn))
                };

                let row = div()
                    .id(("todo-row", ix))
                    .group(row_group.clone())
                    .pl(px((if is_selected { 14. } else { 16. }) + indent))
                    .pr(px(16.))
                    .py(px(11.))
                    .when(trow.context_only, |d| d.opacity(0.62))
                    .when(is_selected, |d| d.bg(color::muted()).border_l_2().border_color(color::primary()))
                    .when(!is_selected, |d| d.hover(|s| s.bg(color::muted_half())))
                    .flex()
                    .items_center()
                    .gap(px(10.))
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
                    .child(if in_batch_mode {
                        focus::focusable(div().id(("todo-sel", ix)).cursor_default().child(Checkbox::new(is_selected)), 4.)
                            .on_click(cx.listener(move |w, ev: &ClickEvent, window, cx| {
                                w.handle_todo_row_select(sel_key.clone(), ev.modifiers(), window, cx);
                            }))
                            .into_any_element()
                    } else if is_todo {
                        focus::focusable(div().id(("todo-chk", ix)).cursor_default().child(Checkbox::new(done)), 4.)
                            .on_click(cx.listener(move |w, ev: &ClickEvent, window, cx| {
                                let m = ev.modifiers();
                                if m.control || m.platform || m.shift {
                                    w.handle_todo_row_select(chk_key.clone(), m, window, cx);
                                } else {
                                    let d = d_tog.clone();
                                    let r = r_tog.clone();
                                    cx.defer(move |cx| reminder_service::toggle_todo_with_feedback(d, r, !done, prev_rem, false, cx));
                                }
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
                            .on_click(cx.listener(move |w, ev: &ClickEvent, window, cx| {
                                let m = ev.modifiers();
                                if w.todos.batch_mode || m.control || m.platform || m.shift {
                                    w.handle_todo_row_select(main_key.clone(), m, window, cx);
                                } else {
                                    let d = d_open.clone();
                                    let r = r_open.clone();
                                    cx.defer(move |cx| reminder_service::jump_to_item(d, r, cx));
                                }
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
                    .children(actions)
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
            .child(batch_bar)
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
    use super::{QuickAddOutcome, TodoFilter, clear_if_unchanged, prune_stale_selection, quick_add_outcome, range_select_keys, should_parse_time};
    use fdl_core::model::InlineReminder;
    use fdl_core::tasks::{self, TaskKey};
    use std::collections::HashSet;

    fn key(doc: &str, r: &str) -> TaskKey {
        TaskKey { top: "lib".into(), doc_id: doc.into(), block_ref: r.into() }
    }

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

    #[test]
    fn shift_range_select_skips_context_only_ancestors_unless_explicitly_clicked() {
        let k0 = key("d1", "#1");
        let ctx_parent = key("d1", "#2");
        let k2 = key("d1", "#3");
        let k3 = key("d2", "#1");
        let rows = vec![
            (k0.clone(), false),
            (ctx_parent.clone(), true),
            (k2.clone(), false),
            (k3.clone(), false),
        ];

        // Forward range skips intermediate context_only row.
        assert_eq!(range_select_keys(&rows, Some(&k0), &k3), vec![k0.clone(), k2.clone(), k3.clone()]);
        // Reverse range also skips intermediate context_only row.
        assert_eq!(range_select_keys(&rows, Some(&k3), &k0), vec![k0.clone(), k2.clone(), k3.clone()]);
        // Explicitly clicking a context_only row includes it as target.
        assert_eq!(range_select_keys(&rows, Some(&k0), &ctx_parent), vec![k0.clone(), ctx_parent.clone()]);
        // Without a visible anchor, falls back to just the clicked row.
        assert_eq!(range_select_keys(&rows, None, &k2), vec![k2.clone()]);
        assert_eq!(range_select_keys(&rows, Some(&key("gone", "#9")), &k2), vec![k2.clone()]);
        // Clicking an invisible key returns empty.
        assert!(range_select_keys(&rows, Some(&k0), &key("gone", "#9")).is_empty());
    }

    #[test]
    fn prune_stale_selection_drops_removed_rows_and_stale_anchor() {
        let k1 = key("d1", "#1");
        let k2 = key("d1", "#2");
        let k3 = key("d2", "#1");
        let mut selected: HashSet<TaskKey> = [k1.clone(), k2.clone(), k3.clone()].into_iter().collect();
        let mut anchor = Some(k2.clone());

        // When k2 disappears, both selection and anchor are pruned.
        let visible: HashSet<TaskKey> = [k1.clone(), k3.clone()].into_iter().collect();
        assert!(prune_stale_selection(&mut selected, &mut anchor, &visible));
        assert_eq!(selected, [k1.clone(), k3.clone()].into_iter().collect());
        assert_eq!(anchor, None);

        // When anchor is still visible and no keys disappeared, nothing is pruned.
        anchor = Some(k1.clone());
        assert!(!prune_stale_selection(&mut selected, &mut anchor, &visible));
        assert_eq!(anchor, Some(k1));
    }
}

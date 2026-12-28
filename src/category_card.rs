//! Independent always-on-desktop floating task card for a single `CategoryScope`.
//! Users can pop out multiple category cards simultaneously (e.g. `#工作` and `#生活`),
//! move/resize them independently, pick accent colors & write targets, and fold them
//! back into compact edge/floating category capsules at any time.

use crate::capsule_scheduler::{RectF, Target};
use crate::design::{Button, ButtonSize, Checkbox, Field, FieldSize, MenuItem, MenuLabel, MenuSeparator, Popover, color};
use crate::on_top::{self, DisplayArea};
use crate::reminder_service;
use crate::settings::tr;
use crate::sticky_content::{self, Host, StickyInput, Submit};
use crate::sticky_note;
use crate::sticky_store::{self, CapsuleId, CategoryScope, MAX_CARD_H, MAX_CARD_W, MIN_CARD_H, MIN_CARD_W};
use crate::ui::{TipExt, TitleBarExt};
use fdl_core::model::InlineReminder;
use fdl_core::tasks::{self, TaskForest, TaskKey, TaskQuery, TaskRow, TaskStatus};
use gpui::{prelude::FluentBuilder, *};
use std::{collections::HashSet, rc::Rc, sync::Arc, time::Duration};

enum CardUndo {
    Toggle {
        doc_id: String,
        block_ref: String,
        prev_done: bool,
        prev_rem: Option<InlineReminder>,
        advanced: bool,
    },
    Delete {
        doc_id: String,
        deleted: tasks::DeletedBlock,
    },
}

pub struct CategoryCardView {
    capsule_id: CapsuleId,
    scope: CategoryScope,
    focus: FocusHandle,
    menu: bool,
    pick_doc: bool,
    resize: Option<(Point<Pixels>, RectF)>,
    programmatic_until: Option<web_time::Instant>,
    save: Option<Task<()>>,
    input: Entity<StickyInput>,
    scroll: ListState,
    seen_rev: u64,
    today_only: bool,
    show_done: bool,
    collapsed: HashSet<TaskKey>,
    selected: HashSet<TaskKey>,
    anchor: Option<TaskKey>,
    subtask_parent: Option<(String, String, String)>,
    cached_forest: Rc<TaskForest>,
    cached_rows: Vec<TaskRow>,
    undo: Option<CardUndo>,
    undo_timer: Option<Task<()>>,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl CategoryCardView {
    pub fn new(
        capsule_id: CapsuleId,
        scope: CategoryScope,
        d: &DisplayArea,
        rect: RectF,
        on_top_flag: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        on_top::make_sticky_surface(window);
        on_top::set_bounds_on_display(window, d, rect, cx);
        on_top::set(window, on_top_flag);
        let focus = cx.focus_handle();
        if window.is_window_active() { focus.focus(window, cx); }

        let target = Target::Category(Arc::new(scope.clone()));
        let input = cx.new(|cx| StickyInput::new(
            target,
            Host::Desktop,
            focus.clone(),
            tr("添加待办，支持 18:00 / 明天 9:00…", "Add to-do, e.g. 18:00 / tomorrow 9:00…"),
            window,
            cx,
        ));
        let sub_submit = cx.subscribe(&input, |v, _, _: &Submit, cx| v.submit(cx));
        let sub_obs = cx.observe(&input, |_, _, cx| cx.notify());

        let cid = capsule_id.clone();
        let instance = window.window_handle().window_id();
        window.on_window_should_close(cx, move |_, cx| {
            let cid = cid.clone();
            cx.defer(move |cx| sticky_note::fold_category_card_instance(&cid, instance, cx));
            false
        });
        let bounds = cx.observe_window_bounds(window, move |v, window, cx| {
            if !sticky_note::is_category_card_instance(&v.capsule_id, window.window_handle().window_id(), cx) { return; }
            if v.programmatic_until.is_some_and(|t| web_time::Instant::now() < t) && !on_top::primary_mouse_down() { return; }
            v.capture_geometry(window, cx);
            v.save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(350)).await;
                let _ = this.update(cx, |v, cx| {
                    if sticky_note::is_category_card_instance(&v.capsule_id, instance, cx) { sticky_store::schedule_save(cx); }
                });
            }));
        });
        let activation = cx.observe_window_activation(window, |v, window, cx| {
            if window.is_window_active() && window.focused(cx).is_none() { v.focus.focus(window, cx); }
            else if !window.is_window_active() && v.menu { v.menu = false; v.pick_doc = false; cx.notify(); }
        });

        let mut view = Self {
            capsule_id,
            scope,
            focus,
            menu: false,
            pick_doc: false,
            resize: None,
            programmatic_until: Some(web_time::Instant::now() + Duration::from_millis(240)),
            save: None,
            input,
            scroll: ListState::new(0, ListAlignment::Top, px(96.)),
            seen_rev: u64::MAX,
            today_only: false,
            show_done: false,
            collapsed: HashSet::new(),
            selected: HashSet::new(),
            anchor: None,
            subtask_parent: None,
            cached_forest: Rc::default(),
            cached_rows: Vec::new(),
            undo: None,
            undo_timer: None,
            error: None,
            _subs: vec![sub_submit, sub_obs, bounds, activation],
        };
        view.rebuild_rows(cx);
        view
    }

    fn rebuild_rows(&mut self, cx: &App) {
        let (forest, rev) = sticky_content::forest(cx);
        let now_ms = crate::time::now_ms() as i64;
        let filtered_forest = if let Some(top) = self.scope.filter_top.as_deref() {
            let items: Vec<_> = reminder_service::all_items(cx).into_iter().filter(|it| it.top == top).collect();
            Rc::new(tasks::build_forest(&items))
        } else {
            forest
        };
        let status = if self.show_done {
            TaskStatus::Done
        } else if self.today_only {
            TaskStatus::Today
        } else {
            TaskStatus::Pending
        };
        let (rows, _) = tasks::project_tasks(
            &filtered_forest,
            &TaskQuery {
                category: Some(&self.scope.category),
                status,
                now_ms,
                include_overdue_today: true,
                todos_only: true,
            },
            &self.collapsed,
        );
        self.cached_forest = filtered_forest;
        self.cached_rows = rows;
        let visible_keys: HashSet<TaskKey> = self.cached_rows.iter()
            .map(|r| self.cached_forest.nodes[r.node].key.clone())
            .collect();
        crate::todos_view::prune_stale_selection(&mut self.selected, &mut self.anchor, &visible_keys);
        self.seen_rev = rev;
        self.scroll.reset(self.cached_rows.len());
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    fn handle_row_select(&mut self, key: TaskKey, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if modifiers.shift {
            let visible: Vec<(TaskKey, bool)> = self.cached_rows.iter()
                .map(|r| (self.cached_forest.nodes[r.node].key.clone(), r.context_only))
                .collect();
            let keys = crate::todos_view::range_select_keys(&visible, self.anchor.as_ref(), &key);
            for k in keys {
                self.selected.insert(k);
            }
            if self.anchor.is_none() {
                self.anchor = Some(key);
            }
        } else {
            if !self.selected.remove(&key) {
                self.selected.insert(key.clone());
            }
            self.anchor = Some(key);
        }
        cx.notify();
    }

    fn move_to_display(&mut self, target: DisplayArea, window: &mut Window, cx: &mut Context<Self>) {
        let cur = on_top::window_anchor_on_display(window, cx).map(|(_, r)| r);
        let w = cur.map_or(324., |r| r.w);
        let h = cur.map_or(380., |r| r.h);
        let area = Bounds::new(point(px(0.), px(0.)), size(px(target.area.width), px(target.area.height)));
        let raw_x = cur.map_or((target.area.width - w) / 2., |r| r.x);
        let raw_y = cur.map_or(64., |r| r.y);
        let [x, y, w, h] = sticky_store::clamp_card_bounds([raw_x, raw_y, w, h], area);
        let rect = RectF { x, y, w, h }.clamped(target.area);
        self.programmatic_until = Some(web_time::Instant::now() + Duration::from_millis(260));
        on_top::set_bounds_on_display(window, &target, rect, cx);
        let legacy = target.legacy_bounds(rect);
        let anchor = target.anchor(rect);
        let cid = self.capsule_id.clone();
        sticky_store::mutate_deferred(cx, |s| {
            if let Some(pin) = s.get_pinned_category_mut(&cid) { pin.set_placement(legacy, Some(anchor)); }
        });
    }

    pub fn capture_geometry(&mut self, window: &Window, cx: &mut App) {
        let Some((d, rect)) = on_top::window_anchor_on_display(window, cx) else { return };
        sticky_store::mutate_in_memory(cx, |s| {
            if let Some(pin) = s.get_pinned_category_mut(&self.capsule_id) {
                pin.set_placement(d.legacy_bounds(rect), Some(d.anchor(rect)));
            }
        });
    }

    pub fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.seen_rev = u64::MAX;
        cx.notify();
    }

    pub fn finish_geometry(&mut self, window: &Window, cx: &mut App) {
        self.save = None;
        self.capture_geometry(window, cx);
        sticky_store::flush_state(cx);
    }

    fn fold(&self, window: &Window, cx: &mut Context<Self>) {
        let cid = self.capsule_id.clone();
        let instance = window.window_handle().window_id();
        cx.defer(move |cx| sticky_note::fold_category_card_instance(&cid, instance, cx));
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).field.read(cx).text.clone();
        if raw.trim().is_empty() { return; }
        let input = self.input.clone();
        let this = cx.weak_entity();
        if let Some((doc_id, parent_ref, _)) = self.subtask_parent.clone() {
            cx.defer(move |cx| {
                let res = reminder_service::append_subtask(&doc_id, &parent_ref, raw.trim(), cx);
                if res.is_ok() { input.update(cx, |v, cx| v.succeeded(&raw, cx)); }
                let _ = this.update(cx, |v, cx| {
                    v.error = res.err().map(|e| crate::settings::diagnostic(&e.to_string()));
                    if v.error.is_none() { v.seen_rev = u64::MAX; }
                    cx.notify();
                });
            });
            return;
        }
        let scope = self.scope.clone();
        let pref = sticky_store::with_state(cx, |s| s.category_pref(&scope));
        cx.defer(move |cx| {
            let res = reminder_service::quick_add_category_todo(
                Some(&scope.category),
                pref.target_doc_id.as_deref(),
                pref.target_top.as_deref().or(scope.filter_top.as_deref()),
                &raw,
                true,
                cx,
            );
            if res.is_ok() { input.update(cx, |v, cx| v.succeeded(&raw, cx)); }
            let _ = this.update(cx, |v, cx| {
                v.error = res.err().map(|e| crate::settings::diagnostic(&e.to_string()));
                if v.error.is_none() { v.seen_rev = u64::MAX; }
                cx.notify();
            });
        });
    }

    fn toggle_todo(&mut self, doc_id: String, block_ref: String, done: bool, prev_rem: Option<InlineReminder>, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let result = reminder_service::toggle_todo(&doc_id, &block_ref, !done, cx);
            let _ = this.update(cx, |v, cx| {
                match result {
                    Ok(r) => {
                        v.error = None;
                        let advanced = r.advanced_reminder.is_some();
                        v.undo = Some(CardUndo::Toggle { doc_id, block_ref: r.new_ref, prev_done: done, prev_rem, advanced });
                        v.undo_timer = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(Duration::from_secs(6)).await;
                            let _ = this.update(cx, |v, cx| { v.undo = None; cx.notify(); });
                        }));
                    }
                    Err(e) => v.error = Some(crate::settings::diagnostic(&e.to_string())),
                }
                v.seen_rev = u64::MAX;
                cx.notify();
            });
        });
    }

    fn delete_todo(&mut self, doc_id: String, block_ref: String, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let result = reminder_service::delete_todo_with_origin(&doc_id, &block_ref, cx);
            let _ = this.update(cx, |v, cx| {
                match result {
                    Ok(deleted) => {
                        v.error = None;
                        v.undo = Some(CardUndo::Delete { doc_id, deleted });
                        v.undo_timer = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(Duration::from_secs(6)).await;
                            let _ = this.update(cx, |v, cx| { v.undo = None; cx.notify(); });
                        }));
                    }
                    Err(e) => v.error = Some(crate::settings::diagnostic(&e.to_string())),
                }
                v.seen_rev = u64::MAX;
                cx.notify();
            });
        });
    }

    fn run_undo(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.undo.take() else { return };
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let res = match undo {
                CardUndo::Toggle { doc_id, block_ref, prev_done, prev_rem, advanced } => {
                    if advanced {
                        reminder_service::set_item_reminder(&doc_id, &block_ref, prev_rem, cx).map(|_| ())
                    } else {
                        reminder_service::toggle_todo(&doc_id, &block_ref, prev_done, cx).map(|_| ())
                    }
                }
                CardUndo::Delete { doc_id, deleted } => {
                    reminder_service::restore_deleted_todo(&doc_id, deleted, cx).map(|_| ())
                }
            };
            let _ = this.update(cx, |v, cx| {
                v.error = res.err().map(|e| crate::settings::diagnostic(&e.to_string()));
                v.seen_rev = u64::MAX;
                cx.notify();
            });
        });
        cx.notify();
    }

    fn render_row(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let Some(row) = self.cached_rows.get(ix) else { return div().into_any_element() };
        let node = &self.cached_forest.nodes[row.node];
        let now_ms = crate::time::now_ms() as i64;
        let indent = (row.depth.min(3) as f32) * 14.;
        let doc_id = node.key.doc_id.clone();
        let block_ref = node.key.block_ref.clone();
        let done = node.done;
        let prev_rem = node.earliest_reminder;
        let active_tag = self.scope.category.tag_key();
        let display_text = tasks::strip_redundant_category_tag(&node.text, active_tag);
        let extra_tags: Vec<String> = node.effective_tags.iter()
            .filter(|t| active_tag != Some(t.as_str()))
            .take(3)
            .cloned()
            .collect();
        let has_children = row.total_children > 0;
        let is_collapsed = self.collapsed.contains(&node.key);
        let is_selected = self.selected.contains(&node.key);
        let toggle_key = node.key.clone();
        let chk_key = node.key.clone();
        let open_key = node.key.clone();
        let sub_doc = doc_id.clone();
        let sub_ref = block_ref.clone();
        let sub_lbl: String = display_text.chars().take(18).collect();
        let open_doc = doc_id.clone();
        let open_ref = block_ref.clone();
        let del_doc = doc_id.clone();
        let del_ref = block_ref.clone();
        let row_group = SharedString::from(format!("cat-card-row-{ix}"));

        let reminder = prev_rem.filter(|_| !done).map(|r| {
            sticky_note::compact_time_label(r.expire, r.whole_day, now_ms)
        });

        div()
            .id(("cat-card-row", ix))
            .group(row_group.clone())
            .ml(px(indent))
            .pl(px(if is_selected { 4. } else { 6. }))
            .pr(px(6.))
            .py(px(5.))
            .rounded(px(7.))
            .when(is_selected, |d| d.bg(color::muted()).border_l_2().border_color(color::primary()))
            .when(!is_selected, |d| d.hover(|s| s.bg(color::accent_hover())))
            .when(row.context_only, |d| d.opacity(0.62))
            .flex()
            .items_start()
            .gap(px(6.))
            .text_size(px(12.5))
            .child(if has_children {
                Button::ghost(("cat-card-exp", ix))
                    .sized(ButtonSize::Xs)
                    .label(if is_collapsed { "▸" } else { "▾" })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if !v.collapsed.remove(&toggle_key) {
                            v.collapsed.insert(toggle_key.clone());
                        }
                        v.rebuild_rows(cx);
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                div().w(px(16.)).flex_none().into_any_element()
            })
            .child(
                div().id(("cat-card-chk", ix)).pt(px(2.)).cursor_pointer().child(Checkbox::new(done))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |v, ev: &ClickEvent, window, cx| {
                        let m = ev.modifiers();
                        if m.control || m.platform || m.shift {
                            v.handle_row_select(chk_key.clone(), m, window, cx);
                        } else {
                            v.toggle_todo(doc_id.clone(), block_ref.clone(), done, prev_rem, cx);
                        }
                    })),
            )
            .child(
                div().id(("cat-card-open", ix)).flex_1().min_w_0().cursor_pointer()
                    .on_click(cx.listener(move |v, ev: &ClickEvent, window, cx| {
                        let m = ev.modifiers();
                        if m.control || m.platform || m.shift {
                            v.handle_row_select(open_key.clone(), m, window, cx);
                        } else {
                            let (d, r) = (open_doc.clone(), open_ref.clone());
                            cx.defer(move |cx| reminder_service::jump_to_item(d, r, cx));
                        }
                    }))
                    .child(div().when(done, |d| d.line_through()).text_color(if done { color::muted_foreground() } else { color::foreground() })
                        .child(if display_text.is_empty() { tr("（无内容）", "(Empty)").to_string() } else { display_text }))
                    .child(
                        div().flex().flex_wrap().items_center().gap(px(5.)).text_size(px(10.)).text_color(color::muted_foreground())
                            .child(div().truncate().child(node.doc_title.clone()))
                            .children(extra_tags.into_iter().map(|t| {
                                div().px(px(4.)).rounded(px(4.)).bg(color::muted()).child(format!("#{t}"))
                            })),
                    ),
            )
            .when(has_children, |d| {
                d.child(div().flex_none().px(px(5.)).py(px(1.)).rounded_full().bg(color::muted())
                    .text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(color::muted_foreground())
                    .child(format!("{}/{}", row.done_children, row.total_children)))
            })
            .children(reminder.map(|(label, overdue)| {
                div().flex_none().text_size(px(11.))
                    .text_color(if overdue { color::destructive() } else { color::muted_foreground() })
                    .child(label)
            }))
            .child(
                div().flex_none().flex().items_center().gap(px(1.))
                    .child(
                        Button::ghost(("cat-card-addsub", ix))
                            .sized(ButtonSize::Xs)
                            .icon("plus")
                            .opacity(0.)
                            .group_hover(row_group.clone(), |s| s.opacity(1.))
                            .tip(tr("添加子任务", "Add subtask"), None)
                            .on_click(cx.listener(move |v, _, window, cx| {
                                v.subtask_parent = Some((sub_doc.clone(), sub_ref.clone(), sub_lbl.clone()));
                                let fh = v.input.read(cx).field.read(cx).focus_handle(cx);
                                window.focus(&fh, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::ghost(("cat-card-del", ix))
                            .sized(ButtonSize::Xs)
                            .icon("bin")
                            .opacity(0.)
                            .group_hover(row_group, |s| s.opacity(1.))
                            .tip(tr("删除待办", "Delete task"), None)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.delete_todo(del_doc.clone(), del_ref.clone(), cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for CategoryCardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, rev) = sticky_content::forest(cx);
        if self.seen_rev != rev {
            self.rebuild_rows(cx);
        }
        let now_ms = crate::time::now_ms() as i64;
        let summary = sticky_content::category_summary(&self.scope, now_ms, cx);
        let (opacity, top) = sticky_store::with_state(cx, |s| {
            s.get_pinned_category(&self.capsule_id).map_or((94, true), |p| (p.opacity, p.on_top))
        });
        let pref = sticky_store::with_state(cx, |s| s.category_pref(&self.scope));
        let (accent, _) = sticky_note::category_accent(&self.scope, crate::theme::dark(), cx);
        let (surface_bg, surface_rim) = sticky_note::surface_chrome(opacity);

        let more = self.menu.then(|| {
            if self.pick_doc {
                let members = sticky_store::library_members(cx);
                let pref_key = self.scope.pref_key();
                let mut m = Popover::new("cat-card-doc-pick").menu().fit((f32::from(window.viewport_size().height) - 42.).max(0.))
                    .absolute().top(px(36.)).right(px(6.)).w(px(220.))
                    .child(MenuLabel::new(tr("快捷写入目标文档", "Quick-add target")))
                    .child(MenuItem::new("cat-doc-default").label(tr("默认待办收件箱", "Default Inbox"))
                        .checked(pref.target_doc_id.is_none())
                        .on_click(cx.listener({
                            let pk = pref_key.clone();
                            move |v, _, _, cx| {
                                sticky_note::set_category_write_target(&pk, None, None, cx);
                                v.pick_doc = false;
                                v.menu = false;
                                cx.notify();
                            }
                        })));
                for (ix, (did, title)) in members.into_iter().enumerate() {
                    let pk = pref_key.clone();
                    let cur = pref.target_doc_id.as_deref() == Some(did.as_str());
                    m = m.child(MenuItem::new(("cat-doc-opt", ix))
                        .label(fdl_core::model::display_title(&title))
                        .checked(cur)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            let top_key = cx.try_global::<crate::shared_store::SharedStore>().and_then(|s| s.top_of(&did));
                            sticky_note::set_category_write_target(&pk, top_key, Some(did.clone()), cx);
                            v.pick_doc = false;
                            v.menu = false;
                            cx.notify();
                        })));
                }
                return m;
            }
            let displays = on_top::list_displays(cx);
            let current_display = on_top::window_anchor_on_display(window, cx).map(|(d, _)| d.id());
            let pref_key = self.scope.pref_key();
            let mut menu = Popover::new("cat-card-menu").menu().fit((f32::from(window.viewport_size().height) - 42.).max(0.))
                .absolute().top(px(36.)).right(px(6.)).w(px(224.))
                .child(MenuItem::new("cat-card-on-top").label(tr("窗口置顶", "Always on top")).checked(top)
                    .on_click(cx.listener(move |v, _, window, cx| {
                        sticky_store::mutate_deferred(cx, |s| if let Some(p) = s.get_pinned_category_mut(&v.capsule_id) { p.on_top = !top; });
                        on_top::set(window, !top);
                        v.menu = false;
                        cx.notify();
                    })));
            for value in [65_u8, 80, 90, 100] {
                menu = menu.child(MenuItem::new(("cat-card-op", value as usize)).label(format!("{value}%")).checked(opacity == value)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        sticky_store::mutate_deferred(cx, |s| if let Some(p) = s.get_pinned_category_mut(&v.capsule_id) { p.opacity = value; });
                        v.menu = false;
                        cx.notify();
                    })));
            }
            menu = menu.child(MenuSeparator::new()).child(MenuLabel::new(tr("分类颜色", "Category color")));
            for (cix, cname) in [(0usize, tr("琥珀", "Amber")), (1, tr("青灰", "Slate")), (2, tr("暖金", "Gold")), (3, tr("翡翠", "Emerald")), (4, tr("玫瑰", "Rose")), (5, tr("紫罗兰", "Violet"))] {
                let pk = pref_key.clone();
                menu = menu.child(MenuItem::new(("cat-col", cix)).label(cname).checked(pref.color_index == Some(cix))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        sticky_note::set_category_color(&pk, Some(cix), cx);
                        v.menu = false;
                        cx.notify();
                    })));
            }
            menu = menu.child(MenuSeparator::new())
                .child(MenuItem::new("cat-card-target").label(tr("快捷写入目标…", "Quick-add target…"))
                    .on_click(cx.listener(|v, _, _, cx| { v.pick_doc = true; cx.notify(); })));
            if displays.len() > 1 {
                menu = menu.child(MenuSeparator::new()).child(MenuLabel::new(tr("移动到屏幕", "Move to Display")));
                for (ix, d) in displays.into_iter().enumerate() {
                    let id = d.id;
                    menu = menu.child(MenuItem::new(("cat-card-disp", ix)).label(d.label).checked(current_display == Some(id))
                        .on_click(cx.listener(move |v, _, window, cx| {
                            v.menu = false;
                            if let Some(target) = on_top::display_by_id(id, cx) {
                                v.move_to_display(target, window, cx);
                            }
                            cx.notify();
                        })));
                }
            }
            let scope_open = self.scope.clone();
            let cid_close = self.capsule_id.clone();
            menu.child(MenuSeparator::new())
                .child(MenuItem::new("cat-card-open-todos").label(tr("在待办页查看", "Open in Todos"))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.menu = false;
                        let cat = scope_open.category.clone();
                        cx.defer(move |cx| sticky_note::open_todos_for_category(cat, cx));
                    })))
                .child(MenuItem::new("cat-card-fold").label(tr("折叠为独立胶囊", "Fold into capsule"))
                    .on_click(cx.listener(|v, _, w, cx| v.fold(w, cx))))
                .child(MenuItem::new("cat-card-unpin").label(tr("关闭桌面卡片", "Close desktop card"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let cid = cid_close.clone();
                        cx.defer(move |cx| sticky_note::close_category_card(&cid, cx));
                    })))
        });

        let drag_title = div().h_full().flex_1().min_w_0().flex().items_center().gap(px(7.)).pl(px(6.))
            .child(div().flex_none().flex().flex_col().gap(px(2.5))
                .child(div().w(px(3.5)).h(px(6.)).rounded_full().bg(accent))
                .child(div().w(px(3.5)).h(px(6.)).rounded_full().bg(accent)))
            .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(self.scope.pill_title()))
            .child(div().flex_none().px(px(6.)).py(px(1.)).rounded_full().bg(color::muted())
                .text_size(px(10.5)).font_weight(FontWeight::MEDIUM).text_color(color::muted_foreground())
                .child(summary.pending.to_string()));
        let drag_title = if cfg!(target_os = "windows") {
            drag_title.title_bar()
        } else {
            drag_title.on_mouse_down(MouseButton::Left, |ev, w, _| { if ev.click_count == 1 { w.start_window_move(); } })
        };

        let field = self.input.read(cx).field.clone();
        let focused = field.read(cx).is_focused(window);
        let row_count = self.cached_rows.len();
        let target_label = pref.target_doc_id.as_deref()
            .and_then(|did| sticky_content::card(did, cx).map(|c| c.title.clone()).or_else(|| {
                cx.try_global::<crate::shared_store::SharedStore>()
                    .and_then(|s| s.listed_rows().into_iter().find(|e| e.id == did).map(|e| fdl_core::model::display_title(&e.title)))
            }))
            .unwrap_or_else(|| tr("收件箱", "Inbox").to_string());
        let scope_bar = if !self.selected.is_empty() {
            let sel_n = self.selected.len();
            let selected_todo_pairs: Vec<(String, String)> = self.cached_rows.iter()
                .filter_map(|r| {
                    let node = &self.cached_forest.nodes[r.node];
                    (node.is_todo && self.selected.contains(&node.key))
                        .then(|| (node.key.doc_id.clone(), node.key.block_ref.clone()))
                })
                .collect();
            let selected_all_pairs: Vec<(String, String)> = self.cached_rows.iter()
                .filter_map(|r| {
                    let node = &self.cached_forest.nodes[r.node];
                    self.selected.contains(&node.key)
                        .then(|| (node.key.doc_id.clone(), node.key.block_ref.clone()))
                })
                .collect();
            let target_done = !self.show_done;
            let this_tog = cx.weak_entity();
            let this_del = cx.weak_entity();
            div()
                .h(px(30.))
                .px(px(8.))
                .bg(color::muted())
                .border_b_1()
                .border_color(color::border())
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.))
                .child(
                    div().text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(color::foreground())
                        .child(crate::localized_format!("已选 {sel_n}", "{sel_n} selected")),
                )
                .child(
                    div().flex().items_center().gap(px(3.))
                        .child(
                            Button::ghost("cat-card-batch-toggle")
                                .sized(ButtonSize::Xs)
                                .icon(if target_done { "check" } else { "restore" })
                                .label(if target_done { tr("完成", "Done") } else { tr("恢复", "Reopen") })
                                .disabled(selected_todo_pairs.is_empty())
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    let pairs = selected_todo_pairs.clone();
                                    let this = this_tog.clone();
                                    v.clear_selection();
                                    cx.notify();
                                    cx.defer(move |cx| {
                                        reminder_service::batch_toggle_todos_with_feedback(pairs, target_done, true, cx);
                                        let _ = this.update(cx, |v, cx| { v.seen_rev = u64::MAX; cx.notify(); });
                                    });
                                })),
                        )
                        .child(
                            Button::destructive("cat-card-batch-del")
                                .sized(ButtonSize::Xs)
                                .icon("bin")
                                .label(tr("删除", "Delete"))
                                .disabled(selected_all_pairs.is_empty())
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    let pairs = selected_all_pairs.clone();
                                    let this = this_del.clone();
                                    v.clear_selection();
                                    cx.notify();
                                    cx.defer(move |cx| {
                                        reminder_service::batch_delete_todos_with_feedback(pairs, true, cx);
                                        let _ = this.update(cx, |v, cx| { v.seen_rev = u64::MAX; cx.notify(); });
                                    });
                                })),
                        )
                        .child(
                            Button::ghost("cat-card-batch-clear")
                                .sized(ButtonSize::Xs)
                                .icon("x")
                                .tip(tr("取消选择", "Clear selection"), None)
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.clear_selection();
                                    cx.notify();
                                })),
                        ),
                )
        } else {
            div()
                .h(px(30.))
                .px(px(8.))
                .bg(color::muted_half())
                .border_b_1()
                .border_color(color::border())
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.))
                .child(
                    div().flex().items_center().gap(px(2.))
                        .child(
                            Button::ghost("cat-card-tab-all")
                                .sized(ButtonSize::Xs)
                                .selected(!self.show_done && !self.today_only)
                                .label(format!("{} {}", tr("全部", "All"), summary.pending))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.show_done = false;
                                    v.today_only = false;
                                    v.clear_selection();
                                    v.rebuild_rows(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::ghost("cat-card-tab-today")
                                .sized(ButtonSize::Xs)
                                .selected(!self.show_done && self.today_only)
                                .label(format!("{} {}", tr("今日", "Today"), summary.today))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.show_done = false;
                                    v.today_only = true;
                                    v.clear_selection();
                                    v.rebuild_rows(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::ghost("cat-card-tab-done")
                                .sized(ButtonSize::Xs)
                                .selected(self.show_done)
                                .label(format!("{} {}", tr("已完成", "Done"), summary.completed))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.show_done = true;
                                    v.today_only = false;
                                    v.clear_selection();
                                    v.rebuild_rows(cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    Button::ghost("cat-card-target-chip")
                        .sized(ButtonSize::Xs)
                        .label(format!("→ {target_label}"))
                        .tip(tr("点击更改快捷写入目标文档", "Change quick-add target document"), None)
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.menu = true;
                            v.pick_doc = true;
                            cx.notify();
                        })),
                )
        };
        let body = if row_count == 0 {
            div().flex_1().p(px(16.)).flex().items_center().justify_center().text_size(px(12.)).text_color(color::muted_foreground())
                .child(if self.show_done {
                    tr("暂无已完成待办", "No completed tasks")
                } else if self.today_only {
                    tr("今日无到期或逾期任务", "Nothing due today")
                } else {
                    tr("当前分类暂无待办，可在上方快速添加", "No pending tasks — add one above")
                })
                .into_any_element()
        } else {
            list(self.scroll.clone(), cx.processor(|v, ix, _, cx| v.render_row(ix, cx)))
                .flex_1().min_h_0().px(px(6.)).into_any_element()
        };

        let scope_todos = self.scope.clone();
        div().size_full().flex().flex_col().overflow_hidden().rounded(px(14.)).border_1().border_color(surface_rim)
            .font_family(crate::theme::ui_family()).text_color(color::foreground()).bg(surface_bg)
            .track_focus(&self.focus).key_context("StickyCard")
            .on_action(cx.listener(|v, _: &crate::app::CloseWindow, window, cx| v.fold(window, cx)))
            .id("category-desktop-card")
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if v.pick_doc { v.pick_doc = false; cx.notify(); }
                    else if v.menu { v.menu = false; cx.notify(); }
                    else if v.subtask_parent.is_some() { v.subtask_parent = None; cx.notify(); }
                    else if !v.selected.is_empty() { v.clear_selection(); cx.notify(); }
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
                .on_mouse_down(MouseButton::Right, cx.listener(|v, _, _, cx| { v.menu = !v.menu; v.pick_doc = false; cx.notify(); cx.stop_propagation(); }))
                .child(drag_title)
                .child(Button::ghost("cat-card-more").sized(ButtonSize::Xs).icon("ellipsis")
                    .on_click(cx.listener(|v, _, _, cx| { v.menu = !v.menu; v.pick_doc = false; cx.notify(); })))
                .child(Button::ghost("cat-card-fold-btn").sized(ButtonSize::Xs).icon("minimize")
                    .tip(tr("折叠为独立胶囊", "Fold into capsule"), None)
                    .on_click(cx.listener(|v, _, w, cx| v.fold(w, cx))))
                .child(Button::ghost("cat-card-close-btn").sized(ButtonSize::Xs).icon("x")
                    .tip(tr("关闭桌面卡片", "Close card"), None)
                    .on_click(cx.listener(|v, _, _, cx| {
                        let cid = v.capsule_id.clone();
                        cx.defer(move |cx| sticky_note::close_category_card(&cid, cx));
                    }))))
            .child(scope_bar)
            .children(self.subtask_parent.as_ref().map(|(_, _, lbl)| {
                div().px(px(10.)).pt(px(5.)).flex().items_center().justify_between().gap(px(6.))
                    .text_size(px(11.)).text_color(color::primary())
                    .child(div().truncate().child(format!("↳ {}：{lbl}", tr("添加子任务", "Subtask"))))
                    .child(Button::ghost("cat-card-sub-cancel").sized(ButtonSize::Xs).icon("x")
                        .on_click(cx.listener(|v, _, _, cx| { v.subtask_parent = None; cx.notify(); })))
            }))
            .child(div().px(px(8.)).py(px(6.)).flex_none().child(
                Field::new("cat-card-input").sized(FieldSize::Sm).focused(focused)
                    .child(div().flex_1().min_w_0().child(field))
                    .when(self.subtask_parent.is_none() && self.scope.category.tag_key().is_some(), |d| {
                        d.child(div().flex_none().px(px(5.)).py(px(1.)).rounded(px(4.)).bg(color::muted())
                            .text_size(px(10.5)).text_color(color::muted_foreground()).child(self.scope.pill_title()))
                    })
                    .child(Button::primary("cat-card-add").sized(ButtonSize::Xs).label(tr("添加", "Add"))
                        .on_click(cx.listener(|v, _, _, cx| v.submit(cx)))),
            ))
            .child(body)
            .children(self.error.as_ref().map(|e| {
                div().px(px(10.)).pb(px(4.)).text_size(px(11.)).text_color(color::destructive()).child(e.clone())
            }))
            .child(div().h(px(32.)).px(px(10.)).border_t_1().border_color(color::border()).flex_none()
                .flex().items_center().justify_between().gap(px(6.))
                .child(Button::ghost("cat-card-done-toggle").sized(ButtonSize::Xs).selected(self.show_done)
                    .label(format!("{} · {}", tr("已完成", "Completed"), summary.completed))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.show_done = !v.show_done;
                        v.clear_selection();
                        v.rebuild_rows(cx);
                        cx.notify();
                    })))
                .child(div().flex().items_center().gap(px(4.))
                    .when(self.undo.is_some(), |d| {
                        d.child(Button::secondary("cat-card-undo").sized(ButtonSize::Xs).label(tr("撤销", "Undo"))
                            .on_click(cx.listener(|v, _, _, cx| v.run_undo(cx))))
                    })
                    .child(Button::ghost("cat-card-view-all").sized(ButtonSize::Xs).label(tr("待办页", "Todos"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let cat = scope_todos.category.clone();
                            cx.defer(move |cx| sticky_note::open_todos_for_category(cat, cx));
                        })))
                    .child(div().id("cat-card-resize").w(px(14.)).h(px(14.)).cursor(CursorStyle::ResizeUpLeftDownRight)
                        .flex().items_end().justify_end().text_size(px(10.)).text_color(color::muted_foreground()).child("◢")
                        .on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, window, cx| {
                            if let Some((_, rect)) = on_top::window_anchor_on_display(window, cx) {
                                v.resize = Some((ev.position, rect));
                            }
                            cx.stop_propagation();
                        })))))
            .children(more)
    }
}

use crate::capsule_scheduler::{
    self as scheduler, DockSide, Event, PreviewSide, RectF, Target, ENTER_MS, PREVIEW_CARD_H,
    PREVIEW_CARD_W, RETRACT_MS,
};
use crate::design::{
    Button, ButtonSize, Checkbox, Field, FieldSize, MenuItem, MenuLabel, MenuSeparator, Popover,
    color, shadow,
};
use crate::on_top::{self, DisplayArea};
use crate::reminder_service;
use crate::settings::{self, tr};
use crate::sticky_content::{self, Host, StickyInput, StickyNoteBody, Submit};
use crate::sticky_note;
use crate::sticky_store::{self, CategoryScope, MASTER_CAPSULE_ID, StickyDisplayMode};
use crate::ui::TipExt;
use fdl_core::model::InlineReminder;
use fdl_core::tasks::{self, TaskCategory, TaskForest, TaskKey, TaskQuery, TaskRow, TaskStatus};
use gpui::{prelude::FluentBuilder, *};
use std::{collections::{HashMap, HashSet}, rc::Rc, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MasterTab { Todos, Stickies, QuickNote }

#[derive(Default)]
struct TaskPreviewState {
    today_only: bool,
    show_done: bool,
    collapsed: HashSet<TaskKey>,
    subtask_parent: Option<(String, String, String)>,
}

enum PickerMode {
    Sticky(Entity<crate::input::TextField>, Vec<(String, String)>),
    Category(Entity<crate::input::TextField>),
    WriteTarget(String),
}

struct PhaseAnim {
    started: web_time::Instant,
    from: f32,
    to: f32,
    duration_ms: u64,
    retract_ticket: Option<u64>,
}

pub struct CapsulePreviewView {
    capsule_id: String,
    target: Target,
    held: bool,
    opacity: u8,
    side: PreviewSide,
    phase: f32,
    anim: Option<PhaseAnim>,
    menu: bool,
    pick: Option<PickerMode>,
    focus: FocusHandle,
    body: Option<Entity<StickyNoteBody>>,
    body_id: Option<String>,
    task_input: Entity<StickyInput>,
    task_input_target: Target,
    default_input: Entity<StickyInput>,
    list: ListState,
    stickies_list: ListState,
    stickies_cache: Vec<(String, String)>,
    task_states: HashMap<Target, TaskPreviewState>,
    cached_forest: Rc<TaskForest>,
    cached_rows: Vec<TaskRow>,
    seen_forest_rev: u64,
    seen_list_target: Option<(Target, bool, bool)>,
    master_tab: MasterTab,
    error: Option<String>,
    undo: Option<(Target, String, String, bool, Option<InlineReminder>, bool)>,
    undo_timer: Option<Task<()>>,
    requested: (DisplayId, RectF),
}

fn reduce_motion() -> bool { crate::phone::system().reduce_motion }

impl CapsulePreviewView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        capsule_id: String,
        target: Target,
        held: bool,
        opacity: u8,
        on_top_flag: bool,
        side: PreviewSide,
        display: &DisplayArea,
        rect: RectF,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        on_top::make_sticky_surface(window);
        on_top::set_bounds_on_display(window, display, rect, cx);
        on_top::set(window, on_top_flag);
        let instance = window.window_handle().window_id();
        window.on_window_should_close(cx, move |_, cx| {
            cx.defer(move |cx| sticky_note::preview_event(instance, Event::EscapePressed, cx));
            false
        });
        let focus = cx.focus_handle();
        let initial_input_target = match &target {
            Target::Category(_) => target.clone(),
            _ => Target::Master,
        };
        let task_input = Self::make_task_input(&initial_input_target, focus.clone(), window, cx);
        let default_input = cx.new(|cx| StickyInput::new(Target::Master, Host::PreviewDefault, focus.clone(),
            tr("随手记一行到默认便签…", "Jot a line to default sticky…"), window, cx));
        cx.subscribe(&task_input, |v, _, _: &Submit, cx| v.submit(false, cx)).detach();
        cx.subscribe(&default_input, |v, _, _: &Submit, cx| v.submit(true, cx)).detach();
        cx.observe_window_activation(window, move |v, window, cx| {
            if !window.is_window_active() {
                if v.menu { v.menu = false; v.pick = None; cx.notify(); }
                cx.defer(move |cx| sticky_note::preview_event(instance, Event::PreviewBlurred { instance: instance.as_u64() }, cx));
            }
        }).detach();
        let master_tab = match settings::prefs().sticky_mode.as_str() {
            "note" => MasterTab::QuickNote,
            "stickies" => MasterTab::Stickies,
            _ => MasterTab::Todos,
        };
        let mut view = Self {
            capsule_id,
            target,
            held,
            opacity,
            side,
            phase: if reduce_motion() { 1. } else { 0. },
            anim: None,
            menu: false,
            pick: None,
            focus,
            body: None,
            body_id: None,
            task_input,
            task_input_target: initial_input_target,
            default_input,
            list: ListState::new(0, ListAlignment::Top, px(96.)),
            stickies_list: ListState::new(0, ListAlignment::Top, px(96.)),
            stickies_cache: Vec::new(),
            task_states: HashMap::new(),
            cached_forest: Rc::default(),
            cached_rows: Vec::new(),
            seen_forest_rev: u64::MAX,
            seen_list_target: None,
            master_tab,
            error: None,
            undo: None,
            undo_timer: None,
            requested: (display.id(), rect),
        };
        view.prepare_body(window, cx);
        view.start_phase_anim(1., ENTER_MS, None, window, cx);
        view
    }

    fn make_task_input(target: &Target, focus: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Entity<StickyInput> {
        let ph = match target {
            Target::Category(_) => tr("添加待办，支持 18:00 / 明天 9:00…", "Add to-do, e.g. 18:00 / tomorrow 9:00…"),
            _ => tr("添加待办，如 17:30 合并补丁…", "Add to-do, e.g. 17:30 merge patch…"),
        };
        cx.new(|cx| StickyInput::new(target.clone(), Host::Preview, focus, ph, window, cx))
    }

    fn ensure_task_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let want = match &self.target {
            Target::Category(_) => self.target.clone(),
            _ => Target::Master,
        };
        if self.task_input_target == want { return; }
        self.task_input_target = want.clone();
        self.task_input = Self::make_task_input(&want, self.focus.clone(), window, cx);
        cx.subscribe(&self.task_input, |v, _, _: &Submit, cx| v.submit(false, cx)).detach();
    }

    fn prepare_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_task_input(window, cx);
        let doc = match &self.target {
            Target::Note(id) => Some(id.to_string()),
            Target::Master if self.master_tab == MasterTab::QuickNote => sticky_store::default_sticky_id(cx),
            Target::Master | Target::Category(_) => None,
        };
        if self.body_id == doc { return; }
        self.body_id = doc.clone();
        let focus = self.focus.clone();
        self.body = doc.map(|id| {
            sticky_content::ensure(&id, cx);
            cx.new(|cx| StickyNoteBody::for_host(id, Host::Preview, focus, window, cx))
        });
    }

    fn rebuild_task_rows(&mut self, cx: &App) {
        let (forest, rev) = sticky_content::forest(cx);
        let now_ms = crate::time::now_ms() as i64;
        let state = self.task_states.entry(self.target.clone()).or_default();
        let show_done = state.show_done;
        let today_only = state.today_only;
        let (cat, filtered_forest) = match &self.target {
            Target::Category(scope) => {
                let f = if let Some(top) = scope.filter_top.as_deref() {
                    let items: Vec<_> = reminder_service::all_items(cx).into_iter().filter(|it| it.top == top).collect();
                    Rc::new(tasks::build_forest(&items))
                } else {
                    forest
                };
                (Some(scope.category.clone()), f)
            }
            _ => (None, forest),
        };
        let todos_only = matches!(self.target, Target::Category(_));
        let status = if show_done {
            TaskStatus::Done
        } else if today_only {
            TaskStatus::Today
        } else {
            TaskStatus::Pending
        };
        let (rows, _) = tasks::project_tasks(
            &filtered_forest,
            &TaskQuery {
                category: cat.as_ref(),
                status,
                now_ms,
                include_overdue_today: true,
                todos_only,
            },
            &state.collapsed,
        );
        self.cached_forest = filtered_forest;
        self.cached_rows = rows;
        self.seen_forest_rev = rev;
        self.seen_list_target = Some((self.target.clone(), show_done, today_only));
        self.list.reset(self.cached_rows.len());
    }

    fn start_phase_anim(&mut self, to: f32, duration_ms: u64, retract_ticket: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if reduce_motion() && retract_ticket.is_none() {
            self.phase = to;
            self.anim = None;
            cx.notify();
            return;
        }
        let duration_ms = if reduce_motion() { 80 } else { duration_ms.max(24) };
        self.anim = Some(PhaseAnim {
            started: web_time::Instant::now(),
            from: self.phase,
            to,
            duration_ms,
            retract_ticket,
        });
        self.schedule_anim_frame(window, cx);
    }

    fn schedule_anim_frame(&self, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = entity.update(cx, |v, cx| {
                let Some(anim) = &v.anim else { return };
                let raw_t = (anim.started.elapsed().as_secs_f32() * 1000. / anim.duration_ms as f32).clamp(0., 1.);
                let eased = if reduce_motion() {
                    raw_t
                } else if anim.to > anim.from {
                    scheduler::ease_out_cubic(raw_t)
                } else {
                    scheduler::ease_in_cubic(raw_t)
                };
                v.phase = (anim.from + (anim.to - anim.from) * eased).clamp(0., 1.);
                if raw_t >= 1. {
                    let ticket = anim.retract_ticket;
                    v.phase = anim.to;
                    v.anim = None;
                    if let Some(ticket) = ticket {
                        let instance = window.window_handle().window_id();
                        cx.defer(move |cx| sticky_note::preview_event(instance, Event::RetractFinished { ticket }, cx));
                    }
                } else {
                    v.schedule_anim_frame(window, cx);
                }
                cx.notify();
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn retarget(
        &mut self,
        capsule_id: String,
        target: Target,
        held: bool,
        opacity: u8,
        side: PreviewSide,
        animate_in: bool,
        display: &DisplayArea,
        rect: RectF,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let switched = self.target != target || self.capsule_id != capsule_id;
        let was_closing = self.anim.as_ref().is_some_and(|a| a.retract_ticket.is_some());
        self.capsule_id = capsule_id;
        self.opacity = opacity;
        self.side = side;
        if switched {
            self.target = target;
            self.menu = false;
            self.pick = None;
            self.error = None;
            self.prepare_body(window, cx);
        }
        self.invalidate(held, window, cx);
        if animate_in {
            if !was_closing && self.phase >= 0.99 { self.phase = 0.; }
            let dur = ((1. - self.phase) * ENTER_MS as f32).max(45.) as u64;
            self.start_phase_anim(1., dur, None, window, cx);
        } else if switched {
            self.phase = 0.65;
            self.start_phase_anim(1., 90, None, window, cx);
        } else if self.phase < 0.99 {
            let dur = ((1. - self.phase) * ENTER_MS as f32).max(40.) as u64;
            self.start_phase_anim(1., dur, None, window, cx);
        }
        let moved = self.requested.0 != display.id() || !self.requested.1.near(rect);
        self.requested = (display.id(), rect);
        if animate_in || moved {
            on_top::position_on_display(window, display, rect, true, cx);
        } else {
            on_top::set_window_visible(window, true);
        }
    }

    pub fn begin_retract(&mut self, ticket: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = false;
        self.pick = None;
        let dur = (self.phase * RETRACT_MS as f32).max(35.) as u64;
        self.start_phase_anim(0., dur, Some(ticket), window, cx);
    }

    pub fn on_hidden(&mut self) {
        self.anim = None;
        self.phase = 0.;
        self.menu = false;
        self.pick = None;
    }

    pub fn invalidate(&mut self, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_body(window, cx);
        if let Some(PickerMode::Sticky(_, candidates)) = &mut self.pick {
            *candidates = sticky_store::library_members(cx);
        }
        if let Some(rec) = sticky_note::capsule_record(&self.capsule_id, cx) {
            self.opacity = rec.opacity;
        }
        self.held = held;
        self.seen_forest_rev = u64::MAX;
        if let Some(body) = &self.body { body.update(cx, |_, cx| cx.notify()); }
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) { self.focus.focus(window, cx); }

    pub fn open_menu(&mut self, cx: &mut Context<Self>) { self.set_menu(true, cx); }

    fn set_menu(&mut self, open: bool, cx: &mut Context<Self>) {
        self.menu = open;
        if !open { self.pick = None; }
        cx.defer(move |cx| sticky_note::dispatch(Event::MenuOpenChanged(open), cx));
        cx.notify();
    }

    fn emit(cx: &mut Context<Self>, window: &Window, event: Event) {
        let id = window.window_handle().window_id();
        cx.defer(move |cx| sticky_note::preview_event(id, event, cx));
    }

    fn set_tab(&mut self, tab: MasterTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.master_tab == tab { return; }
        self.master_tab = tab;
        let mut p = settings::prefs();
        p.sticky_mode = match tab {
            MasterTab::Todos => "todos",
            MasterTab::Stickies => "stickies",
            MasterTab::QuickNote => "note",
        }.into();
        settings::save_deferred(p, cx);
        self.focus(window, cx);
        self.prepare_body(window, cx);
        cx.notify();
    }

    fn submit(&mut self, note: bool, cx: &mut Context<Self>) {
        let input = if note { self.default_input.clone() } else { self.task_input.clone() };
        let raw = input.read(cx).field.read(cx).text.clone();
        if raw.trim().is_empty() { return; }
        let this = cx.weak_entity();
        if note {
            cx.defer(move |cx| {
                let result = sticky_note::append_sticky_line(&raw, cx);
                if result.is_ok() { input.update(cx, |v, cx| v.succeeded(&raw, cx)); }
                let _ = this.update(cx, |v, cx| {
                    v.error = result.err().map(|e| settings::diagnostic(&e.to_string()));
                    cx.notify();
                });
            });
            return;
        }
        let target_snap = self.target.clone();
        let sub_parent = self.task_states.get(&target_snap).and_then(|s| s.subtask_parent.clone());
        if let Some((doc_id, parent_ref, _)) = sub_parent {
            cx.defer(move |cx| {
                let result = reminder_service::append_subtask(&doc_id, &parent_ref, raw.trim(), cx).map(|_| ());
                if result.is_ok() { input.update(cx, |v, cx| v.succeeded(&raw, cx)); }
                let _ = this.update(cx, |v, cx| {
                    v.error = result.err().map(|e| settings::diagnostic(&e.to_string()));
                    if v.error.is_none() { v.seen_forest_rev = u64::MAX; }
                    cx.notify();
                });
            });
            return;
        }
        let cat_scope = match &target_snap {
            Target::Category(scope) => Some((**scope).clone()),
            _ => None,
        };
        let pref = cat_scope.as_ref().map(|s| sticky_store::with_state(cx, |st| st.category_pref(s)));
        cx.defer(move |cx| {
            let result = if let Some(scope) = cat_scope {
                let pref = pref.unwrap_or_default();
                reminder_service::quick_add_category_todo(
                    Some(&scope.category),
                    pref.target_doc_id.as_deref(),
                    pref.target_top.as_deref().or(scope.filter_top.as_deref()),
                    &raw,
                    true,
                    cx,
                ).map(|_| ())
            } else {
                reminder_service::quick_add_todo(&raw, cx).map(|_| ())
            };
            if result.is_ok() { input.update(cx, |v, cx| v.succeeded(&raw, cx)); }
            let _ = this.update(cx, |v, cx| {
                v.error = result.err().map(|e| settings::diagnostic(&e.to_string()));
                if v.error.is_none() { v.seen_forest_rev = u64::MAX; }
                cx.notify();
            });
        });
    }

    fn toggle_todo(&mut self, id: String, block: String, done: bool, prev_rem: Option<InlineReminder>, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let owner_target = self.target.clone();
        cx.defer(move |cx| {
            let result = reminder_service::toggle_todo(&id, &block, !done, cx);
            let _ = this.update(cx, |v, cx| {
                match result {
                    Ok(r) => {
                        v.error = None;
                        let advanced = r.advanced_reminder.is_some();
                        v.undo = Some((owner_target, id, r.new_ref, done, prev_rem, advanced));
                        v.undo_timer = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(Duration::from_secs(6)).await;
                            let _ = this.update(cx, |v, cx| { v.undo = None; cx.notify(); });
                        }));
                    }
                    Err(e) => v.error = Some(settings::diagnostic(&e.to_string())),
                }
                v.seen_forest_rev = u64::MAX;
                cx.notify();
            });
        });
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let Some((owner, id, block, done, prev_rem, advanced)) = self.undo.take() else { return };
        if owner != self.target { return; }
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let result = if advanced {
                reminder_service::set_item_reminder(&id, &block, prev_rem, cx).map(|_| ())
            } else {
                reminder_service::toggle_todo(&id, &block, done, cx).map(|_| ())
            };
            let _ = this.update(cx, |v, cx| {
                v.error = result.err().map(|e| settings::diagnostic(&e.to_string()));
                v.seen_forest_rev = u64::MAX;
                cx.notify();
            });
        });
        cx.notify();
    }

    fn forest_todo_row(&self, i: usize, active_tag: Option<&str>, cx: &Context<Self>) -> AnyElement {
        let Some(row) = self.cached_rows.get(i) else { return div().into_any_element() };
        let node = &self.cached_forest.nodes[row.node];
        let (id, block, done) = (node.key.doc_id.clone(), node.key.block_ref.clone(), node.done);
        let (open_id, open_block) = (id.clone(), block.clone());
        let (clr_id, clr_block) = (id.clone(), block.clone());
        let (sub_id, sub_block) = (id.clone(), block.clone());
        let prev_rem = node.earliest_reminder;
        let rem_expire = prev_rem.filter(|_| !done).map(|r| r.expire);
        let reminder = prev_rem.filter(|_| !done).map(|r| sticky_note::compact_time_label(r.expire, r.whole_day, crate::time::now_ms() as i64));
        let display_text = tasks::strip_redundant_category_tag(&node.text, active_tag);
        let sub_lbl: String = display_text.chars().take(18).collect();
        let extra_tags: Vec<String> = node.effective_tags.iter()
            .filter(|t| active_tag != Some(t.as_str()))
            .take(2)
            .cloned()
            .collect();
        let has_children = row.total_children > 0;
        let is_collapsed = self.task_states.get(&self.target).is_some_and(|st| st.collapsed.contains(&node.key));
        let toggle_key = node.key.clone();
        let indent = (row.depth.min(3) as f32) * 14.;
        let row_group = SharedString::from(format!("pv-task-row-{i}"));

        div().id(("overview-task", i)).group(row_group.clone())
            .ml(px(indent)).px(px(6.)).py(px(5.)).border_b_1().border_color(color::border())
            .when(row.context_only, |d| d.opacity(0.62))
            .flex().items_start().gap(px(6.)).text_size(px(12.5))
            .when(has_children, |d| {
                d.child(Button::ghost(("pv-exp", i)).sized(ButtonSize::Xs)
                    .label(if is_collapsed { "▸" } else { "▾" })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        let st = v.task_states.entry(v.target.clone()).or_default();
                        if !st.collapsed.remove(&toggle_key) { st.collapsed.insert(toggle_key.clone()); }
                        v.rebuild_task_rows(cx);
                        cx.notify();
                    })))
            })
            .child(if node.is_todo {
                div().id(("overview-check", i)).pt(px(2.)).cursor_pointer().child(Checkbox::new(done))
                    .on_click(cx.listener(move |v, _, _, cx| v.toggle_todo(id.clone(), block.clone(), done, prev_rem, cx)))
                    .into_any_element()
            } else {
                div().pt(px(2.)).flex_none().child(crate::design::icon("ft-date", 13., color::muted_foreground())).into_any_element()
            })
            .child(div().id(("overview-open", i)).flex_1().min_w_0().cursor_pointer()
                .on_click(cx.listener(move |_, _, _, cx| {
                    let (id, block) = (open_id.clone(), open_block.clone());
                    cx.defer(move |cx| reminder_service::jump_to_item(id, block, cx));
                }))
                .child(div().when(done, |d| d.line_through()).child(if display_text.is_empty() { tr("（无内容）", "(Empty)").to_string() } else { display_text }))
                .child(div().flex().flex_wrap().items_center().gap(px(4.)).text_size(px(10.)).text_color(color::muted_foreground())
                    .child(div().truncate().child(node.doc_title.clone()))
                    .children(extra_tags.into_iter().map(|t| div().px(px(4.)).rounded(px(4.)).bg(color::muted()).child(format!("#{t}"))))))
            .when(has_children, |d| {
                d.child(div().flex_none().px(px(5.)).py(px(1.)).rounded_full().bg(color::muted())
                    .text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(color::muted_foreground())
                    .child(format!("{}/{}", row.done_children, row.total_children)))
            })
            .children(reminder.map(|(label, overdue)| div().flex_none().text_size(px(11.))
                .text_color(if overdue { color::destructive() } else { color::muted_foreground() }).child(label)))
            .when(node.is_todo, |d| {
                d.child(Button::ghost(("pv-add-sub", i)).sized(ButtonSize::Xs).icon("plus")
                    .opacity(0.).group_hover(row_group.clone(), |s| s.opacity(1.))
                    .tip(tr("添加子任务", "Add subtask"), None)
                    .on_click(cx.listener(move |v, _, window, cx| {
                        let st = v.task_states.entry(v.target.clone()).or_default();
                        st.subtask_parent = Some((sub_id.clone(), sub_block.clone(), sub_lbl.clone()));
                        let fh = v.task_input.read(cx).field.read(cx).focus_handle(cx);
                        window.focus(&fh, cx);
                        cx.notify();
                    })))
            })
            .children(rem_expire.map(|exp| {
                Button::ghost(("overview-clear-rem", i)).sized(ButtonSize::Xs).icon("x")
                    .tip(tr("清除日期提醒", "Clear reminder"), None)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        let (d, b) = (clr_id.clone(), clr_block.clone());
                        let this = cx.weak_entity();
                        cx.defer(move |cx| {
                            let res = reminder_service::clear_item_reminder(&d, &b, Some(exp), cx);
                            let _ = this.update(cx, |v, cx| { v.error = res.err().map(|e| settings::diagnostic(&e.to_string())); v.seen_forest_rev = u64::MAX; cx.notify(); });
                        });
                        v.error = None;
                    }))
            }))
            .into_any_element()
    }

    fn sticky_list_row(&self, i: usize, doc_id: &str, title: &str, cx: &Context<Self>) -> AnyElement {
        let dark = crate::theme::dark();
        let (bar, _) = sticky_note::sticky_accent(doc_id, dark);
        let (cap_exists, cap_hidden, folded_all, popped) = sticky_store::with_state(cx, |s| {
            let cap = s.note_capsule(doc_id);
            let popped = !s.desktop_hidden && s.get_pinned(doc_id).is_some_and(|p| p.mode == StickyDisplayMode::PoppedOut);
            (cap.is_some(), cap.is_some_and(|c| c.hidden), s.note_capsules_folded, popped)
        });
        let cap_shown = cap_exists && !cap_hidden && !folded_all;
        let status = if popped {
            tr("桌面卡片", "Desktop card")
        } else if cap_shown {
            tr("独立胶囊", "Capsule")
        } else if cap_exists && cap_hidden {
            tr("胶囊已隐藏", "Capsule hidden")
        } else if cap_exists && folded_all {
            tr("胶囊已折叠", "Capsule folded")
        } else {
            tr("未贴桌面", "Unpinned")
        };
        let cap_doc = doc_id.to_string();
        let row_doc = doc_id.to_string();
        let row_near = self.capsule_id.clone();
        let vis_cid = sticky_store::note_capsule_id(doc_id);
        let card_doc = doc_id.to_string();
        let near = self.capsule_id.clone();
        div().id(("overview-sticky", i)).px(px(8.)).py(px(6.)).border_b_1().border_color(color::border())
            .flex().items_center().gap(px(6.)).text_size(px(12.5))
            .child(div().w(px(3.)).h(px(16.)).flex_none().rounded_full().bg(bar))
            .child(div().id(("overview-sticky-open", i)).flex_1().min_w_0().cursor_pointer()
                .on_click(cx.listener(move |_, _, _, cx| {
                    let d = row_doc.clone();
                    let near = row_near.clone();
                    cx.defer(move |cx| {
                        let cid = sticky_store::note_capsule_id(&d);
                        if sticky_store::with_state(cx, |s| s.has_note_capsule(&d)) {
                            sticky_note::open_capsule_preview(&cid, false, true, cx);
                        } else {
                            sticky_note::add_note_capsule(&d, Some(&near), true, cx);
                        }
                    });
                }))
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(fdl_core::model::display_title(title)))
                .child(div().text_size(px(10.5)).text_color(color::muted_foreground()).child(status)))
            .when(cap_exists && !popped, |d| {
                let cid = vis_cid.clone();
                let hide_next = !cap_hidden;
                d.child(Button::ghost(("overview-stk-vis", i)).sized(ButtonSize::Xs)
                    .icon(if cap_hidden { "eye-open" } else { "eye" })
                    .tip(if cap_hidden { tr("显示此胶囊", "Show this capsule") } else { tr("隐藏此胶囊", "Hide this capsule") }, None)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let cid = cid.clone();
                        cx.defer(move |cx| sticky_note::set_capsule_hidden(&cid, hide_next, cx));
                    })))
            })
            .child(Button::ghost(("overview-stk-cap", i)).sized(ButtonSize::Xs)
                .icon("sticky-note")
                .selected(cap_shown)
                .tip(if cap_exists { tr("打开该独立胶囊", "Open capsule") } else { tr("添加为独立胶囊", "Add as capsule") }, None)
                .on_click(cx.listener(move |_, _, _, cx| {
                    let d = cap_doc.clone();
                    let near = near.clone();
                    cx.defer(move |cx| {
                        let cid = sticky_store::note_capsule_id(&d);
                        if sticky_store::with_state(cx, |s| s.has_note_capsule(&d)) {
                            sticky_note::open_capsule_preview(&cid, false, true, cx);
                        } else {
                            sticky_note::add_note_capsule(&d, Some(&near), true, cx);
                        }
                    });
                })))
            .child(Button::ghost(("overview-stk-pop", i)).sized(ButtonSize::Xs)
                .icon("layer-front")
                .selected(popped)
                .tip(if popped { tr("聚焦桌面卡片", "Focus desktop card") } else { tr("弹出到桌面", "Pop out to desktop") }, None)
                .on_click(cx.listener(move |_, _, _, cx| {
                    let d = card_doc.clone();
                    cx.defer(move |cx| sticky_note::focus_or_open_sticky(d, cx));
                })))
            .into_any_element()
    }

    fn menu(&self, height: f32, cx: &Context<Self>) -> impl IntoElement {
        if let Some(picker) = &self.pick {
            match picker {
                PickerMode::Sticky(field, candidates) => {
                    let query = field.read(cx).text.trim().to_lowercase();
                    let rows = candidates.iter().filter(|(id, title)| {
                        !sticky_note::has_note_capsule(id, cx)
                            && (query.is_empty() || title.to_lowercase().contains(&query) || fdl_core::spell::matches(title, &query))
                    }).collect::<Vec<_>>();
                    let near = self.capsule_id.clone();
                    return Popover::new("capsule-sticky-picker").menu().fit((height - 44.).max(0.)).absolute().top(px(36.)).right(px(6.)).w(px(236.))
                        .child(Field::new("capsule-sticky-search").sized(FieldSize::Sm).child(field.clone()))
                        .when(rows.is_empty(), |m| m.child(MenuLabel::new(tr("没有可添加的便签", "No stickies to add"))))
                        .children(rows.into_iter().map(|(id, title)| {
                            let id = id.clone();
                            let near = near.clone();
                            MenuItem::new(SharedString::from(id.clone())).icon("sticky-note").label(fdl_core::model::display_title(title))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.set_menu(false, cx);
                                    let id = id.clone();
                                    let near = near.clone();
                                    cx.defer(move |cx| sticky_note::add_note_capsule(&id, Some(&near), true, cx));
                                }))
                        }));
                }
                PickerMode::Category(field) => {
                    let raw_q = field.read(cx).text.trim().to_string();
                    let q_key = fdl_core::tags::key(&raw_q);
                    let catalog = sticky_content::category_catalog(cx);
                    let near = self.capsule_id.clone();
                    let mut pop = Popover::new("capsule-cat-picker").menu().fit((height - 44.).max(0.)).absolute().top(px(36.)).right(px(6.)).w(px(236.))
                        .child(Field::new("capsule-cat-search").sized(FieldSize::Sm).child(field.clone()));
                    let untagged_scope = CategoryScope::all(TaskCategory::Untagged);
                    if q_key.is_empty() {
                        let near_u = near.clone();
                        pop = pop.child(MenuItem::new("cap-cat-untagged").icon("ft-number")
                            .label(format!("{} ({})", tr("未分类", "Untagged"), catalog.1))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.set_menu(false, cx);
                                let s = untagged_scope.clone();
                                let n = near_u.clone();
                                cx.defer(move |cx| sticky_note::add_category_capsule(s, Some(&n), true, cx));
                            })));
                    }
                    let matched: Vec<_> = catalog.0.iter()
                        .filter(|c| q_key.is_empty() || c.key.contains(&q_key) || fdl_core::spell::matches(&c.key, &q_key))
                        .take(18)
                        .collect();
                    let exact = !q_key.is_empty() && matched.iter().any(|c| c.key == q_key);
                    for stat in matched {
                        let scope = CategoryScope::all(TaskCategory::Tag(stat.key.clone()));
                        let n = near.clone();
                        pop = pop.child(MenuItem::new(SharedString::from(format!("cap-cat-{}", stat.key)))
                            .icon("ft-number")
                            .label(format!("#{}", stat.key))
                            .shortcut(stat.pending.to_string())
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.set_menu(false, cx);
                                let s = scope.clone();
                                let n = n.clone();
                                cx.defer(move |cx| sticky_note::add_category_capsule(s, Some(&n), true, cx));
                            })));
                    }
                    if !q_key.is_empty() && !exact && fdl_core::tags::valid(&q_key) {
                        let scope = CategoryScope::all(TaskCategory::Tag(q_key.clone()));
                        let n = near.clone();
                        pop = pop.child(MenuItem::new("cap-cat-create").icon("plus")
                            .label(format!("{} #{q_key}", tr("新建分类胶囊", "Create category capsule")))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.set_menu(false, cx);
                                let s = scope.clone();
                                let n = n.clone();
                                cx.defer(move |cx| sticky_note::add_category_capsule(s, Some(&n), true, cx));
                            })));
                    }
                    return pop;
                }
                PickerMode::WriteTarget(pref_key) => {
                    let members = sticky_store::library_members(cx);
                    let cur_doc = sticky_store::with_state(cx, |s| s.category_prefs.get(pref_key).and_then(|p| p.target_doc_id.clone()));
                    let pk0 = pref_key.clone();
                    let mut pop = Popover::new("capsule-cat-target").menu().fit((height - 44.).max(0.)).absolute().top(px(36.)).right(px(6.)).w(px(236.))
                        .child(MenuLabel::new(tr("快捷写入目标文档", "Quick-add target")))
                        .child(MenuItem::new("cap-target-inbox").label(tr("默认待办收件箱", "Default Inbox"))
                            .checked(cur_doc.is_none())
                            .on_click(cx.listener(move |v, _, _, cx| {
                                sticky_note::set_category_write_target(&pk0, None, None, cx);
                                v.set_menu(false, cx);
                            })));
                    for (ix, (did, title)) in members.into_iter().enumerate() {
                        let pk = pref_key.clone();
                        let checked = cur_doc.as_deref() == Some(did.as_str());
                        pop = pop.child(MenuItem::new(("cap-target-doc", ix))
                            .label(fdl_core::model::display_title(&title))
                            .checked(checked)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let top_key = cx.try_global::<crate::shared_store::SharedStore>().and_then(|s| s.top_of(&did));
                                sticky_note::set_category_write_target(&pk, top_key, Some(did.clone()), cx);
                                v.set_menu(false, cx);
                            })));
                    }
                    return pop;
                }
            }
        }
        let cid = self.capsule_id.clone();
        let is_master = self.capsule_id == MASTER_CAPSULE_ID;
        let rec = sticky_note::capsule_record(&cid, cx);
        let cur_dock = DockSide::from_pref(&settings::prefs().sticky_dock);
        let cur_opacity = rec.as_ref().map_or(self.opacity, |r| r.opacity);
        let cur_top = rec.as_ref().map_or(settings::prefs().sticky_on_top, |r| r.on_top);
        let hidden = sticky_note::desktop_stickies_hidden(cx);
        let displays = on_top::list_displays(cx);
        let current_display = sticky_note::capsule_display_id(&cid, cx);

        let cid_new = cid.clone();
        let menu = Popover::new("capsule-options").menu().fit((height - 44.).max(0.)).absolute().top(px(36.)).right(px(6.)).w(px(236.))
            .child(MenuItem::new("capsule-add-category").icon("ft-number").label(tr("添加分类待办胶囊…", "Add category capsule…"))
                .on_click(cx.listener(|v, _, window, cx| {
                    let field = cx.new(|cx| crate::input::TextField::new(tr("搜索或输入分类名，如 工作", "Search or type category…"), cx));
                    cx.subscribe(&field, |_, _, _: &crate::input::TextFieldEvent, cx| cx.notify()).detach();
                    window.focus(&field.read(cx).focus_handle(cx), cx);
                    v.pick = Some(PickerMode::Category(field));
                    cx.notify();
                })))
            .child(MenuItem::new("capsule-new-note").icon("plus").label(tr("新建便签胶囊", "New note capsule"))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.set_menu(false, cx);
                    let near = cid_new.clone();
                    cx.defer(move |cx| sticky_note::create_new_note_capsule(Some(&near), cx));
                })))
            .child(MenuItem::new("capsule-add-sticky").icon("sticky-note").label(tr("将已有便签添加为胶囊…", "Add sticky as capsule…"))
                .on_click(cx.listener(|v, _, window, cx| {
                    let field = cx.new(|cx| crate::input::TextField::new(tr("搜索便签", "Search stickies"), cx));
                    cx.subscribe(&field, |_, _, _: &crate::input::TextFieldEvent, cx| cx.notify()).detach();
                    window.focus(&field.read(cx).focus_handle(cx), cx);
                    v.pick = Some(PickerMode::Sticky(field, sticky_store::library_members(cx)));
                    cx.notify();
                })))
            .child(MenuSeparator::new())
            .child(MenuLabel::new(tr("停靠位置", "Dock side")));

        let menu = [(DockSide::Left, tr("贴左", "Left")), (DockSide::Right, tr("贴右", "Right")), (DockSide::Float, tr("自由悬浮", "Float"))]
            .into_iter().fold(menu, |menu, (side, label)| {
                menu.child(MenuItem::new(label).label(label).checked(cur_dock == side)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.set_menu(false, cx);
                        cx.defer(move |cx| sticky_note::set_capsule_dock(side, cx));
                    })))
            });

        let menu = if displays.len() > 1 {
            displays.into_iter().enumerate().fold(menu.child(MenuSeparator::new()).child(MenuLabel::new(tr("所在屏幕", "Display"))), |menu, (ix, d)| {
                let id = d.id;
                let c = cid.clone();
                menu.child(MenuItem::new(("capsule-display", ix)).label(d.label).checked(current_display == Some(id))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.set_menu(false, cx);
                        let c = c.clone();
                        cx.defer(move |cx| sticky_note::move_capsule_to_display(&c, id, cx));
                    })))
            })
        } else {
            menu
        };

        let menu = [65_u8, 80, 90, 100].into_iter().fold(menu.child(MenuLabel::new(tr("不透明度", "Opacity"))), |menu, percent| {
            let c = cid.clone();
            menu.child(MenuItem::new(("capsule-percent", percent as usize)).label(format!("{percent}%")).checked(cur_opacity == percent)
                .on_click(cx.listener(move |_, _, _, cx| {
                    let c = c.clone();
                    cx.defer(move |cx| sticky_note::set_capsule_opacity(&c, percent, cx));
                })))
        });

        let c_top = cid.clone();
        let menu = menu.child(MenuItem::new("capsule-top").label(tr("窗口置顶", "Always on top")).checked(cur_top)
            .on_click(cx.listener(move |_, _, _, cx| {
                let c = c_top.clone();
                cx.defer(move |cx| sticky_note::set_capsule_on_top(&c, !cur_top, cx));
            })))
            .child(MenuSeparator::new());

        if is_master {
            let (_, total_notes) = sticky_store::with_state(cx, |s| s.note_capsule_counts());
            let (_, total_cats) = sticky_store::with_state(cx, |s| s.category_capsule_counts());
            let folded_notes = sticky_note::note_capsules_folded(cx);
            let folded_cats = sticky_note::category_capsules_folded(cx);
            menu.when(total_notes > 0, |m| {
                m.child(MenuItem::new("capsule-fold-notes")
                    .label(if folded_notes { tr("展开便签胶囊", "Unfold note capsules") } else { tr("折叠便签胶囊", "Fold note capsules") })
                    .on_click(cx.listener(|v, _, _, cx| { v.set_menu(false, cx); cx.defer(sticky_note::toggle_note_capsules_folded); })))
            })
                .when(total_cats > 0, |m| {
                    m.child(MenuItem::new("capsule-fold-cats")
                        .label(if folded_cats { tr("展开分类胶囊", "Unfold category capsules") } else { tr("折叠分类胶囊", "Fold category capsules") })
                        .on_click(cx.listener(|v, _, _, cx| { v.set_menu(false, cx); cx.defer(sticky_note::toggle_category_capsules_folded); })))
                })
                .child(MenuItem::new("capsule-hide-cards")
                .label(if hidden { tr("恢复桌面便签", "Restore desktop cards") } else { tr("隐藏全部桌面便签", "Hide all desktop cards") })
                .on_click(cx.listener(|v, _, _, cx| { v.set_menu(false, cx); cx.defer(sticky_note::toggle_desktop_stickies_visible); })))
                .child(MenuItem::new("capsule-manage").label(tr("管理全部便签", "Manage all stickies"))
                    .on_click(cx.listener(|v, _, _, cx| { v.set_menu(false, cx); cx.defer(sticky_note::open_stickies_manager); })))
                .child(MenuItem::new("capsule-hide-all").label(tr("隐藏全部胶囊", "Hide all capsules"))
                    .on_click(cx.listener(|_, _, _, cx| cx.defer(sticky_note::hide_all_capsules))))
        } else if let Target::Category(scope) = &self.target {
            let pop_scope = (**scope).clone();
            let open_cat = scope.category.clone();
            let pref_key = scope.pref_key();
            let pref = sticky_store::with_state(cx, |s| s.category_pref(scope));
            let c_hide = cid.clone();
            let c_close = cid.clone();
            let m = menu
                .child(MenuItem::new("capsule-cat-pop").label(tr("弹出为桌面任务卡片", "Pop out as desktop task card"))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.set_menu(false, cx);
                        let s = pop_scope.clone();
                        cx.defer(move |cx| { sticky_note::open_or_focus_category_card(s, cx); });
                    })))
                .child(MenuItem::new("capsule-cat-todos").label(tr("在待办页查看", "Open in Todos"))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.set_menu(false, cx);
                        let cat = open_cat.clone();
                        cx.defer(move |cx| sticky_note::open_todos_for_category(cat, cx));
                    })))
                .child(MenuItem::new("capsule-cat-target").label(tr("快捷写入目标…", "Quick-add target…"))
                    .on_click(cx.listener({
                        let pk = pref_key.clone();
                        move |v, _, _, cx| {
                            v.pick = Some(PickerMode::WriteTarget(pk.clone()));
                            cx.notify();
                        }
                    })))
                .child(MenuSeparator::new())
                .child(MenuLabel::new(tr("分类颜色", "Category color")));
            let m = [(0usize, tr("琥珀", "Amber")), (1, tr("青灰", "Slate")), (2, tr("暖金", "Gold")), (3, tr("翡翠", "Emerald")), (4, tr("玫瑰", "Rose")), (5, tr("紫罗兰", "Violet"))]
                .into_iter()
                .fold(m, |m, (cix, cname)| {
                    let pk = pref_key.clone();
                    m.child(MenuItem::new(("cap-cat-col", cix)).label(cname).checked(pref.color_index == Some(cix))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            sticky_note::set_category_color(&pk, Some(cix), cx);
                            v.set_menu(false, cx);
                        })))
                });
            m.child(MenuSeparator::new())
                .child(MenuItem::new("capsule-hide-one").label(tr("隐藏此胶囊", "Hide this capsule"))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.set_menu(false, cx);
                        let c = c_hide.clone();
                        cx.defer(move |cx| sticky_note::set_capsule_hidden(&c, true, cx));
                    })))
                .child(MenuItem::new("capsule-close-one").label(tr("关闭此胶囊", "Close this capsule")).destructive(true)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let c = c_close.clone();
                        cx.defer(move |cx| sticky_note::close_capsule(&c, cx));
                    })))
        } else {
            let note_doc = match &self.target { Target::Note(id) => Some(id.to_string()), _ => None };
            let c_hide = cid.clone();
            let c_close = cid.clone();
            menu.when_some(note_doc, |m, doc_id| {
                let pop_id = doc_id.clone();
                let open_id = doc_id.clone();
                m.child(MenuItem::new("capsule-pop-note").label(tr("弹出为桌面卡片", "Pop out to desktop"))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.set_menu(false, cx);
                        let id = pop_id.clone();
                        cx.defer(move |cx| sticky_note::focus_or_open_sticky(id, cx));
                    })))
                    .child(MenuItem::new("capsule-open-main").label(tr("在主窗打开", "Open in main window"))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.set_menu(false, cx);
                            let id = open_id.clone();
                            cx.defer(move |cx| reminder_service::jump_to_item(id, String::new(), cx));
                        })))
            })
            .child(MenuItem::new("capsule-hide-one").label(tr("隐藏此胶囊", "Hide this capsule"))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.set_menu(false, cx);
                    let c = c_hide.clone();
                    cx.defer(move |cx| sticky_note::set_capsule_hidden(&c, true, cx));
                })))
            .child(MenuItem::new("capsule-close-one").label(tr("关闭此胶囊", "Close this capsule"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    let c = c_close.clone();
                    cx.defer(move |cx| sticky_note::close_capsule(&c, cx));
                })))
        }
    }
}

impl Render for CapsulePreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let instance = window.window_handle().window_id().as_u64();
        let dark = crate::theme::dark();
        let note = match &self.target { Target::Note(id) => Some(id.to_string()), _ => None };
        let category_scope = match &self.target { Target::Category(scope) => Some((**scope).clone()), _ => None };
        let is_master = matches!(self.target, Target::Master);
        let title = if let Some(ref id) = note {
            sticky_content::card(id, cx).map_or_else(|| tr("便签", "Sticky").into(), |c| c.title.clone())
        } else if let Some(ref scope) = category_scope {
            scope.pill_title()
        } else {
            tr("总览", "Overview").into()
        };
        let hold = self.held;
        let accent = if let Some(ref id) = note {
            Some((sticky_note::sticky_accent(id, dark).0, false))
        } else {
            category_scope.as_ref().map(|scope| (sticky_note::category_accent(scope, dark, cx).0, true))
        };
        let (surface_bg, surface_rim) = sticky_note::surface_chrome(self.opacity);
        let opaque = self.opacity >= 95;

        let closing = self.anim.as_ref().is_some_and(|a| a.retract_ticket.is_some());
        let card_opacity = if reduce_motion() { self.phase } else { (self.phase * 1.25).clamp(0., 1.) };
        let slide_max = if closing { 7. } else { 10. };
        let offset = if reduce_motion() { 0. } else { (1. - self.phase) * slide_max };
        let (card_x, card_y) = match self.side {
            PreviewSide::Left => (14. + offset, 12.),
            PreviewSide::Right => (10. - offset, 12.),
            PreviewSide::Below => (12., 10. - offset),
            PreviewSide::Above => (12., 14. + offset),
        };

        let near_new = self.capsule_id.clone();
        let hide_one_cid = self.capsule_id.clone();
        let (vis_notes, total_notes, hidden_notes) = sticky_store::with_state(cx, |s| {
            let (vis, total) = s.note_capsule_counts();
            let hidden = s.capsules.iter().filter(|c| !matches!(c.kind, sticky_store::CapsuleKind::Master) && c.hidden).count();
            (vis, total, hidden)
        });
        let folded_notes = sticky_note::note_capsules_folded(cx);
        let global_dock = DockSide::from_pref(&settings::prefs().sticky_dock);
        let mut card = div().id("capsule-preview-card")
            .absolute().left(px(card_x)).top(px(card_y))
            .w(px(PREVIEW_CARD_W)).h(px(PREVIEW_CARD_H))
            .opacity(card_opacity)
            .flex().flex_col().overflow_hidden().rounded(px(14.))
            .bg(surface_bg)
            .when(opaque, |d| d.shadow(shadow::popover()))
            .when(!opaque, |d| d.border_1().border_color(surface_rim))
            .font_family(crate::theme::ui_family()).text_color(color::foreground())
            .child(div().h(px(36.)).px(px(10.)).flex_none().flex().items_center().gap(px(4.))
                .children(accent.map(|(bar, is_cat)| if is_cat {
                    div().flex_none().flex().flex_col().gap(px(2.))
                        .child(div().w(px(3.5)).h(px(6.)).rounded_full().bg(bar))
                        .child(div().w(px(3.5)).h(px(6.)).rounded_full().bg(bar))
                        .into_any_element()
                } else {
                    div().w(px(3.5)).h(px(14.)).flex_none().rounded_full().bg(bar).into_any_element()
                }))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .when(is_master && total_notes > 0, |d| {
                    d.child(Button::ghost("preview-fold-notes").sized(ButtonSize::Xs).icon("chevrons-up-down")
                        .label(format!("{} {total_notes}", if folded_notes { tr("展开", "Unfold") } else { tr("折叠", "Fold") }))
                        .selected(folded_notes)
                        .tip(if folded_notes { tr("展开便签胶囊", "Unfold note capsules") } else { tr("折叠其他胶囊", "Fold note capsules") }, None)
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(sticky_note::toggle_note_capsules_folded))))
                })
                .when(is_master, |d| {
                    let is_float = global_dock == DockSide::Float;
                    d.child(Button::ghost("preview-dock-mode").sized(ButtonSize::Xs)
                        .icon(if is_float { "sidebar" } else { "expand" })
                        .tip(if is_float { tr("切到贴边模式", "Switch to edge mode") } else { tr("切到悬浮模式", "Switch to float mode") }, None)
                        .on_click(cx.listener(|_, _, _, cx| cx.defer(sticky_note::toggle_edge_float_mode))))
                })
                .when(!is_master && category_scope.is_none(), |d| {
                    d.child(Button::ghost("preview-new-capsule").sized(ButtonSize::Xs).icon("plus")
                        .tip(tr("新建便签胶囊", "New note capsule"), None)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let near = near_new.clone();
                            cx.defer(move |cx| sticky_note::create_new_note_capsule(Some(&near), cx));
                        })))
                })
                .when(is_master, |d| {
                    let near_m = self.capsule_id.clone();
                    d.child(Button::ghost("preview-new-capsule").sized(ButtonSize::Xs).icon("plus")
                        .tip(tr("新建便签胶囊", "New note capsule"), None)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let near = near_m.clone();
                            cx.defer(move |cx| sticky_note::create_new_note_capsule(Some(&near), cx));
                        })))
                })
                .child(Button::ghost("preview-more").sized(ButtonSize::Xs).icon("ellipsis")
                    .tip(tr("胶囊选项", "Capsule options"), None)
                    .on_click(cx.listener(|v, _, _, cx| v.set_menu(!v.menu, cx))))
                .child(Button::ghost("preview-hold").sized(ButtonSize::Xs).icon(if hold { "pin-filled" } else { "pin" })
                    .tip(tr("固定预览", "Keep preview open"), None).selected(hold)
                    .on_click(cx.listener(move |v, _, w, cx| {
                        if v.target == Target::Master {
                            let mut p = settings::prefs();
                            p.sticky_pinned = !hold;
                            p.sticky_collapsed = hold;
                            settings::save_deferred(p, cx);
                        }
                        Self::emit(cx, w, Event::HoldChanged(!hold));
                    })))
                .child(Button::ghost("preview-close").sized(ButtonSize::Xs).icon("x")
                    .tip(tr("收起预览", "Retract preview"), None)
                    .on_click(cx.listener(|_, _, w, cx| Self::emit(cx, w, Event::EscapePressed)))));

        if let Some(id) = note {
            let state = sticky_store::with_state(cx, |s| (s.get_pinned(&id).map_or(StickyDisplayMode::Docked, |p| p.mode), s.desktop_hidden));
            let (pop_id, editor_id, close_cid) = (id.clone(), id.clone(), self.capsule_id.clone());
            card = card.child(div().px(px(10.)).py(px(5.)).bg(color::muted_half()).border_y_1().border_color(color::border())
                .flex_none().flex().items_center().gap(px(5.))
                .child(div().flex_1().min_w_0().truncate().text_size(px(11.)).text_color(color::muted_foreground()).child(sticky_note::slot_state(state.0, state.1).label()))
                .child(Button::ghost("preview-hide-one").sized(ButtonSize::Xs).icon("eye").label(tr("隐藏", "Hide"))
                    .tip(tr("隐藏此胶囊", "Hide this capsule"), None)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let c = hide_one_cid.clone();
                        cx.defer(move |cx| sticky_note::set_capsule_hidden(&c, true, cx));
                    })))
                .child(Button::outline("preview-pop").sized(ButtonSize::Xs)
                    .label(if state == (StickyDisplayMode::PoppedOut, false) { tr("聚焦桌面卡片", "Focus card") } else { tr("弹出到桌面", "Pop out") })
                    .on_click(cx.listener(move |_, _, _, cx| { let id = pop_id.clone(); cx.defer(move |cx| sticky_note::focus_or_open_sticky(id, cx)); })))
                .child(Button::ghost("preview-open-note").sized(ButtonSize::Xs).icon("doc").tip(tr("在主窗打开", "Open in main window"), None)
                    .on_click(cx.listener(move |_, _, _, cx| { let id = editor_id.clone(); cx.defer(move |cx| reminder_service::jump_to_item(id, String::new(), cx)); })))
                .child(Button::ghost("preview-unpin").sized(ButtonSize::Xs).icon("pin-off").tip(tr("关闭此胶囊", "Close capsule"), None)
                    .on_click(cx.listener(move |_, _, _, cx| { let cid = close_cid.clone(); cx.defer(move |cx| sticky_note::close_capsule(&cid, cx)); }))))
                .children(self.body.clone());
        } else if let Some(scope) = category_scope {
            let now_ms = crate::time::now_ms() as i64;
            let sum = sticky_content::category_summary(&scope, now_ms, cx);
            let pop_scope = scope.clone();
            let open_cat = scope.category.clone();
            let close_cid = self.capsule_id.clone();
            let (_, rev) = sticky_content::forest(cx);
            let done = self.task_states.get(&self.target).is_some_and(|s| s.show_done);
            let today_only = self.task_states.get(&self.target).is_some_and(|s| s.today_only);
            let sub_lbl = self.task_states.get(&self.target).and_then(|s| s.subtask_parent.as_ref().map(|(_, _, l)| l.clone()));
            if self.seen_forest_rev != rev || self.seen_list_target.as_ref() != Some(&(self.target.clone(), done, today_only)) {
                self.rebuild_task_rows(cx);
            }
            card = card.child(div().px(px(8.)).py(px(4.)).bg(color::muted_half()).border_y_1().border_color(color::border())
                .flex_none().flex().items_center().gap(px(4.))
                .child(Button::ghost("preview-cat-all").sized(ButtonSize::Xs).selected(!done && !today_only)
                    .label(format!("{} {}", tr("全部", "All"), sum.pending))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let st = v.task_states.entry(v.target.clone()).or_default();
                        st.show_done = false;
                        st.today_only = false;
                        v.rebuild_task_rows(cx);
                        cx.notify();
                    })))
                .child(Button::ghost("preview-cat-today").sized(ButtonSize::Xs).selected(!done && today_only)
                    .label(format!("{} {}", tr("今日", "Today"), sum.today))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let st = v.task_states.entry(v.target.clone()).or_default();
                        st.show_done = false;
                        st.today_only = true;
                        v.rebuild_task_rows(cx);
                        cx.notify();
                    })))
                .child(div().flex_1())
                .child(Button::outline("preview-cat-pop").sized(ButtonSize::Xs)
                    .label(tr("弹出卡片", "Pop out"))
                    .tip(tr("弹出为独立桌面任务卡片（支持多个同时常驻）", "Pop out as independent desktop task card"), None)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let s = pop_scope.clone();
                        cx.defer(move |cx| { sticky_note::open_or_focus_category_card(s, cx); });
                    })))
                .child(Button::ghost("preview-cat-todos").sized(ButtonSize::Xs).icon("list-todo")
                    .tip(tr("在待办页查看", "Open in Todos"), None)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let cat = open_cat.clone();
                        cx.defer(move |cx| sticky_note::open_todos_for_category(cat, cx));
                    })))
                .child(Button::ghost("preview-cat-close").sized(ButtonSize::Xs).icon("pin-off")
                    .tip(tr("关闭此胶囊", "Close capsule"), None)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let cid = close_cid.clone();
                        cx.defer(move |cx| sticky_note::close_capsule(&cid, cx));
                    }))));
            let input = self.task_input.clone();
            let field = input.read(cx).field.clone();
            let focused = field.read(cx).is_focused(window);
            card = card
                .children(sub_lbl.map(|lbl| {
                    div().px(px(10.)).pt(px(5.)).flex().items_center().justify_between().gap(px(6.))
                        .text_size(px(11.)).text_color(color::primary())
                        .child(div().truncate().child(format!("↳ {}：{lbl}", tr("添加子任务", "Subtask"))))
                        .child(Button::ghost("pv-cat-sub-cancel").sized(ButtonSize::Xs).icon("x")
                            .on_click(cx.listener(|v, _, _, cx| {
                                if let Some(st) = v.task_states.get_mut(&v.target) { st.subtask_parent = None; }
                                cx.notify();
                            })))
                }))
                .child(div().px(px(10.)).py(px(6.)).flex_none().child(
                    Field::new("cat-preview-input").sized(FieldSize::Sm).focused(focused)
                        .child(div().flex_1().min_w_0().child(field))
                        .when(scope.category.tag_key().is_some() && self.task_states.get(&self.target).is_none_or(|s| s.subtask_parent.is_none()), |d| {
                            d.child(div().flex_none().px(px(5.)).py(px(1.)).rounded(px(4.)).bg(color::muted())
                                .text_size(px(10.5)).text_color(color::muted_foreground()).child(scope.pill_title()))
                        })
                        .child(Button::primary("cat-preview-add").sized(ButtonSize::Xs).label(tr("添加", "Add"))
                            .on_click(cx.listener(|v, _, _, cx| v.submit(false, cx)))),
                ));
            let active_tag = scope.category.tag_key().map(str::to_string);
            let count = self.cached_rows.len();
            card = if count == 0 {
                card.child(div().flex_1().p(px(16.)).text_size(px(12.)).text_color(color::muted_foreground())
                    .child(if done {
                        tr("暂无已完成待办", "No completed tasks")
                    } else if today_only {
                        tr("今日无到期或逾期任务", "Nothing due today")
                    } else {
                        tr("当前分类暂无待办，可在上方直接添加", "No pending tasks in this category")
                    }))
            } else {
                card.child(list(self.list.clone(), cx.processor(move |v, ix, _, cx| {
                    v.forest_todo_row(ix, active_tag.as_deref(), cx)
                })).flex_1().min_h_0().px(px(4.)))
            };
            let has_own_undo = self.undo.as_ref().is_some_and(|u| u.0 == self.target);
            card = card.child(div().h(px(32.)).px(px(10.)).border_t_1().border_color(color::border()).flex_none().flex().items_center().justify_between()
                .child(Button::ghost("cat-completed").sized(ButtonSize::Xs).selected(done)
                    .label(format!("{} · {}", tr("已完成", "Completed"), sum.completed))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let st = v.task_states.entry(v.target.clone()).or_default();
                        st.show_done = !st.show_done;
                        v.rebuild_task_rows(cx);
                        cx.notify();
                    })))
                .when(has_own_undo, |d| d.child(Button::secondary("cat-undo").sized(ButtonSize::Xs).label(tr("撤销", "Undo"))
                    .on_click(cx.listener(|v, _, _, cx| v.undo(cx))))));
        } else {
            card = card.child(div().px(px(10.)).pb(px(6.)).flex_none().flex().items_center().gap(px(3.))
                .child(Button::ghost("overview-todos").sized(ButtonSize::Xs).label(tr("待办", "Todos")).selected(self.master_tab == MasterTab::Todos)
                    .on_click(cx.listener(|v, _, w, cx| v.set_tab(MasterTab::Todos, w, cx))))
                .child(Button::ghost("overview-stickies").sized(ButtonSize::Xs).label(tr("便签", "Stickies")).selected(self.master_tab == MasterTab::Stickies)
                    .on_click(cx.listener(|v, _, w, cx| v.set_tab(MasterTab::Stickies, w, cx))))
                .child(Button::ghost("overview-note").sized(ButtonSize::Xs).label(tr("速记", "Quick note")).selected(self.master_tab == MasterTab::QuickNote)
                    .on_click(cx.listener(|v, _, w, cx| v.set_tab(MasterTab::QuickNote, w, cx))))
                .child(div().flex_1())
                .child(Button::ghost("overview-manager").sized(ButtonSize::Xs).label(tr("全部", "All"))
                    .tip(tr("管理全部便签", "Manage all stickies"), None)
                    .on_click(cx.listener(|_, _, _, cx| cx.defer(sticky_note::open_stickies_manager)))));

            match self.master_tab {
                MasterTab::QuickNote => {
                    if let Some(body) = &self.body {
                        card = card.child(body.clone());
                    } else {
                        let input = self.default_input.clone();
                        let field = input.read(cx).field.clone();
                        let focused = field.read(cx).is_focused(window);
                        card = card.child(div().px(px(10.)).pb(px(6.)).flex_none().child(
                            Field::new("overview-input").sized(FieldSize::Sm).focused(focused)
                                .child(div().flex_1().min_w_0().child(field))
                                .child(Button::primary("overview-add").sized(ButtonSize::Xs).label(tr("添加", "Add"))
                                    .on_click(cx.listener(|v, _, _, cx| v.submit(true, cx))))));
                    }
                }
                MasterTab::Stickies => {
                    if total_notes > 0 {
                        card = card.child(div().px(px(10.)).py(px(5.)).bg(color::muted_half()).border_y_1().border_color(color::border())
                            .flex_none().flex().items_center().justify_between().gap(px(6.))
                            .child(div().text_size(px(11.)).text_color(color::muted_foreground())
                                .child(format!("{} {vis_notes}/{total_notes}", tr("独立胶囊", "Capsules"))))
                            .child(div().flex().items_center().gap(px(4.))
                                .when(hidden_notes > 0, |d| {
                                    d.child(Button::ghost("overview-show-all-notes").sized(ButtonSize::Xs)
                                        .label(tr("恢复全部", "Restore all"))
                                        .on_click(cx.listener(|_, _, _, cx| cx.defer(sticky_note::show_all_note_capsules))))
                                })
                                .child(Button::outline("overview-fold-notes-btn").sized(ButtonSize::Xs)
                                    .label(if folded_notes { tr("展开全部胶囊", "Unfold all") } else { tr("折叠全部胶囊", "Fold all") })
                                    .on_click(cx.listener(|_, _, _, cx| cx.defer(sticky_note::toggle_note_capsules_folded))))));
                    }
                    let members = sticky_store::library_members(cx);
                    if self.stickies_cache != members {
                        self.stickies_cache = members;
                        self.stickies_list.reset(self.stickies_cache.len());
                    }
                    let count = self.stickies_cache.len();
                    card = if count == 0 {
                        card.child(div().flex_1().p(px(16.)).text_size(px(12.)).text_color(color::muted_foreground())
                            .child(tr("暂无便签，点右上角 + 新建一条独立胶囊", "No stickies yet — click + to create a capsule")))
                    } else {
                        card.child(list(self.stickies_list.clone(), cx.processor(|v, ix, _, cx| {
                            v.stickies_cache.get(ix)
                                .map_or_else(|| div().into_any_element(), |(id, title)| v.sticky_list_row(ix, id, title, cx))
                        })).flex_1().min_h_0().px(px(4.)))
                    };
                }
                MasterTab::Todos => {
                    let (_, rev) = sticky_content::forest(cx);
                    let done = self.task_states.get(&self.target).is_some_and(|s| s.show_done);
                    let today_only = self.task_states.get(&self.target).is_some_and(|s| s.today_only);
                    let sub_lbl = self.task_states.get(&self.target).and_then(|s| s.subtask_parent.as_ref().map(|(_, _, l)| l.clone()));
                    if self.seen_forest_rev != rev || self.seen_list_target.as_ref() != Some(&(self.target.clone(), done, today_only)) {
                        self.rebuild_task_rows(cx);
                    }
                    let input = self.task_input.clone();
                    let field = input.read(cx).field.clone();
                    let focused = field.read(cx).is_focused(window);
                    card = card
                        .children(sub_lbl.map(|lbl| {
                            div().px(px(10.)).pb(px(4.)).flex().items_center().justify_between().gap(px(6.))
                                .text_size(px(11.)).text_color(color::primary())
                                .child(div().truncate().child(format!("↳ {}：{lbl}", tr("添加子任务", "Subtask"))))
                                .child(Button::ghost("pv-master-sub-cancel").sized(ButtonSize::Xs).icon("x")
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        if let Some(st) = v.task_states.get_mut(&v.target) { st.subtask_parent = None; }
                                        cx.notify();
                                    })))
                        }))
                        .child(div().px(px(10.)).pb(px(6.)).flex_none().child(
                            Field::new("overview-input").sized(FieldSize::Sm).focused(focused)
                                .child(div().flex_1().min_w_0().child(field))
                                .child(Button::primary("overview-add").sized(ButtonSize::Xs).label(tr("添加", "Add"))
                                    .on_click(cx.listener(|v, _, _, cx| v.submit(false, cx))))));
                    let summary = sticky_content::master(cx);
                    let count = self.cached_rows.len();
                    card = if count == 0 {
                        card.child(div().flex_1().p(px(16.)).text_size(px(12.)).text_color(color::muted_foreground())
                            .child(if done { tr("暂无已完成待办", "No completed tasks") } else { tr("待办已全部完成", "All tasks completed") }))
                    } else {
                        card.child(list(self.list.clone(), cx.processor(move |v, ix, _, cx| {
                            v.forest_todo_row(ix, None, cx)
                        })).flex_1().min_h_0().px(px(4.)))
                    };
                    let has_own_undo = self.undo.as_ref().is_some_and(|u| u.0 == self.target);
                    card = card.child(div().h(px(32.)).px(px(10.)).border_t_1().border_color(color::border()).flex_none().flex().items_center().justify_between()
                        .child(Button::ghost("overview-completed").sized(ButtonSize::Xs).selected(done)
                            .label(format!("{} · {}", tr("已完成", "Completed"), summary.completed.len()))
                            .on_click(cx.listener(|v, _, _, cx| {
                                let st = v.task_states.entry(v.target.clone()).or_default();
                                st.show_done = !st.show_done;
                                v.rebuild_task_rows(cx);
                                cx.notify();
                            })))
                        .when(has_own_undo, |d| d.child(Button::secondary("overview-undo").sized(ButtonSize::Xs).label(tr("撤销", "Undo"))
                            .on_click(cx.listener(|v, _, _, cx| v.undo(cx))))));
                }
            }
        }

        card = card
            .children(self.error.clone().or_else(|| sticky_note::error(cx)).map(|e|
                div().px(px(10.)).pb(px(5.)).text_size(px(11.)).text_color(color::destructive()).child(e)))
            .when(self.menu, |d| d.child(self.menu(PREVIEW_CARD_H, cx)));

        div().id("capsule-preview").size_full().relative().overflow_hidden().track_focus(&self.focus)
            .on_hover(cx.listener(move |_, enter: &bool, window, cx| Self::emit(cx, window,
                if *enter { Event::PreviewEnter { instance } } else { Event::PreviewLeave { instance } })))
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if v.menu { v.set_menu(false, cx); }
                    else { Self::emit(cx, window, Event::EscapePressed); }
                    cx.stop_propagation();
                }
            }))
            .child(card)
    }
}

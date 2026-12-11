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
use crate::sticky_store::{self, MASTER_CAPSULE_ID, StickyDisplayMode};
use crate::ui::TipExt;
use fdl_core::model::TodoReminderItem;
use gpui::{prelude::FluentBuilder, *};
use std::{rc::Rc, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MasterTab { Todos, Stickies, QuickNote }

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
    pick: Option<(Entity<crate::input::TextField>, Vec<(String, String)>)>,
    focus: FocusHandle,
    body: Option<Entity<StickyNoteBody>>,
    body_id: Option<String>,
    master_input: Entity<StickyInput>,
    default_input: Entity<StickyInput>,
    list: ListState,
    stickies_list: ListState,
    stickies_cache: Vec<(String, String)>,
    summary: Rc<sticky_content::MasterSnapshot>,
    master_tab: MasterTab,
    show_done: bool,
    error: Option<String>,
    undo: Option<(String, String, bool)>,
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
        let master_input = cx.new(|cx| StickyInput::new(Target::Master, Host::Preview, focus.clone(),
            tr("添加待办，如 17:30 合并补丁…", "Add to-do, e.g. 17:30 merge patch…"), window, cx));
        let default_input = cx.new(|cx| StickyInput::new(Target::Master, Host::PreviewDefault, focus.clone(),
            tr("随手记一行到默认便签…", "Jot a line to default sticky…"), window, cx));
        cx.subscribe(&master_input, |v, _, _: &Submit, cx| v.submit(false, cx)).detach();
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
            master_input,
            default_input,
            list: ListState::new(0, ListAlignment::Top, px(96.)),
            stickies_list: ListState::new(0, ListAlignment::Top, px(96.)),
            stickies_cache: Vec::new(),
            summary: Rc::default(),
            master_tab,
            show_done: false,
            error: None,
            undo: None,
            undo_timer: None,
            requested: (display.id(), rect),
        };
        view.prepare_body(window, cx);
        view.start_phase_anim(1., ENTER_MS, None, window, cx);
        view
    }

    fn prepare_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = match &self.target {
            Target::Note(id) => Some(id.to_string()),
            Target::Master if self.master_tab == MasterTab::QuickNote => sticky_store::default_sticky_id(cx),
            Target::Master => None,
        };
        if self.body_id == doc { return; }
        self.body_id = doc.clone();
        let focus = self.focus.clone();
        self.body = doc.map(|id| {
            sticky_content::ensure(&id, cx);
            cx.new(|cx| StickyNoteBody::for_host(id, Host::Preview, focus, window, cx))
        });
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
        if let Some((_, candidates)) = &mut self.pick { *candidates = sticky_store::library_members(cx); }
        if let Some(rec) = sticky_note::capsule_record(&self.capsule_id, cx) {
            self.opacity = rec.opacity;
        }
        self.held = held;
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
        let input = if note { self.default_input.clone() } else { self.master_input.clone() };
        let raw = input.read(cx).field.read(cx).text.clone();
        if raw.trim().is_empty() { return; }
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let result = if note { sticky_note::append_sticky_line(&raw, cx) }
                else { reminder_service::quick_add_todo(&raw, cx).map(|_| ()) };
            if result.is_ok() { input.update(cx, |v, cx| v.succeeded(&raw, cx)); }
            let _ = this.update(cx, |v, cx| {
                v.error = result.err().map(|e| settings::diagnostic(&e.to_string()));
                cx.notify();
            });
        });
    }

    fn toggle_todo(&mut self, id: String, block: String, done: bool, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let result = reminder_service::toggle_todo(&id, &block, !done, cx);
            let _ = this.update(cx, |v, cx| {
                match result {
                    Ok(r) => {
                        v.error = None;
                        v.undo = Some((id, r.new_ref, done));
                        v.undo_timer = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(Duration::from_secs(6)).await;
                            let _ = this.update(cx, |v, cx| { v.undo = None; cx.notify(); });
                        }));
                    }
                    Err(e) => v.error = Some(settings::diagnostic(&e.to_string())),
                }
                cx.notify();
            });
        });
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let Some((id, block, done)) = self.undo.take() else { return };
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let result = reminder_service::toggle_todo(&id, &block, done, cx);
            let _ = this.update(cx, |v, cx| { v.error = result.err().map(|e| settings::diagnostic(&e.to_string())); cx.notify(); });
        });
        cx.notify();
    }

    fn todo_row(&self, i: usize, item: &TodoReminderItem, cx: &Context<Self>) -> AnyElement {
        let (id, block, done) = (item.doc_id.clone(), item.block_ref.clone(), item.done);
        let (open_id, open_block) = (id.clone(), block.clone());
        let (clr_id, clr_block) = (id.clone(), block.clone());
        let rem_expire = item.reminder.filter(|_| !done).map(|r| r.expire);
        let reminder = item.reminder.filter(|_| !done).map(|r| sticky_note::compact_time_label(r.expire, r.whole_day, crate::time::now_ms() as i64));
        div().id(("overview-task", i)).px(px(8.)).py(px(6.)).border_b_1().border_color(color::border())
            .flex().items_start().gap(px(7.)).text_size(px(12.5))
            .child(if item.is_todo {
                div().id(("overview-check", i)).pt(px(2.)).cursor_pointer().child(Checkbox::new(done))
                    .on_click(cx.listener(move |v, _, _, cx| v.toggle_todo(id.clone(), block.clone(), done, cx)))
                    .into_any_element()
            } else {
                div().pt(px(2.)).flex_none().child(crate::design::icon("ft-date", 13., color::muted_foreground())).into_any_element()
            })
            .child(div().id(("overview-open", i)).flex_1().min_w_0().cursor_pointer()
                .on_click(cx.listener(move |_, _, _, cx| {
                    let (id, block) = (open_id.clone(), open_block.clone());
                    cx.defer(move |cx| reminder_service::jump_to_item(id, block, cx));
                }))
                .child(div().when(done, |d| d.line_through()).child(item.text.clone()))
                .child(div().truncate().text_size(px(10.)).text_color(color::muted_foreground()).child(item.doc_title.clone())))
            .children(reminder.map(|(label, overdue)| div().flex_none().text_size(px(11.))
                .text_color(if overdue { color::destructive() } else { color::muted_foreground() }).child(label)))
            .children(rem_expire.map(|exp| {
                Button::ghost(("overview-clear-rem", i)).sized(ButtonSize::Xs).icon("x")
                    .tip(tr("清除日期提醒", "Clear reminder"), None)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        let (d, b) = (clr_id.clone(), clr_block.clone());
                        let this = cx.weak_entity();
                        cx.defer(move |cx| {
                            let res = reminder_service::clear_item_reminder(&d, &b, Some(exp), cx);
                            let _ = this.update(cx, |v, cx| { v.error = res.err().map(|e| settings::diagnostic(&e.to_string())); cx.notify(); });
                        });
                        v.error = None;
                    }))
            }))
            .into_any_element()
    }

    fn sticky_list_row(&self, i: usize, doc_id: &str, title: &str, cx: &Context<Self>) -> AnyElement {
        let dark = crate::theme::dark();
        let (bar, _) = sticky_note::sticky_accent(doc_id, dark);
        let has_cap = sticky_note::has_note_capsule(doc_id, cx);
        let popped = sticky_store::with_state(cx, |s| {
            !s.desktop_hidden && s.get_pinned(doc_id).is_some_and(|p| p.mode == StickyDisplayMode::PoppedOut)
        });
        let status = if popped {
            tr("桌面卡片", "Desktop card")
        } else if has_cap {
            tr("独立胶囊", "Capsule")
        } else {
            tr("未贴桌面", "Unpinned")
        };
        let cap_doc = doc_id.to_string();
        let card_doc = doc_id.to_string();
        let near = self.capsule_id.clone();
        div().id(("overview-sticky", i)).px(px(8.)).py(px(6.)).border_b_1().border_color(color::border())
            .flex().items_center().gap(px(7.)).text_size(px(12.5))
            .child(div().w(px(3.)).h(px(16.)).flex_none().rounded_full().bg(bar))
            .child(div().flex_1().min_w_0()
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(fdl_core::model::display_title(title)))
                .child(div().text_size(px(10.5)).text_color(color::muted_foreground()).child(status)))
            .child(Button::ghost(("overview-stk-cap", i)).sized(ButtonSize::Xs)
                .icon("sticky-note")
                .selected(has_cap)
                .tip(if has_cap { tr("打开该独立胶囊", "Open capsule") } else { tr("添加为独立胶囊", "Add as capsule") }, None)
                .on_click(cx.listener(move |_, _, _, cx| {
                    let d = cap_doc.clone();
                    let near = near.clone();
                    cx.defer(move |cx| {
                        if sticky_note::has_note_capsule(&d, cx) {
                            let cid = sticky_store::note_capsule_id(&d);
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
        if let Some((field, candidates)) = &self.pick {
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
        let cid = self.capsule_id.clone();
        let is_master = self.capsule_id == MASTER_CAPSULE_ID;
        let rec = sticky_note::capsule_record(&cid, cx);
        let cur_dock = rec.as_ref().map_or(DockSide::Right, |r| r.dock);
        let cur_opacity = rec.as_ref().map_or(self.opacity, |r| r.opacity);
        let cur_top = rec.as_ref().map_or(settings::prefs().sticky_on_top, |r| r.on_top);
        let hidden = sticky_note::desktop_stickies_hidden(cx);
        let displays = on_top::list_displays(cx);
        let current_display = sticky_note::capsule_display_id(&cid, cx);

        let cid_new = cid.clone();
        let menu = Popover::new("capsule-options").menu().fit((height - 44.).max(0.)).absolute().top(px(36.)).right(px(6.)).w(px(236.))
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
                    v.pick = Some((field, sticky_store::library_members(cx)));
                    cx.notify();
                })))
            .child(MenuSeparator::new())
            .child(MenuLabel::new(tr("停靠位置", "Dock side")));

        let menu = [(DockSide::Left, tr("贴左", "Left")), (DockSide::Right, tr("贴右", "Right")), (DockSide::Float, tr("自由悬浮", "Float"))]
            .into_iter().fold(menu, |menu, (side, label)| {
                let c = cid.clone();
                menu.child(MenuItem::new(label).label(label).checked(cur_dock == side)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.set_menu(false, cx);
                        let c = c.clone();
                        cx.defer(move |cx| sticky_note::set_capsule_dock(&c, side, cx));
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
            menu.child(MenuItem::new("capsule-hide-cards")
                .label(if hidden { tr("恢复桌面便签", "Restore desktop cards") } else { tr("隐藏全部桌面便签", "Hide all desktop cards") })
                .on_click(cx.listener(|v, _, _, cx| { v.set_menu(false, cx); cx.defer(sticky_note::toggle_desktop_stickies_visible); })))
                .child(MenuItem::new("capsule-manage").label(tr("管理全部便签", "Manage all stickies"))
                    .on_click(cx.listener(|v, _, _, cx| { v.set_menu(false, cx); cx.defer(sticky_note::open_stickies_manager); })))
                .child(MenuItem::new("capsule-hide-all").label(tr("隐藏全部胶囊", "Hide all capsules"))
                    .on_click(cx.listener(|_, _, _, cx| cx.defer(sticky_note::hide_all_capsules))))
        } else {
            let note_doc = match &self.target { Target::Note(id) => Some(id.to_string()), Target::Master => None };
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
        let note = match &self.target { Target::Note(id) => Some(id.to_string()), Target::Master => None };
        let title = note.as_ref()
            .and_then(|id| sticky_content::card(id, cx))
            .map_or_else(|| tr("总览", "Overview").into(), |c| c.title.clone());
        let hold = self.held;
        let accent = note.as_deref().map(|id| sticky_note::sticky_accent(id, crate::theme::dark()).0);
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
        let mut card = div().id("capsule-preview-card")
            .absolute().left(px(card_x)).top(px(card_y))
            .w(px(PREVIEW_CARD_W)).h(px(PREVIEW_CARD_H))
            .opacity(card_opacity)
            .flex().flex_col().overflow_hidden().rounded(px(14.))
            .bg(surface_bg)
            .when(opaque, |d| d.shadow(shadow::popover()))
            .when(!opaque, |d| d.border_1().border_color(surface_rim))
            .font_family(crate::theme::ui_family()).text_color(color::foreground())
            .child(div().h(px(36.)).px(px(10.)).flex_none().flex().items_center().gap(px(5.))
                .children(accent.map(|bar| div().w(px(3.5)).h(px(14.)).flex_none().rounded_full().bg(bar)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(Button::ghost("preview-new-capsule").sized(ButtonSize::Xs).icon("plus")
                    .tip(tr("新建便签胶囊", "New note capsule"), None)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let near = near_new.clone();
                        cx.defer(move |cx| sticky_note::create_new_note_capsule(Some(&near), cx));
                    })))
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
                .child(Button::outline("preview-pop").sized(ButtonSize::Xs)
                    .label(if state == (StickyDisplayMode::PoppedOut, false) { tr("聚焦桌面卡片", "Focus card") } else { tr("弹出到桌面", "Pop out") })
                    .on_click(cx.listener(move |_, _, _, cx| { let id = pop_id.clone(); cx.defer(move |cx| sticky_note::focus_or_open_sticky(id, cx)); })))
                .child(Button::ghost("preview-open-note").sized(ButtonSize::Xs).icon("doc").tip(tr("在主窗打开", "Open in main window"), None)
                    .on_click(cx.listener(move |_, _, _, cx| { let id = editor_id.clone(); cx.defer(move |cx| reminder_service::jump_to_item(id, String::new(), cx)); })))
                .child(Button::ghost("preview-unpin").sized(ButtonSize::Xs).icon("pin-off").tip(tr("关闭此胶囊", "Close capsule"), None)
                    .on_click(cx.listener(move |_, _, _, cx| { let cid = close_cid.clone(); cx.defer(move |cx| sticky_note::close_capsule(&cid, cx)); }))))
                .children(self.body.clone());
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
                    let input = self.master_input.clone();
                    let field = input.read(cx).field.clone();
                    let focused = field.read(cx).is_focused(window);
                    card = card.child(div().px(px(10.)).pb(px(6.)).flex_none().child(
                        Field::new("overview-input").sized(FieldSize::Sm).focused(focused)
                            .child(div().flex_1().min_w_0().child(field))
                            .child(Button::primary("overview-add").sized(ButtonSize::Xs).label(tr("添加", "Add"))
                                .on_click(cx.listener(|v, _, _, cx| v.submit(false, cx))))));
                    let summary = sticky_content::master(cx);
                    let count = if self.show_done { summary.completed.len() } else { summary.pending.len() };
                    if !Rc::ptr_eq(&summary, &self.summary) {
                        self.summary = summary.clone();
                        self.list.reset(count);
                    }
                    let done = self.show_done;
                    card = if count == 0 {
                        card.child(div().flex_1().p(px(16.)).text_size(px(12.)).text_color(color::muted_foreground())
                            .child(if done { tr("暂无已完成待办", "No completed tasks") } else { tr("待办已全部完成", "All tasks completed") }))
                    } else {
                        card.child(list(self.list.clone(), cx.processor(move |v, ix, _, cx| {
                            let items = if done { &summary.completed } else { &summary.pending };
                            items.get(ix).map_or_else(|| div().into_any_element(), |item| v.todo_row(ix, item, cx))
                        })).flex_1().min_h_0().px(px(4.)))
                    };
                    card = card.child(div().h(px(32.)).px(px(10.)).border_t_1().border_color(color::border()).flex_none().flex().items_center().justify_between()
                        .child(Button::ghost("overview-completed").sized(ButtonSize::Xs).selected(done)
                            .label(format!("{} · {}", tr("已完成", "Completed"), self.summary.completed.len()))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.show_done = !v.show_done;
                                v.list.reset(if v.show_done { v.summary.completed.len() } else { v.summary.pending.len() });
                                cx.notify();
                            })))
                        .when(self.undo.is_some(), |d| d.child(Button::secondary("overview-undo").sized(ButtonSize::Xs).label(tr("撤销", "Undo"))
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

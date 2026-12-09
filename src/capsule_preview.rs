use crate::capsule_scheduler::{DockSide, Event, RectF, Target};
use crate::design::{Button, ButtonSize, Checkbox, Field, FieldSize, MenuItem, MenuLabel, MenuSeparator, Popover, color};
use crate::on_top::{self, DisplayArea};
use crate::reminder_service;
use crate::settings::{self, tr};
use crate::sticky_content::{self, Host, StickyInput, StickyNoteBody, Submit};
use crate::sticky_note;
use crate::sticky_store::{self, StickyDisplayMode};
use fdl_core::model::TodoReminderItem;
use crate::ui::TipExt;
use gpui::{prelude::FluentBuilder, *};
use std::{rc::Rc, time::Duration};

pub struct CapsulePreviewView {
    target: Target,
    held: bool,
    menu: bool,
    pick: Option<(Entity<crate::input::TextField>, Vec<(String, String)>)>,
    focus: FocusHandle,
    body: Option<Entity<StickyNoteBody>>,
    body_id: Option<String>,
    master_input: Entity<StickyInput>,
    default_input: Entity<StickyInput>,
    list: ListState,
    summary: Rc<sticky_content::MasterSnapshot>,
    note_tab: bool,
    show_done: bool,
    error: Option<String>,
    undo: Option<(String, String, bool)>,
    undo_timer: Option<Task<()>>,
    requested: (DisplayId, RectF),
}

impl CapsulePreviewView {
    pub fn new(target: Target, held: bool, display: &DisplayArea, rect: RectF, window: &mut Window, cx: &mut Context<Self>) -> Self {
        on_top::make_sticky_surface(window);
        on_top::set_bounds_on_display(window, display, rect, cx);
        on_top::set(window, settings::prefs().sticky_on_top);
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
        let note_tab = settings::prefs().sticky_mode == "note";
        let mut view = Self { target, held, menu: false, pick: None, focus, body: None, body_id: None,
            master_input, default_input, list: ListState::new(0, ListAlignment::Top, px(96.)),
            summary: Rc::default(), note_tab, show_done: false, error: None, undo: None, undo_timer: None,
            requested: (display.id(), rect) };
        view.prepare_body(window, cx);
        view
    }

    fn prepare_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = match &self.target {
            Target::Note(id) => Some(id.to_string()),
            Target::Master if self.note_tab => {
                sticky_store::default_sticky_id(cx)
            }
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

    pub fn retarget(&mut self, target: Target, held: bool, display: &DisplayArea, rect: RectF, window: &mut Window, cx: &mut Context<Self>) {
        if self.target != target {
            self.target = target;
            self.menu = false;
            self.pick = None;
            self.error = None;
            self.prepare_body(window, cx);
        }
        self.invalidate(held, window, cx);
        if self.requested.0 != display.id() || !self.requested.1.near(rect) {
            self.requested = (display.id(), rect);
            on_top::set_bounds_on_display(window, display, rect, cx);
        }
    }

    pub fn invalidate(&mut self, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_body(window, cx);
        if let Some((_, candidates)) = &mut self.pick { *candidates = sticky_store::library_members(cx); }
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

    fn tab(&mut self, note: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.note_tab == note { return; }
        self.note_tab = note;
        let mut p = settings::prefs();
        p.sticky_mode = if note { "note" } else { "todos" }.into();
        let _ = settings::save(&p);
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

    fn menu(&self, height: f32, cx: &Context<Self>) -> impl IntoElement {
        if let Some((field, candidates)) = &self.pick {
            let query = field.read(cx).text.trim().to_lowercase();
            let rows = candidates.iter().filter(|(id, title)| {
                !sticky_note::is_pinned_to_desktop(id, cx)
                    && (query.is_empty() || title.to_lowercase().contains(&query) || fdl_core::spell::matches(title, &query))
            }).collect::<Vec<_>>();
            return Popover::new("capsule-sticky-picker").menu().fit((height - 46.).max(0.)).absolute().top(px(38.)).right(px(6.)).w(px(236.))
                .child(Field::new("capsule-sticky-search").sized(FieldSize::Sm).child(field.clone()))
                .when(rows.is_empty(), |m| m.child(MenuLabel::new(tr("没有可添加的便签", "No stickies to add"))))
                .children(rows.into_iter().map(|(id, title)| {
                    let id = id.clone();
                    MenuItem::new(SharedString::from(id.clone())).icon("sticky-note").label(fdl_core::model::display_title(title))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.set_menu(false, cx);
                            let id = id.clone();
                            cx.defer(move |cx| sticky_note::dock_sticky(&id, cx));
                        }))
                }));
        }
        let p = settings::prefs();
        let hidden = sticky_note::desktop_stickies_hidden(cx);
        let displays = on_top::list_displays(cx);
        let current_display = sticky_note::rail_display_id(cx);
        let menu = Popover::new("rail-options").menu().fit((height - 46.).max(0.)).absolute().top(px(38.)).right(px(6.)).w(px(236.))
            .child(MenuItem::new("capsule-overview").label(tr("打开总览", "Open overview"))
                .on_click(cx.listener(|v, _, _, cx| { v.set_menu(false, cx); })))
            .child(MenuSeparator::new())
            .child(MenuLabel::new(tr("贴边位置", "Dock side")));
        let menu = [(DockSide::Left, tr("贴左", "Left")), (DockSide::Right, tr("贴右", "Right")), (DockSide::Float, tr("自由悬浮", "Float"))]
            .into_iter().fold(menu, |menu, (side, label)| menu.child(MenuItem::new(label).label(label).checked(p.sticky_dock == side.as_pref())
                .on_click(cx.listener(move |_, _, _, cx| change_pref(move |p| p.sticky_dock = side.as_pref().into(), cx)))));
        let menu = if displays.len() > 1 {
            displays.into_iter().enumerate().fold(menu.child(MenuSeparator::new()).child(MenuLabel::new(tr("所在屏幕", "Display"))), |menu, (ix, d)| {
                let id = d.id;
                menu.child(MenuItem::new(("capsule-display", ix)).label(d.label).checked(current_display == Some(id))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.set_menu(false, cx);
                        cx.defer(move |cx| sticky_note::move_rail_to_display(id, cx));
                    })))
            })
        } else {
            menu
        };
        let menu = [65_u8, 80, 90, 100].into_iter().fold(menu.child(MenuLabel::new(tr("不透明度", "Opacity"))), |menu, percent| {
            menu.child(MenuItem::new(("capsule-percent", percent as usize)).label(format!("{percent}%")).checked(p.sticky_opacity == percent)
                .on_click(cx.listener(move |_, _, _, cx| change_pref(move |p| p.sticky_opacity = percent, cx))))
        });
        menu.child(MenuItem::new("capsule-top").label(tr("窗口置顶", "Always on top")).checked(p.sticky_on_top)
                .on_click(cx.listener(|_, _, _, cx| change_pref(|p| p.sticky_on_top = !p.sticky_on_top, cx))))
            .child(MenuSeparator::new())
            .child(MenuItem::new("capsule-hide-cards")
                .label(if hidden { tr("恢复桌面便签", "Restore desktop cards") } else { tr("隐藏全部桌面便签", "Hide all desktop cards") })
                .on_click(cx.listener(|v, _, _, cx| { v.set_menu(false, cx); cx.defer(sticky_note::toggle_desktop_stickies_visible); })))
            .child(MenuItem::new("capsule-add-sticky").label(tr("从便签中添加…", "Add from Stickies…"))
                .on_click(cx.listener(|v, _, window, cx| {
                    let field = cx.new(|cx| crate::input::TextField::new(tr("搜索便签", "Search stickies"), cx));
                    cx.subscribe(&field, |_, _, _: &crate::input::TextFieldEvent, cx| cx.notify()).detach();
                    window.focus(&field.read(cx).focus_handle(cx), cx);
                    v.pick = Some((field, sticky_store::library_members(cx)));
                    cx.notify();
                })))
            .child(MenuItem::new("capsule-manage").label(tr("管理全部便签", "Manage all stickies"))
                .on_click(cx.listener(|v, _, _, cx| { v.set_menu(false, cx); cx.defer(sticky_note::open_stickies_manager); })))
            .child(MenuItem::new("capsule-hide").label(tr("关闭贴边胶囊", "Close edge capsule"))
                .on_click(cx.listener(|_, _, _, cx| cx.defer(sticky_note::hide_rail))))
    }
}

fn change_pref(f: impl FnOnce(&mut settings::Preferences) + 'static, cx: &mut App) {
    let mut p = settings::prefs();
    f(&mut p);
    let _ = settings::save(&p);
    cx.defer(sticky_note::refresh);
}

impl Render for CapsulePreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let instance = window.window_handle().window_id().as_u64();
        let p = settings::prefs();
        let note = match &self.target { Target::Note(id) => Some(id.to_string()), Target::Master => None };
        let title = note.as_ref().and_then(|id| sticky_content::card(id, cx)).map_or_else(|| tr("总览", "Overview").into(), |c| c.title.clone());
        let hold = self.held;
        let accent = note.as_deref().map(|id| sticky_note::sticky_accent(id, crate::theme::dark()).0);
        let (surface_bg, surface_rim) = sticky_note::surface_chrome(p.sticky_opacity);
        let mut root = div().id("capsule-preview").size_full().flex().flex_col().overflow_hidden().rounded(px(14.))
            .border_1().border_color(surface_rim).bg(surface_bg)
            .font_family(crate::theme::ui_family()).text_color(color::foreground()).track_focus(&self.focus)
            .on_hover(cx.listener(move |_, enter: &bool, window, cx| Self::emit(cx, window,
                if *enter { Event::PreviewEnter { instance } } else { Event::PreviewLeave { instance } })))
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if v.menu { v.set_menu(false, cx); }
                    else { Self::emit(cx, window, Event::EscapePressed); }
                    cx.stop_propagation();
                }
            }))
            .child(div().h(px(40.)).px(px(12.)).flex_none().flex().items_center().gap(px(6.))
                .children(accent.map(|bar| div().w(px(3.5)).h(px(15.)).flex_none().rounded_full().bg(bar)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(title))
                .when(note.is_none(), |d| d.child(Button::ghost("preview-more").sized(ButtonSize::Xs).icon("ellipsis")
                    .on_click(cx.listener(|v, _, _, cx| v.set_menu(!v.menu, cx)))))
                .child(Button::ghost("preview-hold").sized(ButtonSize::Xs).icon(if hold { "pin-filled" } else { "pin" })
                    .tip(tr("固定预览", "Keep preview open"), None).selected(hold)
                    .on_click(cx.listener(move |v, _, w, cx| {
                        if v.target == Target::Master {
                            let mut p = settings::prefs();
                            p.sticky_pinned = !hold; p.sticky_collapsed = hold;
                            let _ = settings::save(&p);
                        }
                        Self::emit(cx, w, Event::HoldChanged(!hold));
                    })))
                .child(Button::ghost("preview-close").sized(ButtonSize::Xs).icon("x")
                    .tip(tr("关闭预览", "Close preview"), None)
                    .on_click(cx.listener(|_, _, w, cx| Self::emit(cx, w, Event::EscapePressed)))));
        if let Some(id) = note {
            let state = sticky_store::with_state(cx, |s| (s.get_pinned(&id).map_or(StickyDisplayMode::Docked, |p| p.mode), s.desktop_hidden));
            let (pop_id, editor_id) = (id.clone(), id.clone());
            root = root.child(div().px(px(12.)).py(px(6.)).bg(color::muted_half()).border_y_1().border_color(color::border())
                .flex_none().flex().items_center().gap(px(6.))
                .child(div().flex_1().min_w_0().truncate().text_size(px(11.5)).text_color(color::muted_foreground()).child(sticky_note::slot_state(state.0, state.1).label()))
                .child(Button::outline("preview-pop").sized(ButtonSize::Xs)
                    .label(if state == (StickyDisplayMode::PoppedOut, false) { tr("聚焦桌面便签", "Focus desktop card") } else { tr("弹出到桌面", "Pop out to desktop") })
                    .on_click(cx.listener(move |_, _, _, cx| { let id = pop_id.clone(); cx.defer(move |cx| sticky_note::focus_or_open_sticky(id, cx)); })))
                .child(Button::ghost("preview-open-note").sized(ButtonSize::Xs).icon("doc").tip(tr("在主窗打开", "Open in main window"), None)
                    .on_click(cx.listener(move |_, _, _, cx| { let id = editor_id.clone(); cx.defer(move |cx| reminder_service::jump_to_item(id, String::new(), cx)); })))
                .child(Button::ghost("preview-unpin").sized(ButtonSize::Xs).icon("pin-off").tip(tr("取消贴到桌面", "Unpin from desktop"), None)
                    .on_click(cx.listener(move |_, _, _, cx| { let id = id.clone(); cx.defer(move |cx| sticky_note::unpin_from_desktop(&id, cx)); }))))
                .children(self.body.clone());
        } else {
            root = root.child(div().px(px(12.)).pb(px(6.)).flex_none().flex().items_center().gap(px(4.))
                .child(Button::ghost("overview-todos").sized(ButtonSize::Sm).label(tr("待办", "Todos")).selected(!self.note_tab)
                    .on_click(cx.listener(|v, _, w, cx| v.tab(false, w, cx))))
                .child(Button::ghost("overview-note").sized(ButtonSize::Sm).label(tr("默认便签", "Default note")).selected(self.note_tab)
                    .on_click(cx.listener(|v, _, w, cx| v.tab(true, w, cx))))
                .child(div().flex_1())
                .child(Button::ghost("overview-manager").sized(ButtonSize::Xs).label(tr("管理全部便签", "Manage all stickies"))
                    .on_click(cx.listener(|_, _, _, cx| cx.defer(sticky_note::open_stickies_manager)))));
            if self.note_tab && let Some(body) = &self.body {
                root = root.child(body.clone());
            } else {
                let note = self.note_tab;
                let input = if note { self.default_input.clone() } else { self.master_input.clone() };
                let field = input.read(cx).field.clone();
                let focused = field.read(cx).is_focused(window);
                root = root.child(div().px(px(12.)).pb(px(6.)).flex_none().child(
                    Field::new("overview-input").sized(FieldSize::Sm).focused(focused)
                        .child(div().flex_1().min_w_0().child(field))
                        .child(Button::primary("overview-add").sized(ButtonSize::Xs).label(tr("添加", "Add"))
                            .on_click(cx.listener(move |v, _, _, cx| v.submit(note, cx))))));
                if !note {
                    let summary = sticky_content::master(cx);
                    let count = if self.show_done { summary.completed.len() } else { summary.pending.len() };
                    if !Rc::ptr_eq(&summary, &self.summary) {
                        self.summary = summary.clone();
                        self.list.reset(count);
                    }
                    let done = self.show_done;
                    root = if count == 0 {
                        root.child(div().flex_1().p(px(16.)).text_size(px(12.)).text_color(color::muted_foreground())
                            .child(if done { tr("暂无已完成待办", "No completed tasks") } else { tr("待办已全部完成", "All tasks completed") }))
                    } else {
                        root.child(list(self.list.clone(), cx.processor(move |v, ix, _, cx| {
                            let items = if done { &summary.completed } else { &summary.pending };
                            items.get(ix).map_or_else(|| div().into_any_element(), |item| v.todo_row(ix, item, cx))
                        })).flex_1().min_h_0().px(px(6.)))
                    };
                    root = root.child(div().h(px(34.)).px(px(10.)).border_t_1().border_color(color::border()).flex_none().flex().items_center().justify_between()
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
        root.children(self.error.clone().or_else(|| sticky_note::error(cx)).map(|e|
            div().px(px(8.)).pb(px(5.)).text_size(px(11.)).text_color(color::destructive()).child(e)))
            .when(self.menu, |d| d.child(self.menu(f32::from(window.viewport_size().height), cx)))
    }
}

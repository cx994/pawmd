//! Single-case desktop workspace. There is no regular Workspace, SharedStore,
//! folder discovery, reminder scheduler or file handoff in this process.
mod desk;
mod paths;
mod query;
mod view;
mod setup;

use crate::{app::Workspace, design::{self, Badge, Button, color, geo}, input::TextField, settings::tr};
use desk::Desk;
use gpui::{prelude::FluentBuilder, *};
use query::{Connection, Overview, Receipts, Reply};
use std::{path::PathBuf, sync::atomic::{AtomicBool, Ordering}};

pub(super) static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(super) fn launch(w: &mut Workspace, _: &ClickEvent, _: &mut Window, cx: &mut Context<Workspace>) {
    if std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--research").spawn()).is_err() {
        w.show_toast_kind(crate::ui::ToastKind::Error, tr("无法打开科研窗口", "Could not open Research"), cx);
    }
}

// Read machine preferences without Store::settings_dir's first-run migration.
pub(super) fn settings_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("PAWMD_HOME") { return PathBuf::from(home).join(crate::store::INTERNAL) }
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("pawmd/settings")
}

pub(super) fn run() {
    ACTIVE.store(true, Ordering::Relaxed);
    crate::store::Store::set_active_dir(&settings_dir());
    gpui_platform::application().with_assets(crate::assets::Assets).run(|cx| {
        crate::init_app(cx);
        crate::shortcuts::init(cx);
        let scripted = crate::devtools::scripted();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1060.), px(740.)), cx))),
            titlebar: Some(TitlebarOptions { title: Some(tr("PawMD 科研", "PawMD Research").into()), ..Default::default() }),
            window_background: crate::theme::window_background(),
            window_min_size: Some(size(px(760.), px(520.))), focus: !scripted, ..Default::default()
        };
        cx.open_window(crate::devtools::parked(options, cx), |window, cx| {
            crate::devtools::start(window, cx);
            cx.new(|cx| Research::new(window, cx))
        }).expect("research window");
        cx.on_window_closed(|cx, _| if cx.windows().is_empty() { cx.quit() }).detach();
        if !scripted { cx.activate(true); }
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Page { Setup, Now, Rounds, Jobs, Notes }

struct Research {
    form: setup::Form,
    source: Option<Connection>,
    overview: Option<Reply<Overview>>,
    kite: Option<Reply<Receipts>>,
    epoch: u64,
    page: Page,
    round: Option<String>,
    memory: bool,
    desk: Option<Desk>,
    note: Option<desk::Editing>,
    anchor: Option<String>,
    todo: Entity<TextField>,
    filter: Entity<TextField>,
    notice: Option<&'static str>,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl Research {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| weak.update(cx, |w, cx| w.flush(cx)).unwrap_or(true));
        let filter = cx.new(|cx| TextField::new(tr("搜索本课题笔记", "Search case notes"), cx));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        let todo = cx.new(|cx| TextField::new(tr("添加个人待办", "Add a personal task"), cx));
        cx.subscribe(&todo, |w, _, ev, cx| {
            if *ev == crate::input::TextFieldEvent::Submit { w.add_todo(cx) }
        }).detach();
        Self { form: setup::Form::new(window, cx), source: None, overview: None, kite: None, epoch: 0,
            page: Page::Setup, round: None, memory: false, desk: None, note: None, anchor: None,
            todo, filter, notice: None, scroll: ScrollHandle::new(), focus }
    }

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if !self.leave_note(cx) { return }
        self.notice = None;
        self.page = page;
        self.scroll = ScrollHandle::new();
        if page != Page::Notes { self.anchor = None; }
        cx.notify();
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        if !self.leave_note(cx) { return }
        self.epoch += 1;
        self.source = None;
        self.overview = None;
        self.kite = None;
        self.desk = None;
        crate::store::Store::set_active_dir(&settings_dir());
        self.round = None;
        self.memory = false;
        self.todo.update(cx, |f, cx| f.set_text("", cx));
        self.filter.update(cx, |f, cx| f.set_text("", cx));
        self.show(Page::Setup, cx);
    }

    fn refresh(&mut self, mut source: Connection, cx: &mut Context<Self>) {
        if !self.leave_note(cx) { return }
        self.epoch += 1;
        let epoch = self.epoch;
        self.source = Some(source.clone());
        self.overview = None;
        self.kite = None;
        self.round = None;
        self.memory = false;
        self.show(Page::Now, cx);
        cx.spawn(async move |weak, cx| {
            let (source, result) = cx.background_executor().spawn(async move {
                let result = source.overview();
                (source, result)
            }).await;
            let kite = weak.update(cx, |w, cx| {
                if w.epoch != epoch { return false }
                let ok = result.is_ok();
                w.source = Some(source.clone());
                w.overview = Some(result);
                cx.notify();
                ok && source.with_kite()
            }).unwrap_or(false);
            if !kite { return }
            let result = cx.background_executor().spawn(async move { source.status() }).await;
            let _ = weak.update(cx, |w, cx| if w.epoch == epoch { w.kite = Some(result); cx.notify(); });
        }).detach();
    }

    fn data(&self) -> Option<&Overview> { self.overview.as_ref()?.as_ref().ok() }

    fn nav(&self, cx: &mut Context<Self>) -> Div {
        let mut side = div().flex_none().w(px(198.)).h_full().flex().flex_col().gap(px(4.)).p(px(12.)).pt(px(26.))
            .child(div().px(px(10.)).text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(tr("科研", "Research")))
            .child(muted(self.source.as_ref().map(|s| s.case.clone()).unwrap_or_else(|| tr("尚未连接", "Not connected").into())).mx(px(10.)).mb(px(20.)).truncate());
        let pages = [
            (Page::Now, "eye", tr("当前判断", "Decisions")),
            (Page::Rounds, "list-ordered", tr("轮次与依据", "Evidence")),
            (Page::Jobs, "layer-front", tr("任务与产物", "Jobs & files")),
            (Page::Notes, "pen-line", tr("笔记与待办", "Notes & tasks")),
        ];
        for (i, (page, icon, label)) in pages.into_iter().enumerate() {
            let count = self.data().map_or(0, |o| o.pending.len());
            let b = Button::ghost(("research-nav", i)).h(px(36.)).w_full().justify_start().selected(self.page == page)
                .disabled(self.source.is_none() || (page != Page::Now && self.data().is_none() && !(page == Page::Notes && self.desk.is_some())))
                .icon(icon).label(label)
                .when(page == Page::Now && count > 0, |b| b.relative()
                    .child(div().absolute().right(px(8.)).top(px(8.)).child(Badge::new(count.to_string()))))
                .on_click(cx.listener(move |w, _, _, cx| { w.show(page, cx); }));
            side = side.child(b);
        }
        side = side.child(div().flex_1());
        if let Some(s) = &self.source {
            let text = match &self.overview {
                None => tr("Home · 正在读取", "Home · Loading"),
                Some(Ok(_)) => tr("Home · 只读", "Home · Read only"),
                Some(Err(_)) => tr("Home · 连接失败", "Home · Unavailable"),
            };
            side = side.child(muted(text).mx(px(10.))).child(muted(self.kite_status(s)).mx(px(10.)).mb(px(10.)));
        }
        side.child(Button::ghost("setup").h(px(36.)).w_full().justify_start().icon("settings-gear").selected(self.page == Page::Setup)
            .label(if self.source.is_none() { tr("连接设置", "Connection") } else { tr("断开 / 切换课题", "Disconnect / switch") })
            .on_click(cx.listener(|w, _, _, cx| w.disconnect(cx))))
    }

    fn kite_status(&self, s: &Connection) -> &'static str {
        match &self.kite {
            _ if !s.with_kite() => tr("Kite · 未连接", "Kite · Not connected"),
            Some(Ok(_)) => tr("Kite · 本地回执", "Kite · Local receipts"),
            Some(Err(_)) => tr("Kite · 连接失败", "Kite · Unavailable"),
            None if matches!(self.overview, Some(Err(_))) => tr("Kite · 未查询", "Kite · Not queried"),
            None => tr("Kite · 等待读取", "Kite · Waiting"),
        }
    }
}

impl Render for Research {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut main = div().flex_1().min_w_0().h_full().flex().flex_col().bg(color::background()).shadow(design::shadow::plane());
        if let Some(note) = &self.note {
            main = main.child(self.note_header(note, cx)).child(div().relative().flex_1().min_h_0().child(note.editor.clone()));
        } else {
            let body = match (self.page, self.data()) {
                (Page::Setup, _) => self.setup(window, cx),
                (Page::Notes, _) => self.notes(cx),
                (Page::Now, Some(o)) => self.now(o, cx),
                (Page::Rounds, Some(o)) => self.rounds(o, cx),
                (Page::Jobs, Some(o)) => self.jobs(o, cx),
                _ => match self.overview {
                    Some(Err(e)) => column().child(heading(tr("未能读取课题", "Case unavailable"))).child(warning(e))
                        .child(muted(tr("复核状态未知。重试或切换连接。", "Review status unknown. Retry or switch connection."))),
                    _ => column().child(heading(tr("正在读取课题…", "Reading case…"))),
                }
            };
            let mut head = div().flex_none().flex().items_center().px(px(32.)).h(px(58.)).gap(px(10.));
            if let Some(s) = &self.source {
                let s = s.clone();
                head = head.child(muted(format!("{}  /  {}", tr("课题", "Case"), s.case)).truncate())
                    .child(div().flex_1())
                    .child(Button::ghost("refresh").icon("sync-ring").label(tr("刷新", "Refresh")).disabled(self.overview.is_none())
                        .on_click(cx.listener(move |w, _, _, cx| w.refresh(s.clone(), cx))));
            }
            main = main.child(head).children(self.notice.map(|t| warning(t).mx(px(32.)).mb(px(12.))))
                .child(div().id("research-body").relative().flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll)
                    .child(div().w_full().flex().justify_center().child(body.px(px(34.)).pb(px(48.)).max_w(px(910.)).w_full()))
                    .child(design::scroll::bar("research-body", &self.scroll, 0.)));
        }
        design::focus::root(div().track_focus(&self.focus).key_context("Research"))
            .size_full().flex().bg(crate::theme::Theme::window()).font_family(crate::theme::ui_family())
            .text_color(color::foreground()).text_size(px(geo().text)).line_height(px(21.)).child(self.nav(cx)).child(main)
    }
}

fn column() -> Div { div().flex().flex_col().gap(px(14.)) }
fn row() -> Div { div().flex().items_center().gap(px(10.)) }
fn muted(s: impl Into<SharedString>) -> Div { div().text_size(px(geo().text_xs)).line_height(px(19.)).text_color(color::muted_foreground()).child(s.into()) }
fn heading(s: impl Into<SharedString>) -> Div { div().text_size(px(24.)).line_height(px(34.)).font_weight(FontWeight::SEMIBOLD).child(s.into()) }
fn title(s: impl Into<SharedString>) -> Div { div().text_size(px(16.)).line_height(px(24.)).font_weight(FontWeight::SEMIBOLD).child(s.into()) }
fn warning(s: impl Into<SharedString>) -> Div { div().rounded(px(design::R)).bg(color::warning_soft()).text_color(color::warning_foreground()).p(px(12.)).child(s.into()) }
fn field(id: &'static str, input: &Entity<TextField>) -> design::Field {
    design::Field::new(id).flex_1().min_w_0().child(div().flex_1().min_w_0().child(input.clone()))
}

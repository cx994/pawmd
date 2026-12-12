//! Manage library Stickies separately from their local desktop placement.

use crate::app::Workspace;
use crate::design::{Badge, Button, ButtonSize, Card, Field, FieldSize, MenuItem, Popover, Segment, Segmented, Toast, ToastTone, alpha, color, geo, icon};
use crate::input::{TextField, TextFieldEvent};
use crate::settings::tr;
use crate::sticky_note::SlotState;
use crate::sticky_store::{self, StickySource};
use crate::store::Entry;
use crate::ui::{TipExt, TitleBarExt};
use gpui::{prelude::FluentBuilder, *};

const MAX_W: f32 = 860.;
const PAD_X: f32 = 24.;
const GRID_GAP: f32 = 12.;
const MIN_TWO_COL_CARD_W: f32 = 340.;

fn sticky_content_width(viewport_w: f32, sidebar_room: f32) -> f32 {
    ((viewport_w - sidebar_room).clamp(0., MAX_W) - PAD_X * 2.).max(0.)
}

fn sticky_grid_cols(viewport_w: f32, sidebar_room: f32) -> u16 {
    let card_w = (sticky_content_width(viewport_w, sidebar_room) - GRID_GAP) / 2.;
    if card_w < MIN_TWO_COL_CARD_W { 1 } else { 2 }
}

fn clear_if_unchanged(current: &str, submitted: &str) -> bool {
    current == submitted
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StickyFilter {
    #[default]
    All,
    Pinned,
    Unpinned,
}

pub struct StickiesState {
    pub filter: StickyFilter,
    pub(crate) tags: crate::tags_view::TagFilter,
    pub input: Entity<TextField>,
    submitting: bool,
    pub scroll: ScrollHandle,
    pub(crate) more: Option<String>,
    _sub: Subscription,
}

fn title_hint() -> &'static str { tr("输入标题，回车新建便签…", "Type a title, press Enter to create…") }

impl StickiesState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| {
            let mut f = TextField::new(title_hint(), cx);
            f.size = geo().text;
            f.line_height = 20.;
            f
        });
        let sub = cx.subscribe_in(&input, window, |w: &mut Workspace, _field, ev: &TextFieldEvent, window, cx| {
            if matches!(ev, TextFieldEvent::Submit) {
                w.submit_sticky_create(false, window, cx);
            }
        });
        Self { filter: StickyFilter::All, tags: crate::tags_view::TagFilter::new(crate::tags_view::TagFilterPage::Stickies, cx), input, submitting: false, scroll: ScrollHandle::new(), more: None, _sub: sub }
    }
}

fn collection_error(e: anyhow::Error, cx: &mut App) {
    let msg = crate::settings::diagnostic(&e.to_string());
    crate::reminder_service::report_feedback(Toast::new(ToastTone::Error, msg.clone()), msg, false, cx);
}

fn preview_lines(body: &str) -> Vec<String> {
    body.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(3)
        .map(str::to_string)
        .collect()
}

fn todo_progress(entry: &Entry) -> Option<(usize, usize)> {
    let mut total = 0usize;
    let mut done = 0usize;
    for t in &entry.tasks {
        if t.is_todo {
            total += 1;
            if t.done { done += 1; }
        }
    }
    (total > 0).then_some((done, total))
}

/// Reusable sticky note card shell (used by both `View::Stickies` and 组件库).
#[allow(clippy::too_many_arguments)]
pub fn render_sticky_card(
    key: String,
    doc_id: &str,
    title: String,
    lines: Vec<String>,
    is_default: bool,
    source: Option<String>,
    collected: bool,
    progress: Option<(usize, usize)>,
    slot_state: Option<SlotState>,
    is_pinned: bool,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_pin: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    hover_actions: Vec<AnyElement>,
) -> AnyElement {
    let g = geo();
    let dark = crate::theme::dark();
    let (bar_col, card_bg) = crate::sticky_note::sticky_accent(doc_id, dark);
    let row_group = SharedString::from(format!("stk-card-grp-{key}"));
    let has_meta = is_default || source.is_some();

    Card::new(SharedString::from(format!("stk-card-{key}")))
        .group(row_group)
        .bg(color::card().blend(alpha(card_bg, if dark { 0.78 } else { 0.58 })))
        .overflow_hidden()
        .min_h(px(138.))
        .child(div().mx(px(g.card_r)).h(px(2.)).flex_none().rounded_full().bg(alpha(bar_col, if dark { 0.65 } else { 0.72 })))
        .child(
            div()
                .flex_1()
                .w_full()
                .p(px(14.))
                .flex()
                .flex_col()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .id(SharedString::from(format!("stk-open-{key}")))
                                .flex_1()
                                .min_w_0()
                                .cursor_default()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .on_click(on_open)
                                .child(
                                    div()
                                        .w_full()
                                        .truncate()
                                        .text_size(px(15.))
                                        .line_height(px(21.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color::foreground())
                                        .child(title),
                                )
                                .when(has_meta, |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(6.))
                                            .when(is_default, |d| d.child(Badge::chip(tr("Alt+Q 默认", "Alt+Q Default"), 8)))
                                            .when_some(source, |d, src| {
                                                d.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(3.))
                                                        .max_w(px(160.))
                                                        .overflow_hidden()
                                                        .when(collected, |d| d.child(icon("link", 11., color::muted_foreground()).flex_none()))
                                                        .child(Badge::chip(src, 2)),
                                                )
                                            }),
                                    )
                                })
                                .child(if lines.is_empty() {
                                    div()
                                        .text_size(px(g.text_xs))
                                        .line_height(px(18.))
                                        .text_color(color::muted_foreground())
                                        .child(tr("（空白便签，点击打开编辑）", "(Empty sticky — click to edit)"))
                                        .into_any_element()
                                } else {
                                    let mut body = div().flex().flex_col().gap(px(2.));
                                    for line in lines {
                                        body = body.child(
                                            div()
                                                .truncate()
                                                .text_size(px(g.text_xs))
                                                .line_height(px(18.))
                                                .text_color(color::muted_foreground())
                                                .child(line),
                                        );
                                    }
                                    body.into_any_element()
                                }),
                        )
                        .when(!cfg!(target_family = "wasm"), |d| {
                            d.child(
                                Button::ghost(SharedString::from(format!("stk-pin-{key}")))
                                    .sized(ButtonSize::Xs)
                                    .flex_none()
                                    .icon(if is_pinned { "pin-filled" } else { "pin" })
                                    .selected(is_pinned)
                                    .tip(if is_pinned {
                                        tr("取消贴桌面（保留本地文件）", "Unpin from desktop (keeps file)")
                                    } else {
                                        tr("贴到桌面", "Pin to Desktop")
                                    }, None)
                                    .on_click(on_pin),
                            )
                        }),
                )
                .child(
                    div()
                        .pt(px(4.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .when_some(progress, |d, (done, total)| {
                                    d.child(Badge::new(crate::localized_format!("{done}/{total} 待办", "{done}/{total} todos")))
                                })
                                .when_some(slot_state, |d, st| {
                                    d.child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(px(g.text_xs))
                                            .text_color(color::muted_foreground())
                                            .child(icon(st.glyph(), 12., color::muted_foreground()).flex_none())
                                            .child(div().truncate().child(st.label())),
                                    )
                                }),
                        )
                        .child(div().flex_none().flex().items_center().gap(px(2.)).children(hover_actions)),
                ),
        )
        .into_any_element()
}

impl Workspace {
    fn submit_sticky_create(&mut self, pin: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.stickies.submitting { return; }
        let raw = self.stickies.input.read(cx).text.clone();
        let title = raw.trim().to_string();
        let ws_handle = window.window_handle().downcast::<Workspace>();
        self.stickies.submitting = true;
        cx.defer(move |cx| {
            let arg = (!title.is_empty()).then_some(title.as_str());
            let res = sticky_store::create_sticky_note(arg, None, cx).inspect(|id| {
                if pin { crate::sticky_note::pin_to_desktop(id.clone(), cx); }
            });
            if let Some(ws) = ws_handle {
                let _ = ws.update(cx, |w, _, cx| {
                    w.stickies.submitting = false;
                    if res.is_ok() && !raw.is_empty() && clear_if_unchanged(&w.stickies.input.read(cx).text, &raw) {
                        w.stickies.input.update(cx, |f, cx| f.set_text("", cx));
                    }
                    cx.notify();
                });
            }
            if let Err(e) = res {
                let desc = crate::settings::diagnostic(&e.to_string());
                let toast = Toast::new(ToastTone::Error, tr("新建便签失败", "Couldn't create sticky")).description(desc.clone());
                if let Some(ws) = ws_handle {
                    crate::design::toast::show(ws.into(), toast, cx);
                } else {
                    crate::reminder_service::report_feedback(toast, desc, false, cx);
                }
            }
        });
    }

    pub(crate) fn render_stickies_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let g = geo();
        let viewport_w = f32::from(window.viewport_size().width);
        let sidebar_room = self.sidebar_room(window);
        let content_w = sticky_content_width(viewport_w, sidebar_room);
        let grid_cols = sticky_grid_cols(viewport_w, sidebar_room);
        let st = sticky_store::state(cx);
        let entries: &[Entry] = &self.entries;
        let folder_id = sticky_store::find_sticky_folder(entries, &st.folder_id);
        let folder_title = entries
            .iter()
            .find(|e| Some(e.id.as_str()) == folder_id.as_deref())
            .map(|e| fdl_core::model::display_title(&e.title))
            .unwrap_or_else(|| tr("便签", "Sticky Notes").to_string());

        let index = self.sticky_index();
        let tags = self.tag_index();
        let selected = self.stickies.tags.selected.as_deref();
        let all_docs = sticky_store::sticky_docs(entries, &index);
        let has_global_pinned = all_docs.iter().any(|(e, _)| st.is_pinned(&e.id) || st.has_visible_note_capsule(&e.id));
        let docs = all_docs.into_iter()
            .filter(|(e, _)| selected.is_none_or(|k| tags.has(k, &e.id)));
        let (pinned_entries, unpinned): (Vec<_>, Vec<_>) = docs.partition(|(e, _)| st.is_pinned(&e.id) || st.has_visible_note_capsule(&e.id));
        let (folder_docs, collected): (Vec<_>, Vec<_>) = unpinned.into_iter().partition(|(_, source)| *source == StickySource::Folder);
        let pinned_n = pinned_entries.len();
        let unpinned_n = folder_docs.len() + collected.len();
        let total_n = pinned_n + unpinned_n;
        let default = self.store.active_top().and_then(|top| sticky_store::default_sticky_entry(entries, &index, &top, &st));
        let hidden = st.desktop_hidden;
        let filter = self.stickies.filter;

        let reveal_dir = folder_id.as_deref().and_then(|id| self.store.folder_dir(Some(id)));
        let can_reveal = reveal_dir.is_some() && !cfg!(target_family = "wasm");
        let title = tr("便签", "Sticky Notes");
        let folder = format!("{folder_title}/");
        let visibility = if hidden { tr("显示桌面便签", "Show Desktop Stickies") } else { tr("隐藏桌面便签", "Hide Desktop Stickies") };
        let capsule = tr("胶囊", "Capsule");
        // A long folder name or translation must never push an action under the window controls.
        let width = |s: &str, size: f32| {
            let mut style = window.text_style();
            style.font_family = crate::theme::ui_family().into();
            style.font_size = px(size).into();
            f32::from(window.text_system().shape_line(s.to_owned().into(), px(size), &[style.to_run(s.len())], None).width)
        };
        let left = if self.sidebar_open { 28. } else { crate::theme::traffic_lights_w() + 64. };
        let room = viewport_w - sidebar_room - left - crate::ui::header_right_inset() - 12.;
        let actions = if cfg!(target_family = "wasm") { 0. } else {
            width(capsule, g.text) + 34. + if has_global_pinned { width(visibility, g.text) + 42. } else { 0. }
        };
        // Title glyph and gaps, folder button, and a small gap before the actions.
        let compact = width(title, 17.) + width(&folder, g.text_xs) + 80. + actions > room;
        let title_el = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(9.))
            .child(icon("sticky-note", 18., color::foreground()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(17.))
                    .line_height(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color::foreground())
                    .child(title),
            )
            .child(
                Button::ghost("stickies-folder-pill")
                    .sized(ButtonSize::Xs)
                    .no_drag()
                    .icon("folder")
                    .when(!compact, |b| b.label(folder.clone()))
                    .disabled(!can_reveal)
                    .when(can_reveal, |b| {
                        let tip = crate::local_folders::show_in_files();
                        let tip = if compact { format!("{folder} · {tip}") } else { tip.to_string() };
                        b.tip(&tip, None)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                if let Some(dir) = &reveal_dir { cx.reveal_path(dir); }
                            }))
                    }),
            );

        let header = crate::trash::page_header_with(self, title_el, 28., cx)
            .pr(px(crate::ui::header_right_inset() + 12.))
            .child(
                div()
                    .no_drag()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(has_global_pinned && !cfg!(target_family = "wasm"), |d| {
                        d.child(
                            Button::outline("stickies-toggle-vis")
                                .sized(ButtonSize::Tool)
                                .icon(if hidden { "eye-open" } else { SlotState::Hidden.glyph() })
                                .map(|b| if compact { b.tip(visibility, None) } else { b.label(visibility) })
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.defer(move |cx| crate::sticky_note::set_desktop_stickies_hidden(!hidden, cx));
                                })),
                        )
                    })
                    .when(!cfg!(target_family = "wasm"), |d| {
                        d.child(
                            Button::ghost("stickies-capsule-btn")
                                .sized(ButtonSize::Tool)
                                .icon("sticky-note")
                                .when(!compact, |b| b.label(capsule))
                                .tip(tr("显示或隐藏贴边胶囊", "Show or hide edge capsule"), None)
                                .on_click(cx.listener(|_, _, _, cx| cx.defer(crate::sticky_note::toggle))),
                        )
                    }),
            );

        let seg_min = (if crate::settings::english() { 360f32 } else { 320f32 }).min(content_w);
        let seg = Segmented::new().named("stickies-filter")
            .flex_1()
            .min_w(px(seg_min))
            .child(
                Segment::new("sf-all", format!("{} ({total_n})", tr("全部", "All")))
                    .selected(filter == StickyFilter::All)
                    .on_click(cx.listener(|w, _, _, cx| { w.stickies.filter = StickyFilter::All; cx.notify(); })),
            )
            .child(
                Segment::new("sf-pinned", format!("{} ({pinned_n})", tr("已贴桌面", "On Desktop")))
                    .selected(filter == StickyFilter::Pinned)
                    .on_click(cx.listener(|w, _, _, cx| { w.stickies.filter = StickyFilter::Pinned; cx.notify(); })),
            )
            .child(
                Segment::new("sf-unpinned", format!("{} ({unpinned_n})", tr("未贴桌面", "Not on Desktop")))
                    .selected(filter == StickyFilter::Unpinned)
                    .on_click(cx.listener(|w, _, _, cx| { w.stickies.filter = StickyFilter::Unpinned; cx.notify(); })),
            );
        let filter_bar = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(seg)
            .child(self.tag_filter(crate::tags_view::TagFilterPage::Stickies, cx));

        let input_focused = self.stickies.input.read(cx).is_focused(window);
        // Keep both creation choices together when the localized hint needs its own line.
        let input_min = (width(title_hint(), g.text) + 24.).min(content_w);
        let quick_bar = div()
            .w_full()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(8.))
            .child(
                Field::new("stickies-quick-field")
                    .sized(FieldSize::Sm)
                    .focused(input_focused)
                    .flex_1()
                    .min_w(px(input_min))
                    .child(div().flex_1().min_w_0().child(self.stickies.input.clone())),
            )
            .child(div().flex().flex_none().items_center().gap(px(8.))
                .child(
                    Button::primary("stickies-new-only")
                        .sized(ButtonSize::Sm)
                        .icon("plus")
                        .label(tr("新建便签", "New Sticky"))
                        .on_click(cx.listener(|w, _, window, cx| w.submit_sticky_create(false, window, cx))),
                )
                .when(!cfg!(target_family = "wasm"), |d| d.child(
                    Button::outline("stickies-new-pin")
                        .sized(ButtonSize::Sm)
                        .icon("pin")
                        .label(tr("新建并贴桌面", "New & Pin"))
                        .on_click(cx.listener(|w, _, window, cx| w.submit_sticky_create(true, window, cx))),
                )));

        let render_card = |ix: usize, entry: &Entry, source_kind: StickySource, is_pinned: bool, section_tag: &'static str, cx: &mut Context<Self>| -> AnyElement {
            let doc_id = entry.id.clone();
            let title = fdl_core::model::display_title(&entry.title);
            let lines = preview_lines(&entry.body);
            let progress = todo_progress(entry);
            let source = sticky_store::source_label(entries, entry, source_kind);
            let is_external = source_kind == StickySource::Collected;
            let is_default = default.is_some_and(|e| e.id == doc_id);
            let key = format!("{section_tag}-{ix}");
            let row_group = SharedString::from(format!("stk-card-grp-{key}"));

            let id_open = doc_id.clone();
            let id_pin = doc_id.clone();
            let id_focus = doc_id.clone();
            let id_def = doc_id.clone();
            let id_fold = doc_id.clone();
            let mode = st.get_pinned(&doc_id).map(|p| p.mode);
            let slot_st = if st.has_visible_note_capsule(&doc_id) {
                Some(SlotState::Docked)
            } else {
                mode.map(|m| crate::sticky_note::slot_state(m, hidden))
            };
            let id_del = doc_id.clone();

            let mut hover_actions: Vec<AnyElement> = Vec::new();
            if is_pinned && !cfg!(target_family = "wasm") {
                hover_actions.push(
                    Button::ghost(SharedString::from(format!("stk-focus-{key}")))
                        .sized(ButtonSize::Xs)
                        .icon(SlotState::OnDesktop.glyph())
                        .opacity(0.)
                        .group_hover(row_group.clone(), |s| s.opacity(1.))
                        .tip(if mode == Some(sticky_store::StickyDisplayMode::PoppedOut) && !hidden {
                            tr("聚焦桌面便签", "Focus desktop sticky")
                        } else { tr("弹出到桌面", "Pop out to desktop") }, None)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let id = id_focus.clone();
                            cx.defer(move |cx| crate::sticky_note::focus_or_open_sticky(id, cx));
                        }))
                        .into_any_element(),
                );
            }
            if !cfg!(target_family = "wasm") {
                if mode == Some(sticky_store::StickyDisplayMode::PoppedOut) {
                    hover_actions.push(
                        Button::ghost(SharedString::from(format!("stk-fold-{key}")))
                            .sized(ButtonSize::Xs)
                            .icon(SlotState::Docked.glyph())
                            .opacity(0.)
                            .group_hover(row_group.clone(), |s| s.opacity(1.))
                            .tip(tr("折叠为独立胶囊", "Fold into capsule"), None)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let id = id_fold.clone();
                                cx.defer(move |cx| crate::sticky_note::fold_card(&id, cx));
                            }))
                            .into_any_element(),
                    );
                } else {
                    let has_cap = st.has_visible_note_capsule(&doc_id);
                    hover_actions.push(
                        Button::ghost(SharedString::from(format!("stk-cap-{key}")))
                            .sized(ButtonSize::Xs)
                            .icon(SlotState::Docked.glyph())
                            .selected(has_cap)
                            .opacity(0.)
                            .group_hover(row_group.clone(), |s| s.opacity(1.))
                            .tip(if has_cap { tr("打开独立胶囊", "Open capsule") } else { tr("添加为独立胶囊", "Add as capsule") }, None)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let id = id_fold.clone();
                                cx.defer(move |cx| {
                                    if crate::sticky_note::has_note_capsule(&id, cx) {
                                        let cid = sticky_store::note_capsule_id(&id);
                                        crate::sticky_note::open_capsule_preview(&cid, false, true, cx);
                                    } else {
                                        crate::sticky_note::add_note_capsule(&id, None, true, cx);
                                    }
                                });
                            }))
                            .into_any_element(),
                    );
                }
            }
            if !is_default && entry.meta.kind.is_doc() {
                hover_actions.push(
                    Button::ghost(SharedString::from(format!("stk-def-{key}")))
                        .sized(ButtonSize::Xs)
                        .icon("star")
                        .opacity(0.)
                        .group_hover(row_group.clone(), |s| s.opacity(1.))
                        .tip(tr("设为速记默认", "Set Default"), None)
                        .on_click(cx.listener(move |w, _, _, cx| {
                            let id = id_def.clone();
                            let top_changed = w.store.set_active(&id);
                            cx.defer(move |cx| {
                                sticky_store::set_default_sticky_doc(&id, cx);
                                if top_changed { crate::settings::top_switched(cx); }
                                crate::sticky_note::refresh(cx);
                            });
                            w.show_toast(tr("已设为 Alt+Q 速记默认便签", "Set as Alt+Q default sticky"), cx);
                        }))
                        .into_any_element(),
                );
            }
            if is_external {
                let id = doc_id.clone();
                hover_actions.push(Button::ghost(SharedString::from(format!("stk-remove-{key}"))).sized(ButtonSize::Xs)
                    .icon("x").opacity(0.).group_hover(row_group.clone(), |s| s.opacity(1.))
                    .tip(tr("移出便签", "Remove from Stickies"), None)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let id = id.clone();
                        cx.defer(move |cx| match crate::sticky_note::remove_from_stickies(&id, cx) {
                            Ok(()) => {
                                let msg = tr("已移出便签", "Removed from Stickies");
                                let toast = Toast::new(ToastTone::Success, msg).action(tr("撤销", "Undo"), move |_, cx| sticky_store::change_collection(vec![id.clone()], true, cx));
                                crate::reminder_service::report_feedback(toast, msg.into(), false, cx);
                            }
                            Err(e) => collection_error(e, cx),
                        });
                    })).into_any_element());
                let id = doc_id.clone();
                hover_actions.push(Button::ghost(SharedString::from(format!("stk-reveal-{key}"))).sized(ButtonSize::Xs)
                    .icon("folder").opacity(0.).group_hover(row_group.clone(), |s| s.opacity(1.))
                    .tip(tr("在所在文件夹中显示", "Show in containing folder"), None)
                    .on_click(cx.listener(move |w, _, window, cx| {
                        let parent = w.entries.iter().find(|e| e.id == id).and_then(|e| e.meta.parent.clone());
                        if let Some(parent) = parent { w.open(&parent, window, cx); } else { w.open(&id, window, cx); }
                        w.reveal_in_tree(&id);
                    })).into_any_element());
                let id = doc_id.clone();
                let more = self.stickies.more.as_deref() == Some(&id);
                hover_actions.push(div().relative().child(Button::ghost(SharedString::from(format!("stk-more-{key}"))).sized(ButtonSize::Xs).icon("ellipsis")
                    .when(!more, |b| b.opacity(0.).group_hover(row_group.clone(), |s| s.opacity(1.)))
                    .on_click(cx.listener(move |w, _, _, cx| {
                        w.stickies.more = (!more).then(|| id.clone());
                        cx.notify();
                    })))
                    .when(more, |d| d.child(div().absolute().top_full().right_0().mt(px(4.)).child(
                        deferred(anchored().position_mode(AnchoredPositionMode::Local).anchor(Anchor::TopRight).snap_to_window_with_margin(px(crate::design::menu::EDGE)).child(
                            Popover::new("sticky-more").menu().w(px(176.))
                                .on_mouse_down_out(cx.listener(|w, _, _, cx| { w.stickies.more = None; cx.notify(); }))
                                .keyboard(crate::docmenu::on_ws(cx, |w, cx| { w.stickies.more = None; cx.notify(); }))
                                .child(MenuItem::new("sticky-trash").icon("bin").label(tr("移至回收站", "Move to Trash")).destructive(true)
                                    .on_click(cx.listener(move |w, _, _, cx| {
                                        w.stickies.more = None;
                                        w.ask_delete(&id_del, cx);
                                    }))),
                        )).with_priority(2))))
                    .into_any_element());
            } else {
                let id = doc_id.clone();
                hover_actions.push(Button::ghost(SharedString::from(format!("stk-move-{key}"))).sized(ButtonSize::Xs)
                    .icon("folder-input").opacity(0.).group_hover(row_group.clone(), |s| s.opacity(1.))
                    .tip(tr("移出便签夹…", "Move out of Stickies folder…"), None)
                    .on_click(cx.listener(move |w, _, window, cx| w.open_move(vec![id.clone()], window, cx))).into_any_element());
                hover_actions.push(
                    Button::ghost(SharedString::from(format!("stk-del-{key}")))
                        .sized(ButtonSize::Xs)
                        .icon("bin")
                        .opacity(0.)
                        .group_hover(row_group, |s| s.opacity(1.))
                        .tip(tr("移至回收站", "Move to Trash"), None)
                        .on_click(cx.listener(move |w, _, _, cx| {
                            w.ask_delete(&id_del, cx);
                        }))
                        .into_any_element(),
                );
            }

            render_sticky_card(
                key,
                &doc_id,
                title,
                lines,
                is_default,
                source,
                is_external,
                progress,
                slot_st,
                is_pinned,
                cx.listener(move |w, _, window, cx| w.open(&id_open, window, cx)),
                cx.listener(move |_, _, _, cx| {
                    let id = id_pin.clone();
                    cx.defer(move |cx| { crate::sticky_note::toggle_pin_to_desktop(id, cx); });
                }),
                hover_actions,
            )
        };

        let mut sections = div().flex().flex_col().gap(px(20.));
        for (key, title, list, pinned) in [
            ("pin", tr("桌面上", "On Desktop"), pinned_entries, true),
            ("dir", tr("便签夹", "Stickies Folder"), folder_docs, false),
            ("collected", tr("从其他文件夹收录", "Collected from Other Folders"), collected, false),
        ] {
            if (pinned && filter == StickyFilter::Unpinned) || (!pinned && filter == StickyFilter::Pinned) { continue; }
            let n = list.len();
            let mut grid = div().grid().grid_cols(grid_cols).gap(px(GRID_GAP));
            for (ix, (e, source)) in list.into_iter().enumerate() {
                grid = grid.child(render_card(ix, e, source, pinned, key, cx));
            }
            sections = sections.child(div().flex().flex_col().gap(px(10.))
                .child(div().flex().items_center().gap(px(8.)).text_size(px(g.text_xs)).font_weight(FontWeight::SEMIBOLD)
                    .text_color(color::muted_foreground()).child(format!("{title} ({n})"))
                    .when(pinned && hidden && n > 0, |d| d.child(Badge::new(SlotState::Hidden.label()))))
                .when(n > 0, |d| d.child(grid)));
        }
        let empty = match filter { StickyFilter::All => total_n == 0, StickyFilter::Pinned => pinned_n == 0, StickyFilter::Unpinned => unpinned_n == 0 };
        if empty {
            sections = sections.child(Card::new("stk-empty").p(px(20.)).flex().flex_col().items_center().gap(px(8.))
                .child(if selected.is_some() { tr("没有匹配的便签", "No matching stickies") } else if filter == StickyFilter::Pinned { tr("当前没有贴到桌面的便签", "No notes pinned to desktop yet") }
                    else { tr("暂无便签", "No stickies yet") })
                .when(selected.is_none() && folder_id.is_none() && filter != StickyFilter::Pinned, |d| d.child(Button::outline("stk-create-folder")
                    .label(tr("创建便签夹", "Create Stickies Folder"))
                    .on_click(cx.listener(|_, _, _, cx| cx.defer(|cx| {
                        if let Err(e) = sticky_store::ensure_sticky_folder(cx) { collection_error(e, cx); }
                    }))))));
        }

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(crate::theme::Theme::bg_body())
            .child(header)
            .child(
                div()
                    .id("stickies-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.stickies.scroll)
                    .child(
                        div()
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
                            .child(sections),
                    )
                    .child(crate::design::scroll::bar("stickies-scroll", &self.stickies.scroll, 0.)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{clear_if_unchanged, sticky_content_width, sticky_grid_cols};

    #[test]
    fn grid_columns_respect_sidebar_cap_padding_and_gap() {
        assert_eq!(sticky_content_width(1200., 300.), 812.);
        assert_eq!(sticky_grid_cols(1200., 300.), 2);
        // 1040 - 300 = 740 main -> 692 content -> (692 - 12) / 2 = 340 -> 2 cols
        assert_eq!(sticky_grid_cols(1040., 300.), 2);
        // 1039 - 300 = 739 main -> 691 content -> (691 - 12) / 2 = 339.5 < 340 -> 1 col
        assert_eq!(sticky_grid_cols(1039., 300.), 1);
        // Sidebar closed: 740 viewport fits 2 cols, 738 fits 1 col
        assert_eq!(sticky_grid_cols(740., 0.), 2);
        assert_eq!(sticky_grid_cols(738., 0.), 1);
        assert!(clear_if_unchanged("a", "a"));
        assert!(!clear_if_unchanged("b", "a"));
    }
}

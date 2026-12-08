//! Sidebar "便签" management view (`View::Stickies`): manages all sticky notes
//! inside the dedicated `便签/` folder alongside any external documents pinned to
//! the desktop, with one-click pin/unpin to independent floating desktop windows,
//! quick creation, default `Alt+Q` target binding, and group hide/show control.

use crate::app::Workspace;
use crate::design::{Badge, Button, ButtonSize, Card, Field, FieldSize, Segment, Segmented, Toast, ToastTone, alpha, color, geo, icon};
use crate::input::{TextField, TextFieldEvent};
use crate::settings::tr;
use crate::sticky_note::SlotState;
use crate::sticky_store;
use crate::store::Entry;
use crate::ui::{TipExt, TitleBarExt};
use gpui::{prelude::FluentBuilder, *};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StickyFilter {
    #[default]
    All,
    Pinned,
    Unpinned,
}

pub struct StickiesState {
    pub filter: StickyFilter,
    pub input: Entity<TextField>,
    pub scroll: ScrollHandle,
    _sub: Subscription,
}

impl StickiesState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| {
            let mut f = TextField::new(tr("输入标题，回车新建便签…", "Type a title, press Enter to create…"), cx);
            f.size = geo().text;
            f.line_height = 20.;
            f
        });
        let sub = cx.subscribe_in(&input, window, |_w: &mut Workspace, field, ev: &TextFieldEvent, _window, cx| {
            if matches!(ev, TextFieldEvent::Submit) {
                let title = field.read(cx).text.trim().to_string();
                field.update(cx, |f, cx| f.set_text("", cx));
                cx.defer(move |cx| {
                    let arg = (!title.is_empty()).then_some(title.as_str());
                    if let Err(e) = sticky_store::create_sticky_note(arg, None, cx) {
                        let desc = crate::settings::diagnostic(&e.to_string());
                        crate::reminder_service::report_feedback(
                            Toast::new(ToastTone::Error, tr("新建便签失败", "Couldn't create sticky")).description(desc.clone()),
                            desc,
                            false,
                            cx,
                        );
                    }
                });
            }
        });
        Self { filter: StickyFilter::All, input, scroll: ScrollHandle::new(), _sub: sub }
    }
}

/// Number of documents currently pinned to the desktop (for the sidebar badge).
pub fn pinned_count(cx: &App) -> usize {
    sticky_store::with_state(cx, |s| s.pinned.len())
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

    div()
        .id(SharedString::from(format!("stk-card-{key}")))
        .group(row_group)
        .rounded(px(12.))
        .bg(alpha(bar_col, if dark { 0.72 } else { 0.88 }))
        .p(px(1.))
        .pt(px(3.5))
        .flex()
        .flex_col()
        .min_h(px(138.))
        .child(
            div()
                .flex_1()
                .w_full()
                .rounded(px(10.5))
                .bg(card_bg)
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
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(g.text))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(color::foreground())
                                                .child(title),
                                        )
                                        .when(is_default, |d| d.child(Badge::chip(tr("Alt+Q 默认", "Alt+Q Default"), 8)))
                                        .when_some(source, |d, src| d.child(Badge::chip(src, 2))),
                                )
                                .child(if lines.is_empty() {
                                    div()
                                        .text_size(px(g.text_xs))
                                        .text_color(color::muted_foreground())
                                        .child(tr("（空白便签，点击打开编辑）", "(Empty sticky — click to edit)"))
                                        .into_any_element()
                                } else {
                                    let mut body = div().flex().flex_col().gap(px(3.));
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
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when_some(progress, |d, (done, total)| {
                                    d.child(Badge::new(crate::localized_format!("{done}/{total} 待办", "{done}/{total} todos")))
                                })
                                .when_some(slot_state, |d, st| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(px(g.text_xs))
                                            .text_color(color::muted_foreground())
                                            .child(icon(st.glyph(), 12., color::muted_foreground()))
                                            .child(st.label()),
                                    )
                                }),
                        )
                        .child(div().flex().items_center().gap(px(2.)).children(hover_actions)),
                ),
        )
        .into_any_element()
}

impl Workspace {
    pub(crate) fn render_stickies_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let g = geo();
        let st = sticky_store::state(cx);
        let entries: &[Entry] = &self.entries;
        let folder_id = sticky_store::find_sticky_folder(entries, &st.folder_id).unwrap_or_else(|| st.folder_id.clone());
        let folder_title = entries
            .iter()
            .find(|e| e.id == folder_id && e.meta.folder.is_some())
            .map(|e| fdl_core::model::display_title(&e.title))
            .unwrap_or_else(|| tr("便签", "Sticky Notes").to_string());

        let folder_docs = sticky_store::folder_sticky_docs(entries, &folder_id);
        let pinned_entries: Vec<Entry> = st
            .pinned
            .iter()
            .filter_map(|p| entries.iter().find(|e| e.id == p.doc_id && e.meta.folder.is_none()).cloned())
            .collect();
        let unpinned_folder_docs: Vec<Entry> = folder_docs
            .into_iter()
            .filter(|e| !st.is_pinned(&e.id))
            .collect();

        let pinned_n = pinned_entries.len();
        let unpinned_n = unpinned_folder_docs.len();
        let total_n = pinned_n + unpinned_n;
        let hidden = st.desktop_hidden;
        let filter = self.stickies.filter;

        let reveal_dir = (!folder_id.is_empty()).then(|| self.store.folder_dir(Some(&folder_id))).flatten();
        let can_reveal = reveal_dir.is_some() && !cfg!(target_family = "wasm");
        let title_el = div()
            .flex()
            .items_center()
            .gap(px(9.))
            .child(icon("sticky-note", 18., color::foreground()))
            .child(
                div()
                    .text_size(px(17.))
                    .line_height(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color::foreground())
                    .child(tr("便签", "Sticky Notes")),
            )
            .child(
                Button::ghost("stickies-folder-pill")
                    .sized(ButtonSize::Xs)
                    .no_drag()
                    .icon("folder")
                    .label(format!("{folder_title}/"))
                    .disabled(!can_reveal)
                    .when(can_reveal, |b| {
                        b.tip(crate::local_folders::show_in_files(), None)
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
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(pinned_n > 0 && !cfg!(target_family = "wasm"), |d| {
                        d.child(
                            Button::outline("stickies-toggle-vis")
                                .sized(ButtonSize::Tool)
                                .icon(if hidden { "eye-open" } else { SlotState::Hidden.glyph() })
                                .label(if hidden { tr("显示桌面便签", "Show Desktop Stickies") } else { tr("隐藏桌面便签", "Hide Desktop Stickies") })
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
                                .label(tr("胶囊", "Capsule"))
                                .tip(tr("显示或隐藏贴边胶囊", "Show or hide edge capsule"), None)
                                .on_click(cx.listener(|_, _, _, cx| cx.defer(crate::sticky_note::toggle))),
                        )
                    }),
            );

        let seg = Segmented::new().named("stickies-filter")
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
                Segment::new("sf-unpinned", format!("{} ({unpinned_n})", tr("未贴桌面", "In Folder")))
                    .selected(filter == StickyFilter::Unpinned)
                    .on_click(cx.listener(|w, _, _, cx| { w.stickies.filter = StickyFilter::Unpinned; cx.notify(); })),
            );

        let input_focused = self.stickies.input.read(cx).is_focused(window);
        let quick_bar = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Field::new("stickies-quick-field")
                    .sized(FieldSize::Sm)
                    .focused(input_focused)
                    .flex_1()
                    .child(div().flex_1().min_w_0().child(self.stickies.input.clone())),
            )
            .child(
                Button::outline("stickies-new-only")
                    .sized(ButtonSize::Sm)
                    .icon("plus")
                    .label(tr("新建便签", "New Sticky"))
                    .on_click(cx.listener(|w, _, _, cx| {
                        let title = w.stickies.input.read(cx).text.trim().to_string();
                        w.stickies.input.update(cx, |f, cx| f.set_text("", cx));
                        cx.defer(move |cx| {
                            let arg = (!title.is_empty()).then_some(title.as_str());
                            if let Err(e) = sticky_store::create_sticky_note(arg, None, cx) {
                                let desc = crate::settings::diagnostic(&e.to_string());
                                crate::reminder_service::report_feedback(
                                    Toast::new(ToastTone::Error, tr("新建便签失败", "Couldn't create sticky")).description(desc.clone()),
                                    desc,
                                    false,
                                    cx,
                                );
                            }
                        });
                    })),
            )
            .when(!cfg!(target_family = "wasm"), |d| {
                d.child(
                    Button::primary("stickies-new-pin")
                        .sized(ButtonSize::Sm)
                        .icon("pin")
                        .label(tr("新建并贴桌面", "New & Pin"))
                        .on_click(cx.listener(|w, _, _, cx| {
                            let title = w.stickies.input.read(cx).text.trim().to_string();
                            w.stickies.input.update(cx, |f, cx| f.set_text("", cx));
                            cx.defer(move |cx| {
                                let arg = (!title.is_empty()).then_some(title.as_str());
                                match sticky_store::create_sticky_note(arg, None, cx) {
                                    Ok(id) => crate::sticky_note::pin_to_desktop(id, cx),
                                    Err(e) => {
                                        let desc = crate::settings::diagnostic(&e.to_string());
                                        crate::reminder_service::report_feedback(
                                            Toast::new(ToastTone::Error, tr("新建便签失败", "Couldn't create sticky")).description(desc.clone()),
                                            desc,
                                            false,
                                            cx,
                                        );
                                    }
                                }
                            });
                        })),
                )
            });

        let render_card = |ix: usize, entry: Entry, is_pinned: bool, section_tag: &'static str, cx: &mut Context<Self>| -> AnyElement {
            let doc_id = entry.id.clone();
            let title = fdl_core::model::display_title(&entry.title);
            let lines = preview_lines(&entry.body);
            let progress = todo_progress(&entry);
            let source = sticky_store::external_source_label(entries, &entry, &folder_id);
            let is_external = source.is_some();
            let is_default = st.default_doc_id == doc_id;
            let key = format!("{section_tag}-{ix}");
            let row_group = SharedString::from(format!("stk-card-grp-{key}"));

            let id_open = doc_id.clone();
            let id_pin = doc_id.clone();
            let id_focus = doc_id.clone();
            let id_def = doc_id.clone();
            let id_fold = doc_id.clone();
            let mode = st.get_pinned(&doc_id).map(|p| p.mode);
            let slot_st = mode.map(|m| crate::sticky_note::slot_state(m, hidden));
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
            if mode == Some(sticky_store::StickyDisplayMode::PoppedOut) && !cfg!(target_family = "wasm") {
                hover_actions.push(
                    Button::ghost(SharedString::from(format!("stk-fold-{key}")))
                        .sized(ButtonSize::Xs)
                        .icon(SlotState::Docked.glyph())
                        .opacity(0.)
                        .group_hover(row_group.clone(), |s| s.opacity(1.))
                        .tip(tr("收回胶囊", "Dock in capsule"), None)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let id = id_fold.clone();
                            cx.defer(move |cx| crate::sticky_note::fold_card(&id, cx));
                        }))
                        .into_any_element(),
                );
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
                            cx.defer(move |cx| {
                                sticky_store::set_default_sticky_doc(&id, cx);
                                crate::sticky_note::refresh(cx);
                            });
                            w.show_toast(tr("已设为 Alt+Q 速记默认便签", "Set as Alt+Q default sticky"), cx);
                        }))
                        .into_any_element(),
                );
            }
            if !is_external {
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
        let show_pinned = matches!(filter, StickyFilter::All | StickyFilter::Pinned);
        let show_unpinned = matches!(filter, StickyFilter::All | StickyFilter::Unpinned);

        if show_pinned {
            let content_el: AnyElement = if pinned_entries.is_empty() {
                Card::new("stk-pinned-empty")
                    .w_full()
                    .py(px(28.))
                    .px(px(16.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(g.text))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::foreground())
                            .child(tr("当前没有贴到桌面的便签", "No notes pinned to desktop yet")),
                    )
                    .child(
                        div()
                            .text_size(px(g.text_xs))
                            .text_color(color::muted_foreground())
                            .child(tr("点击任意便签或库内文档的「贴到桌面」，即可作为独立便签悬浮在桌面上。", "Click “Pin to Desktop” on any sticky or library document to pin it to your desktop.")),
                    )
                    .into_any_element()
            } else {
                let mut grid = div().grid().grid_cols(2).gap(px(12.));
                for (ix, e) in pinned_entries.into_iter().enumerate() {
                    grid = grid.child(render_card(ix, e, true, "pin", cx));
                }
                grid.into_any_element()
            };
            sections = sections.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(g.text_xs))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color::muted_foreground())
                                    .child(crate::localized_format!("已贴桌面（{pinned_n}）", "On Desktop ({pinned_n})")),
                            )
                            .when(hidden && pinned_n > 0, |d| {
                                d.child(Badge::new(SlotState::Hidden.label()))
                            }),
                    )
                    .child(content_el),
            );
        }

        if show_unpinned {
            let content_el: AnyElement = if unpinned_folder_docs.is_empty() {
                if !show_pinned || pinned_n == 0 {
                    Card::new("stk-folder-empty")
                        .w_full()
                        .py(px(28.))
                        .px(px(16.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(g.text))
                                .text_color(color::muted_foreground())
                                .child(tr("便签目录下暂无未贴出的便签，可在上方快速新建。", "No unpinned stickies in this folder yet. Create one above.")),
                        )
                        .into_any_element()
                } else {
                    div().into_any_element()
                }
            } else {
                let mut grid = div().grid().grid_cols(2).gap(px(12.));
                for (ix, e) in unpinned_folder_docs.into_iter().enumerate() {
                    grid = grid.child(render_card(ix, e, false, "dir", cx));
                }
                grid.into_any_element()
            };
            if unpinned_n > 0 || filter == StickyFilter::Unpinned || pinned_n == 0 {
                sections = sections.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(px(g.text_xs))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color::muted_foreground())
                                .child(crate::localized_format!("{folder_title}/ 目录内未贴出（{unpinned_n}）", "In {folder_title}/ ({unpinned_n})")),
                        )
                        .child(content_el),
                );
            }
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
                            .max_w(px(860.))
                            .mx_auto()
                            .px(px(28.))
                            .pt(px(12.))
                            .pb(px(48.))
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(seg)
                            .child(quick_bar)
                            .child(sections),
                    )
                    .child(crate::design::scroll::bar("stickies-scroll", &self.stickies.scroll, 0.)),
            )
            .into_any_element()
    }
}

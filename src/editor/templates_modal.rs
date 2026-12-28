//! Note template picker & editor dialog (`SlashKind::Template`, `InsertTemplate`).
//! Uses `crate::design` components strictly and persists per-library custom
//! templates in `<library_root>/.pawmd/templates.json` with credential leak guard.

use super::view::Editor;
use crate::design::{Badge, Button, ButtonSize, Dialog, Field, color, scrim};
use crate::editor_ui::icon;
use crate::input::{TextField, TextFieldEvent};
use fdl_core::templates::{
    CustomTemplate, MAX_CUSTOM_TEMPLATES, MAX_TEMPLATE_BODY_CHARS, MAX_TEMPLATE_NAME_CHARS, TemplateError,
    builtin_templates, expand_template_vars, guard_credentials, load_custom_templates, new_template_id,
    save_custom_templates, validate_template_body, validate_template_name,
};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::path::PathBuf;

pub(super) enum TemplatesView {
    Home,
    Edit {
        editing_id: Option<String>,
        name_field: Entity<TextField>,
        body_field: Entity<TextField>,
        error: Option<String>,
        _subs: Vec<Subscription>,
    },
}

pub(super) struct TemplatesModal {
    pub library_root: PathBuf,
    pub custom: Vec<CustomTemplate>,
    pub corrupt_error: Option<String>,
    pub status_error: Option<String>,
    pub confirm_delete: Option<(String, String)>,
    pub view: TemplatesView,
}

impl Editor {
    fn template_library_root(&self) -> PathBuf {
        self.library_root.clone().unwrap_or_else(crate::store::Store::settings_dir)
    }

    pub(super) fn open_templates_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return self.read_only_toast(cx);
        }
        self.close_html_webviews(window, cx);
        self.menu = None;
        self.slash = None;
        let root = self.template_library_root();
        let zh = !crate::settings::english();
        let (custom, corrupt_error) = match load_custom_templates(&root) {
            Ok(list) => (list, None),
            Err(err) => (vec![], Some(err.message(zh))),
        };
        self.templates_modal = Some(TemplatesModal {
            library_root: root,
            custom,
            corrupt_error,
            status_error: None,
            confirm_delete: None,
            view: TemplatesView::Home,
        });
        cx.notify();
    }

    pub(super) fn close_templates_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.templates_modal.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub(super) fn templates_modal_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.templates_modal.as_mut() else { return };
        match m.view {
            TemplatesView::Edit { .. } => {
                m.view = TemplatesView::Home;
                m.status_error = None;
                cx.notify();
            }
            TemplatesView::Home => {
                if m.confirm_delete.take().is_some() {
                    cx.notify();
                } else {
                    self.close_templates_modal(window, cx);
                }
            }
        }
    }

    fn open_template_editor(
        &mut self,
        editing_id: Option<String>,
        initial_name: String,
        initial_body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name_field = cx.new(|cx| {
            let mut f = TextField::new(
                crate::settings::tr("模板名称（最多 64 字）", "Template name (up to 64 chars)"),
                cx,
            );
            f.max_len = Some(MAX_TEMPLATE_NAME_CHARS);
            f.text = initial_name;
            f
        });
        let body_field = cx.new(|cx| {
            let mut f = TextField::new(
                crate::settings::tr(
                    "输入 Markdown 模板正文（支持 {{date}}、{{month}}、{{time}}）…",
                    "Markdown template body (supports {{date}}, {{month}}, {{time}})…",
                ),
                cx,
            );
            f.multiline = true;
            f.wrap = true;
            f.mono = true;
            f.text = initial_body;
            f
        });
        let subs = [name_field.clone(), body_field.clone()]
            .into_iter()
            .map(|f| {
                cx.subscribe_in(&f, window, |e, _, ev: &TextFieldEvent, window, cx| match ev {
                    TextFieldEvent::Cancel => e.templates_modal_escape(window, cx),
                    TextFieldEvent::Changed => {
                        if let Some(m) = e.templates_modal.as_mut()
                            && let TemplatesView::Edit { error, .. } = &mut m.view
                        {
                            *error = None;
                        }
                        cx.notify();
                    }
                    _ => {}
                })
            })
            .collect();
        let focus_target = name_field.read(cx).focus_handle(cx);
        if let Some(m) = self.templates_modal.as_mut() {
            m.confirm_delete = None;
            m.status_error = None;
            m.view = TemplatesView::Edit { editing_id, name_field, body_field, error: None, _subs: subs };
        }
        window.focus(&focus_target, cx);
        cx.notify();
    }

    fn current_selection_or_doc_markdown(&self) -> (String, String) {
        let cells = self.core.cell_sel.is_some();
        let whole = !cells && !self.core.in_block_mode() && self.core.sel.is_collapsed();
        let blocks = if cells {
            self.core.selected_cells_content()
        } else if whole {
            self.core.doc.blocks.clone()
        } else {
            self.core.selected_blocks_content()
        };
        let md = crate::markdown::clipboard(None, &blocks, &crate::store::Store::active_dir())
            .trim()
            .to_string();
        let title = self
            .core
            .doc
            .title
            .plain_text()
            .trim()
            .chars()
            .take(MAX_TEMPLATE_NAME_CHARS)
            .collect::<String>();
        (title, md)
    }

    fn insert_template_body(&mut self, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            self.close_templates_modal(window, cx);
            return self.read_only_toast(cx);
        }
        let zh = !crate::settings::english();
        match self.core.insert_template_markdown(body, crate::time::now()) {
            Ok(ids) => {
                self.templates_modal = None;
                if !ids.is_empty() {
                    self.changed(window, cx);
                }
                window.focus(&self.focus, cx);
                cx.notify();
            }
            Err(err) => {
                if let Some(m) = self.templates_modal.as_mut() {
                    m.status_error = Some(err.message(zh));
                }
                cx.notify();
            }
        }
    }

    fn save_editing_template(&mut self, cx: &mut Context<Self>) {
        let zh = !crate::settings::english();
        let Some(m) = self.templates_modal.as_mut() else { return };
        if m.corrupt_error.is_some() {
            return;
        }
        let (editing_id, raw_name, raw_body) = match &m.view {
            TemplatesView::Edit { editing_id, name_field, body_field, .. } => (
                editing_id.clone(),
                name_field.read(cx).text.clone(),
                body_field.read(cx).text.clone(),
            ),
            TemplatesView::Home => return,
        };
        let name = match validate_template_name(&raw_name) {
            Ok(v) => v,
            Err(e) => {
                if let TemplatesView::Edit { error, .. } = &mut m.view {
                    *error = Some(e.message(zh));
                }
                return cx.notify();
            }
        };
        let body = match validate_template_body(&raw_body) {
            Ok(v) => v,
            Err(e) => {
                if let TemplatesView::Edit { error, .. } = &mut m.view {
                    *error = Some(e.message(zh));
                }
                return cx.notify();
            }
        };

        let mut next = m.custom.clone();
        let now = crate::time::now();
        if let Some(id) = editing_id {
            if let Some(slot) = next.iter_mut().find(|t| t.id == id) {
                slot.name = name;
                slot.body = body;
                slot.updated = now;
            } else {
                next.push(CustomTemplate { id, name, body, updated: now });
            }
        } else {
            next.push(CustomTemplate { id: new_template_id(), name, body, updated: now });
        }

        match save_custom_templates(&m.library_root, &m.custom, &next) {
            Ok(saved) => {
                m.custom = saved;
                m.status_error = None;
                m.view = TemplatesView::Home;
                cx.notify();
            }
            Err(err) => {
                let msg = err.message(zh);
                if matches!(err, TemplateError::CorruptStorage(_)) {
                    m.corrupt_error = Some(msg.clone());
                }
                if let TemplatesView::Edit { error, .. } = &mut m.view {
                    *error = Some(msg);
                }
                cx.notify();
            }
        }
    }

    fn delete_custom_template(&mut self, id: &str, cx: &mut Context<Self>) {
        let zh = !crate::settings::english();
        let Some(m) = self.templates_modal.as_mut() else { return };
        if m.corrupt_error.is_some() {
            return;
        }
        let next: Vec<CustomTemplate> = m.custom.iter().filter(|t| t.id != id).cloned().collect();
        match save_custom_templates(&m.library_root, &m.custom, &next) {
            Ok(saved) => {
                m.custom = saved;
                m.confirm_delete = None;
                m.status_error = None;
                cx.notify();
            }
            Err(err) => {
                let msg = err.message(zh);
                if matches!(err, TemplateError::CorruptStorage(_)) {
                    m.corrupt_error = Some(msg.clone());
                }
                m.status_error = Some(msg);
                cx.notify();
            }
        }
    }

    pub(super) fn render_templates_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.templates_modal.as_ref()?;
        let zh = !crate::settings::english();
        let corrupt = m.corrupt_error.is_some();

        let dialog = match &m.view {
            TemplatesView::Home => {
                let builtins = builtin_templates();
                let custom = m.custom.clone();
                let custom_count = custom.len();
                let confirm_delete = m.confirm_delete.clone();
                let corrupt_err = m.corrupt_error.clone();
                let status_err = m.status_error.clone();

                let builtin_grid = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::muted_foreground())
                            .child(crate::settings::tr("内置模板", "Built-in Templates")),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(2)
                            .gap(px(8.))
                            .children(builtins.iter().enumerate().map(|(i, b)| {
                                let body = b.body(zh);
                                div()
                                    .id(("tpl-builtin", i))
                                    .p(px(10.))
                                    .rounded(px(crate::design::R))
                                    .border_1()
                                    .border_color(color::border())
                                    .bg(color::background())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color::accent()).border_color(color::ring()))
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(icon(b.icon, 15., color::primary()))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(color::foreground())
                                                    .child(b.name(zh)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .line_height(px(16.))
                                            .text_color(color::muted_foreground())
                                            .child(b.desc(zh)),
                                    )
                                    .on_click(cx.listener(move |e, _, window, cx| {
                                        e.insert_template_body(body, window, cx);
                                    }))
                            })),
                    );

                let custom_header = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color::muted_foreground())
                                    .child(crate::settings::tr("自定义模板", "Custom Templates")),
                            )
                            .child(Badge::outline(format!("{custom_count}/{MAX_CUSTOM_TEMPLATES}"))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                Button::outline("tpl-create-from-note")
                                    .sized(ButtonSize::Xs)
                                    .disabled(corrupt || custom_count >= MAX_CUSTOM_TEMPLATES)
                                    .label(crate::settings::tr("将选区/当前笔记存为模板", "Save Selection / Note as Template"))
                                    .on_click(cx.listener(|e, _, window, cx| {
                                        let (title, md) = e.current_selection_or_doc_markdown();
                                        e.open_template_editor(None, title, md, window, cx);
                                    })),
                            )
                            .child(
                                Button::primary("tpl-create")
                                    .sized(ButtonSize::Xs)
                                    .disabled(corrupt || custom_count >= MAX_CUSTOM_TEMPLATES)
                                    .label(crate::settings::tr("新建模板", "New Template"))
                                    .on_click(cx.listener(|e, _, window, cx| {
                                        e.open_template_editor(None, String::new(), String::new(), window, cx);
                                    })),
                            ),
                    );

                let custom_body: AnyElement = if corrupt_err.is_some() {
                    div()
                        .p(px(10.))
                        .rounded(px(crate::design::R))
                        .border_1()
                        .border_color(color::destructive())
                        .bg(color::destructive_soft())
                        .text_size(px(12.))
                        .text_color(color::destructive())
                        .child(crate::settings::tr(
                            "自定义模板文件损坏或版本不兼容，为保护原数据已暂停修改。",
                            "Custom template file could not be read; editing is disabled to preserve existing data.",
                        ))
                        .into_any_element()
                } else if custom.is_empty() {
                    div()
                        .py(px(16.))
                        .px(px(12.))
                        .rounded(px(crate::design::R))
                        .border_1()
                        .border_color(color::border())
                        .text_size(px(12.))
                        .text_color(color::muted_foreground())
                        .child(crate::settings::tr(
                            "还没有自定义模板。可点击「新建模板」或将当前选区/笔记保存为模板。",
                            "No custom templates yet. Create one or save your current selection/note.",
                        ))
                        .into_any_element()
                } else {
                    div()
                        .id("tpl-custom-list")
                        .max_h(px(210.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(custom.into_iter().enumerate().map(|(idx, tpl)| {
                            let id_edit = tpl.id.clone();
                            let name_edit = tpl.name.clone();
                            let body_edit = tpl.body.clone();
                            let name_dup = if zh { format!("{} 副本", tpl.name) } else { format!("{} Copy", tpl.name) };
                            let body_dup = tpl.body.clone();
                            let id_del = tpl.id.clone();
                            let name_del = tpl.name.clone();
                            let body_ins = tpl.body.clone();
                            let preview_line = tpl
                                .body
                                .lines()
                                .map(str::trim)
                                .find(|l| !l.is_empty())
                                .unwrap_or("")
                                .chars()
                                .take(56)
                                .collect::<String>();
                            div()
                                .id(("tpl-custom-row", idx))
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(crate::design::R))
                                .border_1()
                                .border_color(color::border())
                                .bg(color::background())
                                .hover(|s| s.bg(color::accent()))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id(("tpl-custom-insert", idx))
                                        .flex_1()
                                        .min_w_0()
                                        .cursor_pointer()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(color::foreground())
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(tpl.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(color::muted_foreground())
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(preview_line),
                                        )
                                        .on_click(cx.listener(move |e, _, window, cx| {
                                            e.insert_template_body(&body_ins, window, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.))
                                        .flex_none()
                                        .child(
                                            Button::ghost(("tpl-edit", idx))
                                                .sized(ButtonSize::Xs)
                                                .icon("pen-line")
                                                .on_click(cx.listener(move |e, _, window, cx| {
                                                    e.open_template_editor(
                                                        Some(id_edit.clone()),
                                                        name_edit.clone(),
                                                        body_edit.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::ghost(("tpl-dup", idx))
                                                .sized(ButtonSize::Xs)
                                                .icon("copy")
                                                .disabled(custom_count >= MAX_CUSTOM_TEMPLATES)
                                                .on_click(cx.listener(move |e, _, window, cx| {
                                                    let trimmed: String = name_dup.chars().take(MAX_TEMPLATE_NAME_CHARS).collect();
                                                    e.open_template_editor(None, trimmed, body_dup.clone(), window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::ghost(("tpl-del", idx))
                                                .sized(ButtonSize::Xs)
                                                .icon("bin")
                                                .on_click(cx.listener(move |e, _, _, cx| {
                                                    if let Some(m) = e.templates_modal.as_mut() {
                                                        m.confirm_delete = Some((id_del.clone(), name_del.clone()));
                                                    }
                                                    cx.notify();
                                                })),
                                        ),
                                )
                        }))
                        .into_any_element()
                };

                Dialog::new("templates-dialog")
                    .w(px(580.))
                    .title(crate::settings::tr("插入模板", "Insert Template"))
                    .description(crate::settings::tr(
                        "在光标处或选区末尾插入，保留原文且可单步撤销（支持 {{date}} 等日期变量）。",
                        "Inserts at caret or selection end without overwriting existing text; single-step undoable (supports {{date}}, {{time}}).",
                    ))
                    .closable(cx.listener(|e, _, window, cx| e.close_templates_modal(window, cx)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(builtin_grid)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(custom_header)
                                    .child(custom_body)
                                    .when_some(confirm_delete, |col, (del_id, del_name)| {
                                        let prompt = if zh {
                                            format!("确认删除「{del_name}」？已插入笔记的内容不会改变。")
                                        } else {
                                            format!("Delete \"{del_name}\"? Content already inserted into notes will not change.")
                                        };
                                        col.child(
                                            div()
                                                .p(px(10.))
                                                .rounded(px(crate::design::R))
                                                .border_1()
                                                .border_color(color::destructive())
                                                .bg(color::destructive_soft())
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.))
                                                .child(div().flex_1().text_size(px(12.)).text_color(color::foreground()).child(prompt))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(6.))
                                                        .flex_none()
                                                        .child(
                                                            Button::outline("tpl-del-cancel")
                                                                .sized(ButtonSize::Xs)
                                                                .label(crate::settings::tr("取消", "Cancel"))
                                                                .on_click(cx.listener(|e, _, _, cx| {
                                                                    if let Some(m) = e.templates_modal.as_mut() {
                                                                        m.confirm_delete = None;
                                                                    }
                                                                    cx.notify();
                                                                })),
                                                        )
                                                        .child(
                                                            Button::destructive("tpl-del-confirm")
                                                                .sized(ButtonSize::Xs)
                                                                .label(crate::settings::tr("确认删除", "Delete"))
                                                                .on_click(cx.listener(move |e, _, _, cx| {
                                                                    e.delete_custom_template(&del_id, cx);
                                                                })),
                                                        ),
                                                ),
                                        )
                                    })
                                    .when_some(status_err, |col, err| {
                                        col.child(div().text_size(px(12.)).text_color(color::destructive()).child(err))
                                    }),
                            ),
                    )
                    .footer(
                        div().flex().justify_end().child(
                            Button::outline("tpl-close")
                                .label(crate::settings::tr("关闭", "Close"))
                                .on_click(cx.listener(|e, _, window, cx| e.close_templates_modal(window, cx))),
                        ),
                    )
            }
            TemplatesView::Edit { editing_id, name_field, body_field, error, .. } => {
                let is_edit = editing_id.is_some();
                let body_text = body_field.read(cx).text.clone();
                let name_text = name_field.read(cx).text.clone();
                let char_count = body_text.chars().count();
                let expanded = expand_template_vars(&body_text, crate::time::now());
                let preview_blocks = if expanded.trim().is_empty() {
                    vec![]
                } else {
                    fdl_core::paste::markdown_to_blocks(
                        &expanded,
                        fdl_core::paste::Off { file: true, alt: self.markdown, ..Default::default() },
                    )
                };
                let first_preview = preview_blocks
                    .first()
                    .map(|b| b.text.plain_text())
                    .unwrap_or_default()
                    .chars()
                    .take(48)
                    .collect::<String>();
                let preview_summary = if preview_blocks.is_empty() {
                    crate::settings::tr("输入正文后可预览解析块数与日期展开效果。", "Type Markdown body to preview block count & date expansion.").to_string()
                } else if zh {
                    if first_preview.is_empty() {
                        format!("预览：将插入 {} 个块", preview_blocks.len())
                    } else {
                        format!("预览：将插入 {} 个块 · 首行「{}」", preview_blocks.len(), first_preview)
                    }
                } else if first_preview.is_empty() {
                    format!("Preview: {} block(s) to insert", preview_blocks.len())
                } else {
                    format!("Preview: {} block(s) · \"{}\"", preview_blocks.len(), first_preview)
                };
                let live_guard_err = guard_credentials(&name_text)
                    .and_then(|()| guard_credentials(&body_text))
                    .err()
                    .map(|k| TemplateError::CredentialLeak(k).message(zh));
                let display_error = error.clone().or(live_guard_err);
                let bf_for_clip = body_field.clone();

                Dialog::new("templates-edit-dialog")
                    .w(px(580.))
                    .title(if is_edit {
                        crate::settings::tr("编辑自定义模板", "Edit Custom Template")
                    } else {
                        crate::settings::tr("新建自定义模板", "New Custom Template")
                    })
                    .description(crate::settings::tr(
                        "支持标准 Markdown 语法与 {{date}}、{{month}}、{{time}}、{{datetime}} 变量；保存时自动拦截疑似密钥与凭据。",
                        "Supports Markdown and {{date}}, {{month}}, {{time}}, {{datetime}}; automatically blocks API keys and secrets on save.",
                    ))
                    .closable(cx.listener(|e, _, window, cx| e.close_templates_modal(window, cx)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(Field::new("tpl-name-field").child(name_field.clone()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(
                                                Button::outline("tpl-paste-clip")
                                                    .sized(ButtonSize::Xs)
                                                    .label(crate::settings::tr("从剪贴板填入", "Paste from Clipboard"))
                                                    .on_click(cx.listener(move |e, _, window, cx| {
                                                        let text = crate::clipboard::read_text_or_html(cx);
                                                        if let Some(clip) = text.filter(|s| !s.trim().is_empty()) {
                                                            let norm = clip.replace("\r\n", "\n").replace('\r', "\n");
                                                            bf_for_clip.update(cx, |f, cx| f.set_text(&norm, cx));
                                                            let fh = bf_for_clip.read(cx).focus_handle(cx);
                                                            window.focus(&fh, cx);
                                                            if let Some(m) = e.templates_modal.as_mut()
                                                                && let TemplatesView::Edit { error, .. } = &mut m.view
                                                            {
                                                                *error = None;
                                                            }
                                                        } else if let Some(m) = e.templates_modal.as_mut()
                                                            && let TemplatesView::Edit { error, .. } = &mut m.view
                                                        {
                                                            *error = Some(crate::settings::tr("剪贴板中没有文本内容", "Clipboard has no text").into());
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(Badge::new("{{date}}"))
                                            .child(Badge::new("{{month}}"))
                                            .child(Badge::new("{{time}}")),
                                    )
                                    .child(Badge::outline(format!("{char_count}/{MAX_TEMPLATE_BODY_CHARS}"))),
                            )
                            .child(
                                div()
                                    .id("tpl-body-scroll")
                                    .h(px(180.))
                                    .rounded(px(crate::design::R))
                                    .border_1()
                                    .border_color(color::border())
                                    .bg(color::field())
                                    .p(px(8.))
                                    .overflow_y_scroll()
                                    .child(body_field.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(color::muted_foreground())
                                    .child(preview_summary),
                            )
                            .when_some(display_error, |col, err| {
                                col.child(div().text_size(px(12.)).text_color(color::destructive()).child(err))
                            }),
                    )
                    .footer(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                Button::outline("tpl-back")
                                    .label(crate::settings::tr("返回列表", "Back"))
                                    .on_click(cx.listener(|e, _, _, cx| {
                                        if let Some(m) = e.templates_modal.as_mut() {
                                            m.view = TemplatesView::Home;
                                            m.status_error = None;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::primary("tpl-save")
                                    .label(crate::settings::tr("保存模板", "Save Template"))
                                    .on_click(cx.listener(|e, _, _, cx| {
                                        e.save_editing_template(cx);
                                    })),
                            ),
                    )
            }
        };

        Some(
            scrim()
                .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .child(dialog)
                .into_any_element(),
        )
    }
}

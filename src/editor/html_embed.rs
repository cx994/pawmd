//! Embedded HTML block UI (`BlockKind::HtmlEmbed`), static preview queue,
//! in-place interactive WebView2 lifecycle, insert dialog (local file / paste
//! source / reuse existing report), visual region picker (click & adjust to
//! parent), script authorization confirmation, and `BlockKind::SlideBreak` UI.

use super::core::{Pos, Selection};
use super::render::{Env, R};
use super::view::{Editor, EditorEvent};
use crate::design::{Badge, Button, ButtonSize, Dialog, Field, color, scrim};
use crate::editor_theme::{self as theme, Theme};
use crate::editor_ui::icon;
use crate::html_webview::{self, InteractiveView, PickerNode, PickerView};
use crate::input::{TextField, TextFieldEvent};
use crate::model::{Align, Block, BlockId, BlockKind, HtmlEmbed, RichText};
use crate::store::Store;
use fdl_core::html_embed::{HtmlCandidate, PrepareError, extract_candidates, check_selector};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const MAX_PREVIEW_ENTRIES: usize = 64;

#[derive(Clone, Debug)]
enum PreviewStatus {
    Pending,
    Ready(PathBuf),
    Error(String),
}

struct PreviewJob {
    epoch: u64,
    block_id: BlockId,
    key: String,
    path: PathBuf,
    sha256: Arc<str>,
    html_bytes: Arc<[u8]>,
    selector: Option<String>,
    width: u32,
    height: u32,
    allow_scripts: bool,
    out_path: PathBuf,
}

pub(super) struct ActiveInteractive {
    pub epoch: u64,
    pub block_id: BlockId,
    pub src: String,
    pub selector: Option<String>,
    pub path: PathBuf,
    pub sha256: Arc<str>,
    pub allow_scripts: bool,
    pub view: Option<InteractiveView>,
    pub error: Option<String>,
}

pub(super) struct InsertHtmlModal {
    pub mode_paste: bool,
    pub name_field: Entity<TextField>,
    pub source_field: Entity<TextField>,
    pub selector_field: Entity<TextField>,
    pub label_field: Entity<TextField>,
    pub existing: Vec<(String, String)>,
    pub error: Option<String>,
    _subs: Vec<Subscription>,
}

pub(super) struct RegionPickerModal {
    pub epoch: u64,
    pub block_id: BlockId,
    pub path: PathBuf,
    pub selector_field: Entity<TextField>,
    pub label_field: Entity<TextField>,
    pub chain: Vec<PickerNode>,
    pub chain_idx: usize,
    pub candidates: Vec<HtmlCandidate>,
    pub view: Option<PickerView>,
    pub visual_requested: bool,
    pub box_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub error: Option<String>,
    _subs: Vec<Subscription>,
}

pub(super) struct ScriptConfirmModal {
    pub block_id: BlockId,
    pub path: PathBuf,
    pub name: String,
    pub sha256: String,
    pub activate_after: bool,
}

#[derive(Default)]
pub(super) struct HtmlEmbedUi {
    previews: RefCell<HashMap<String, PreviewStatus>>,
    queue: RefCell<VecDeque<PreviewJob>>,
    pub(super) needed_keys: RefCell<HashSet<String>>,
    worker_running: bool,
    epoch: u64,
    pub(super) active: Option<ActiveInteractive>,
    pub(super) boxes: Rc<RefCell<HashMap<BlockId, Bounds<Pixels>>>>,
    pub(super) viewport: Rc<RefCell<Option<Bounds<Pixels>>>>,
    /// Bottom height resize drag: `(block_id, start_y, start_h, current_h)`.
    pub(super) resize: Option<(BlockId, f32, f32, f32)>,
    pub(super) insert_modal: Option<InsertHtmlModal>,
    pub(super) picker_modal: Option<RegionPickerModal>,
    pub(super) script_confirm: Option<ScriptConfirmModal>,
    poll_running: bool,
}

impl HtmlEmbedUi {
    pub fn new() -> Self { Self::default() }

    pub fn has_modal(&self) -> bool {
        self.insert_modal.is_some() || self.picker_modal.is_some() || self.script_confirm.is_some()
    }

    pub fn bump_epoch_and_clear_queue(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.queue.borrow_mut().clear();
        // Requeue unfinished previews when the note is shown again.
        self.previews.borrow_mut().retain(|_, st| matches!(st, PreviewStatus::Ready(_)));
    }

    pub fn invalidate_previews(&mut self) {
        self.bump_epoch_and_clear_queue();
        self.previews.borrow_mut().clear();
    }

    pub fn clear_caches(&mut self) {
        html_webview::invalidate_html_cache(None);
        self.invalidate_previews();
    }
}

/// Resolve an `HtmlEmbed::src` strictly inside the active library's managed
/// `.assets` directory (only `.html`/`.htm`, no external paths, traversal,
/// UNC/device paths, or symlinks/reparse points).
pub fn resolve_embed_path(src: &str) -> Option<PathBuf> {
    crate::store::html_embed_path(src)
}

/// Copy a user-selected local `.html`/`.htm` file into `.assets/files/<uuid>/<name>`
/// using a strictly bounded read (`HTML_EMBED_MAX_BYTES`).
pub fn import_html_file(src: &Path) -> Result<(String, String), String> {
    if !fdl_core::store::is_html_extension(src) {
        return Err(crate::settings::tr("仅支持嵌入 .html 或 .htm 文件", "Only .html or .htm files can be embedded").into());
    }
    let meta = std::fs::metadata(src).map_err(|e| format!("无法读取文件：{e}"))?;
    if !meta.is_file() {
        return Err("所选路径不是文件".into());
    }
    if meta.len() > fdl_core::store::HTML_EMBED_MAX_BYTES {
        return Err(crate::settings::tr("HTML 文件超过 16 MB 大小限制", "HTML file exceeds the 16 MB size limit").into());
    }
    let bytes = fdl_core::store::read_bounded(src, fdl_core::store::HTML_EMBED_MAX_BYTES)
        .map_err(|e| format!("读取 HTML 文件失败：{e}"))?;
    let orig_name = src.file_name().and_then(|s| s.to_str()).unwrap_or("embed.html");
    let safe_name = fdl_core::store::sanitize_html_filename(orig_name);
    let dir = Store::assets_dir().join("files").join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建附件目录失败：{e}"))?;
    let dest = dir.join(&safe_name);
    std::fs::write(&dest, &bytes).map_err(|e| format!("写入 HTML 文件失败：{e}"))?;
    Ok((dest.to_string_lossy().to_string(), safe_name))
}

/// Save pasted HTML source into `.assets/files/<uuid>/<name>.html` (size-bounded).
pub fn save_pasted_html(name_hint: &str, source: &str) -> Result<(String, String), String> {
    if source.trim().is_empty() {
        return Err(crate::settings::tr("HTML 源码不能为空", "HTML source cannot be empty").into());
    }
    if source.len() as u64 > fdl_core::store::HTML_EMBED_MAX_BYTES {
        return Err(crate::settings::tr("HTML 源码超过 16 MB 大小限制", "HTML source exceeds the 16 MB size limit").into());
    }
    let name = fdl_core::store::sanitize_html_filename(name_hint);
    let dir = Store::assets_dir().join("files").join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建附件目录失败：{e}"))?;
    let dest = dir.join(&name);
    std::fs::write(&dest, source.as_bytes()).map_err(|e| format!("写入 HTML 附件失败：{e}"))?;
    Ok((dest.to_string_lossy().to_string(), name))
}

impl R<'_> {
    /// Dedicated slide break marker (`BlockKind::SlideBreak`), visually distinct
    /// from regular horizontal rules (`---`).
    pub(super) fn slide_break(&self, b: &Block, cx: &mut Context<Editor>) -> AnyElement {
        let id = b.id;
        let slide_no = fdl_core::slides::slide_number_of_break(&self.ed.core.doc, id).unwrap_or(2);
        let slide_idx = slide_no.saturating_sub(1);
        let selected = self.selected.contains(&id)
            || (!self.ghost && self.ed.core.sel.is_collapsed() && self.ed.core.sel.head.block == id);
        let line_color = if selected { Theme::primary() } else { color::border() };
        let badge_text = crate::localized_format!("演示分页 · 第 {} 页", "Slide Break · Slide {}", slide_no);
        div()
            .id(("slide-break", id.0))
            .w_full()
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().flex_1().h(px(1.)).border_b_1().border_dashed().border_color(line_color))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(3.))
                    .rounded_full()
                    .border_1()
                    .border_color(if selected { Theme::primary() } else { color::border() })
                    .bg(color::muted())
                    .text_size(px(11.5))
                    .text_color(if selected { Theme::primary() } else { color::muted_foreground() })
                    .child(icon("columns-2", 12., if selected { Theme::primary() } else { color::muted_foreground() }))
                    .child(badge_text)
                    .when(!self.ghost, |d| {
                        d.child(
                            Button::ghost(("slide-play", id.0))
                                .sized(ButtonSize::Xs)
                                .label(crate::settings::tr("从此页放映", "Present here"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(EditorEvent::StartPresentation(slide_idx));
                                })),
                        )
                    }),
            )
            .child(div().flex_1().h(px(1.)).border_b_1().border_dashed().border_color(line_color))
            .into_any_element()
    }

    /// Embedded HTML block (`BlockKind::HtmlEmbed`): static cached PNG preview
    /// by default, live interactive sandboxed WebView2 on demand.
    pub(super) fn html_embed(&self, b: &Block, h: &HtmlEmbed, env: Env, cx: &mut Context<Editor>) -> AnyElement {
        let ed = self.ed;
        let id = b.id;
        let width = if env.width > 0. { env.width } else { ed.content_width() };
        let dragging_h = ed.html_embed.resize.filter(|r| r.0 == id).map(|r| r.3);
        let frame_h = dragging_h
            .or(h.height)
            .unwrap_or(HtmlEmbed::DEFAULT_HEIGHT)
            .clamp(HtmlEmbed::MIN_HEIGHT, HtmlEmbed::MAX_HEIGHT);
        let is_active = !self.ghost && ed.html_embed.active.as_ref().is_some_and(|a| a.block_id == id);
        let selected = self.selected.contains(&id)
            || (!self.ghost && !ed.core.in_block_mode() && ed.core.sel.is_collapsed() && ed.core.sel.head.block == id);

        let path = resolve_embed_path(&h.src);
        let inspected = path
            .as_deref()
            .map(|p| html_webview::inspect_cached(p, h.selector.as_deref()));
        let (cached, prepare_err) = match inspected {
            Some(Ok(info)) => {
                let err = info.selector_err.clone();
                (Some(info), err)
            }
            Some(Err(err)) => (None, Some(err)),
            None => (None, None),
        };
        let sha256 = cached.as_ref().map(|c| c.sha256.clone());
        let has_scripts = cached.as_ref().is_some_and(|c| c.has_scripts);
        let scripts_allowed = match (&path, &sha256) {
            (Some(p), Some(sha)) => html_webview::is_script_trusted(p, sha),
            _ => false,
        };

        let runtime = html_webview::runtime();
        // Resolve or queue static preview PNG when not in active interactive mode.
        let preview_state: Option<PreviewStatus> = if self.ghost {
            None
        } else if let (Some(p), Some(info), None) = (&path, &cached, &prepare_err) {
            if runtime.available() {
                let key = html_webview::cache_key(
                    p,
                    &info.sha256,
                    h.selector.as_deref(),
                    width.round().max(280.) as u32,
                    frame_h.round().max(160.) as u32,
                    scripts_allowed,
                    false,
                );
                ed.html_embed.needed_keys.borrow_mut().insert(key.clone());
                let existing = ed.html_embed.previews.borrow().get(&key).cloned();
                match existing {
                    Some(st) => Some(st),
                    None => {
                        if let Some(png) = html_webview::existing_preview(&key, p, info, h.selector.as_deref(), scripts_allowed) {
                            let st = PreviewStatus::Ready(png);
                            let mut map = ed.html_embed.previews.borrow_mut();
                            if map.len() >= MAX_PREVIEW_ENTRIES { map.clear(); }
                            map.insert(key, st.clone());
                            Some(st)
                        } else {
                            let mut q = ed.html_embed.queue.borrow_mut();
                            let mut map = ed.html_embed.previews.borrow_mut();
                            // Drop obsolete queued jobs for this block (e.g. pre-resize widths).
                            q.retain(|j| {
                                let drop_it = j.block_id == id || j.key == key;
                                if drop_it && matches!(map.get(&j.key), Some(PreviewStatus::Pending)) {
                                    map.remove(&j.key);
                                }
                                !drop_it
                            });
                            if map.len() >= MAX_PREVIEW_ENTRIES { map.clear(); }
                            map.insert(key.clone(), PreviewStatus::Pending);
                            drop(map);
                            q.push_back(PreviewJob {
                                epoch: ed.html_embed.epoch,
                                block_id: id,
                                key: key.clone(),
                                path: p.clone(),
                                sha256: info.sha256.clone(),
                                html_bytes: info.bytes.clone(),
                                selector: h.selector.clone(),
                                width: width.round().max(280.) as u32,
                                height: frame_h.round().max(160.) as u32,
                                allow_scripts: scripts_allowed,
                                out_path: html_webview::cached_preview_path(&key),
                            });
                            Some(PreviewStatus::Pending)
                        }
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        let border = if is_active || selected { Theme::primary() } else { color::border() };
        let boxes = ed.html_embed.boxes.clone();
        let content_recorder = (!self.ghost).then(|| {
            canvas(move |bounds, _, _| { boxes.borrow_mut().insert(id, bounds); }, |_, _, _, _| {})
                .absolute()
                .inset_0()
        });

        let header_title = h.header_title();
        let sel_badge_text = match h.selector.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None => crate::settings::tr("整页", "Full page").to_string(),
        };
        let show_sel_badge = sel_badge_text != header_title;

        let header = div()
            .w_full()
            .px(px(10.))
            .py(px(6.))
            .border_b_1()
            .border_color(color::border())
            .bg(color::muted())
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("braces", 14., Theme::primary()))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Theme::text())
                            .child(header_title),
                    )
                    .when(show_sel_badge, |d| d.child(Badge::outline(sel_badge_text)))
                    .when(has_scripts, |d| {
                        let label = if scripts_allowed {
                            crate::settings::tr("受限脚本已授权", "Restricted scripts on")
                        } else {
                            crate::settings::tr("无脚本", "Scripts off")
                        };
                        let badge = if scripts_allowed { Badge::primary(label) } else { Badge::new(label) };
                        d.child(badge)
                    }),
            )
            .when(!self.ghost, |d| {
                let can_interact = path.is_some() && cached.is_some() && prepare_err.is_none() && runtime.available();
                let path_for_script = path.clone();
                let sha_for_script = sha256.clone();
                let name_for_script = h.name.clone();
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when(can_interact && has_scripts && path_for_script.is_some() && sha_for_script.is_some(), |row| {
                            let p = path_for_script.unwrap();
                            let sha = sha_for_script.unwrap().to_string();
                            if scripts_allowed {
                                row.child(
                                    Button::ghost(("html-revoke", id.0))
                                        .sized(ButtonSize::Xs)
                                        .label(crate::settings::tr("禁用脚本", "Disable JS"))
                                        .on_click(cx.listener(move |e, _, window, cx| {
                                            e.revoke_html_scripts(id, &p, &sha, window, cx);
                                        })),
                                )
                            } else {
                                row.child(
                                    Button::ghost(("html-trust", id.0))
                                        .sized(ButtonSize::Xs)
                                        .label(crate::settings::tr("允许脚本", "Allow JS"))
                                        .on_click(cx.listener(move |e, _, _, cx| {
                                            e.prompt_html_script_trust(id, p.clone(), name_for_script.clone(), sha.clone(), false, cx);
                                        })),
                                )
                            }
                        })
                        .when(path.is_some() && cached.is_some(), |row| {
                            row.child(
                                Button::ghost(("html-region", id.0))
                                    .sized(ButtonSize::Xs)
                                    .label(crate::settings::tr("选区", "Region"))
                                    .on_click(cx.listener(move |e, _, window, cx| {
                                        e.open_html_region_picker(id, window, cx);
                                    })),
                            )
                        })
                        .when(can_interact, |row| {
                            if is_active {
                                row.child(
                                    Button::primary(("html-leave", id.0))
                                        .sized(ButtonSize::Xs)
                                        .label(crate::settings::tr("退出交互 (Esc)", "Done (Esc)"))
                                        .on_click(cx.listener(move |e, _, window, cx| {
                                            e.deactivate_html_embed(window, cx);
                                        })),
                                )
                            } else {
                                row.child(
                                    Button::outline(("html-interact", id.0))
                                        .sized(ButtonSize::Xs)
                                        .label(crate::settings::tr("交互", "Interact"))
                                        .on_click(cx.listener(move |e, _, window, cx| {
                                            e.activate_html_embed(id, window, cx);
                                        })),
                                )
                            }
                        }),
                )
            });

        let body: AnyElement = if path.is_none() {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .px(px(16.))
                .text_size(px(13.))
                .text_color(Theme::danger())
                .child(crate::settings::tr(
                    "HTML 附件不可用或不在当前笔记库受管理附件目录内（仅允许库内 .html/.htm）",
                    "HTML attachment is unavailable or outside this library's managed .assets directory (only local .html/.htm attachments are allowed)",
                ))
                .child(div().text_size(px(11.5)).text_color(Theme::text_caption()).child(h.src.clone()))
                .into_any_element()
        } else if let Some(err) = &prepare_err {
            let msg = match err {
                PrepareError::SelectorNotFound(sel) => crate::localized_format!(
                    "未找到选区「{}」——为避免误展示整个报告，已停止渲染。请点击「选区」重新选择。",
                    "Selector \"{}\" not found — rendering halted instead of showing the entire report. Click Region to re-pick.",
                    sel
                ),
                PrepareError::InvalidSelector(sel) => crate::localized_format!(
                    "CSS 选择器无效：「{}」。请点击「选区」修正。",
                    "Invalid CSS selector: \"{}\". Click Region to fix.",
                    sel
                ),
                PrepareError::SourceTooLarge(_) => crate::settings::tr(
                    "HTML 附件超过 16 MB 安全大小限制，已停止解析与渲染。",
                    "HTML attachment exceeds the 16 MB safety limit; parsing and rendering halted.",
                ).into(),
                PrepareError::NestingTooDeep(max) => crate::localized_format!(
                    "HTML 嵌套层级超过安全上限（{} 层），已停止解析与渲染。",
                    "HTML nesting depth exceeds the safety limit ({} levels); parsing and rendering halted.",
                    max
                ),
                PrepareError::EmptySource => crate::settings::tr("HTML 附件内容为空或无法读取", "HTML attachment is empty or unreadable").into(),
            };
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .px(px(20.))
                .text_size(px(13.))
                .text_color(Theme::danger())
                .child(msg)
                .into_any_element()
        } else if is_active {
            let err_msg = ed.html_embed.active.as_ref().and_then(|a| a.error.clone());
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(Theme::bg_body())
                .text_size(px(12.5))
                .text_color(if err_msg.is_some() { Theme::danger() } else { Theme::text_caption() })
                .child(err_msg.unwrap_or_else(|| {
                    crate::settings::tr("交互网页加载中… 按 Esc 退出交互", "Loading interactive HTML… Press Esc to leave").into()
                }))
                .into_any_element()
        } else {
            match preview_state {
                Some(PreviewStatus::Ready(png)) => div()
                    .id(("html-preview-click", id.0))
                    .size_full()
                    .relative()
                    .bg(Theme::bg_body())
                    .cursor_pointer()
                    .child(img(png).w_full().h_full().object_fit(ObjectFit::Contain))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |e, _, window, cx| {
                        cx.stop_propagation();
                        e.activate_html_embed(id, window, cx);
                    }))
                    .into_any_element(),
                Some(PreviewStatus::Error(err)) => html_webview::static_view(id.0, path.as_deref().unwrap(), cached.as_ref().unwrap(), h.selector.as_deref(), Some(err)),
                Some(PreviewStatus::Pending) => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(Theme::text_caption())
                    .child(crate::settings::tr("正在生成静态预览…", "Rendering static preview…"))
                    .into_any_element(),
                None if !self.ghost && let (Some(p), Some(info)) = (&path, &cached) =>
                    html_webview::static_view(id.0, p, info, h.selector.as_deref(), None),
                None => div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .px(px(16.))
                    .text_size(px(12.5))
                    .text_color(Theme::text_caption())
                    .child(h.display_label())
                    .child(crate::settings::tr(
                        "当前平台以安全只读摘要模式保留 HTML 嵌入与选区",
                        "HTML embed and selector preserved safely in summary fallback on this platform",
                    ))
                    .into_any_element(),
            }
        };

        let resize_bar = (!self.ghost).then(|| {
            div()
                .id(("html-resize", id.0))
                .w_full()
                .h(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorStyle::ResizeUpDown)
                .border_t_1()
                .border_color(color::border())
                .bg(color::muted())
                .child(div().w(px(36.)).h(px(3.)).rounded_full().bg(color::border()))
                .on_mouse_down(MouseButton::Left, cx.listener(move |e, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if ev.click_count >= 2 {
                        e.set_html_embed_height(id, None, window, cx);
                        return;
                    }
                    e.html_embed.resize = Some((id, f32::from(ev.position.y), frame_h, frame_h));
                    cx.notify();
                }))
        });

        let card = div()
            .id(("html-embed-card", id.0))
            .relative()
            .w_full()
            .rounded(px(crate::design::R))
            .border_1()
            .border_color(border)
            .bg(crate::theme::raised(Theme::bg_body()))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(frame_h))
                    .overflow_hidden()
                    .child(body)
                    .children(content_recorder),
            )
            .children(resize_bar)
            .when(dragging_h.is_some(), |d| {
                let (a, b) = (cx.weak_entity(), cx.weak_entity());
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = a.update(cx, |e, cx| e.drag_html_embed_height(f32::from(ev.position.y), cx));
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = b.update(cx, |e, cx| e.end_html_embed_height(window, cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            });

        div()
            .w_full()
            .flex()
            .font_family(theme::DOC_UI_FONT)
            .map(|d| match b.align {
                Align::Left | Align::Justify => d.justify_start(),
                Align::Center => d.justify_center(),
                Align::Right => d.justify_end(),
            })
            .child(card)
            .into_any_element()
    }
}

impl Editor {
    /// Pump queued static HTML preview jobs sequentially (one ephemeral offscreen
    /// WebView2 at a time) and sync live interactive/picker WebView2 bounds.
    pub(super) fn sync_html_embeds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 1. Drain preview queue one job at a time (skipping stale epochs, revoked-script jobs, or off-screen/pre-resize keys).
        if !self.html_embed.worker_running {
            let cur_epoch = self.html_embed.epoch;
            let next_job = {
                let needed = self.html_embed.needed_keys.borrow();
                let mut q = self.html_embed.queue.borrow_mut();
                let mut map = self.html_embed.previews.borrow_mut();
                let mut picked = None;
                while let Some(job) = q.pop_front() {
                    if job.epoch != cur_epoch
                        || (!needed.is_empty() && !needed.contains(&job.key))
                        || (job.allow_scripts && !html_webview::is_script_trusted(&job.path, &job.sha256))
                    {
                        if matches!(map.get(&job.key), Some(PreviewStatus::Pending)) {
                            map.remove(&job.key);
                        }
                        continue;
                    }
                    picked = Some(job);
                    break;
                }
                picked
            };
            if let Some(job) = next_job {
                self.html_embed.worker_running = true;
                cx.spawn_in(window, async move |this, cx| {
                    let res = html_webview::render_preview(
                        job.html_bytes,
                        job.selector,
                        job.width,
                        job.height,
                        job.allow_scripts,
                        false,
                        job.out_path,
                        cx,
                    )
                    .await;
                    let _ = this.update_in(cx, |e, window, cx| {
                        e.html_embed.worker_running = false;
                        let trust_ok = !job.allow_scripts || html_webview::is_script_trusted(&job.path, &job.sha256);
                        if job.epoch == e.html_embed.epoch && trust_ok {
                            let st = match res {
                                Ok(p) => PreviewStatus::Ready(p),
                                Err(err) => PreviewStatus::Error(err),
                            };
                            let mut map = e.html_embed.previews.borrow_mut();
                            if map.len() >= MAX_PREVIEW_ENTRIES { map.clear(); }
                            map.insert(job.key, st);
                        }
                        e.sync_html_embeds(window, cx);
                        cx.notify();
                        window.refresh();
                    });
                })
                .detach();
            }
        }

        // 2. If active interactive block was deleted, modified, selector changed, script revoked, or occluded, close/hide cleanly.
        let occluded = self.menu.is_some()
            || self.slash.is_some()
            || self.find.is_some()
            || self.html_embed.has_modal()
            || self.board_block_open()
            || self.table_block_open();
        let mut stale_reason: Option<&'static str> = None;
        let mut close_active = false;
        if let Some(active) = &self.html_embed.active {
            let cur_embed = match self.core.block(active.block_id).map(|b| &b.kind) {
                Some(BlockKind::HtmlEmbed(h)) => Some(h),
                _ => None,
            };
            if let Some(h) = cur_embed {
                if h.src != active.src
                    || h.selector != active.selector
                    || resolve_embed_path(&h.src).as_deref() != Some(active.path.as_path())
                    || (active.allow_scripts && !html_webview::is_script_trusted(&active.path, &active.sha256))
                {
                    close_active = true;
                } else {
                    match html_webview::inspect_cached(&active.path, active.selector.as_deref()) {
                        Ok(info) if info.sha256 == active.sha256 && info.selector_err.is_none() => {}
                        _ => {
                            close_active = true;
                            stale_reason = Some(if active.allow_scripts {
                                crate::settings::tr("HTML 文件内容已变化，已自动撤回脚本授权并退出交互", "HTML content changed; scripts were revoked and interaction closed")
                            } else {
                                crate::settings::tr("HTML 文件已变化，已关闭过期交互视图", "HTML attachment changed; closed stale interactive view")
                            });
                        }
                    }
                }
            } else {
                close_active = true;
            }
            if close_active {
                self.deactivate_html_embed(window, cx);
                if let Some(msg) = stale_reason {
                    self.toast(msg, cx);
                }
            } else if let Some(view) = &active.view {
                if view.take_escape_requested() {
                    self.deactivate_html_embed(window, cx);
                } else if occluded {
                    view.hide();
                } else if let (Some(content), Some(clip)) = (
                    self.html_embed.boxes.borrow().get(&active.block_id).copied(),
                    *self.html_embed.viewport.borrow(),
                ) {
                    view.sync_bounds(content, clip, window.scale_factor(), true);
                } else {
                    view.hide();
                }
            }
        }

        // 3. Sync picker modal WebView2 bounds & poll picked elements.
        let mut picker_esc = false;
        let mut picker_picked = None;
        if let Some(picker) = &self.html_embed.picker_modal
            && let Some(view) = &picker.view
        {
            if view.take_escape_requested() {
                picker_esc = true;
            } else {
                picker_picked = view.poll_picked();
                if let Some(bounds) = *picker.box_bounds.borrow() {
                    view.sync_bounds(bounds, window.scale_factor(), true);
                }
            }
        }
        if picker_esc {
            self.close_html_region_picker(window, cx);
        } else if let Some(chain) = picker_picked {
            self.apply_picker_chain(chain, cx);
        }

        // 4. Lightweight timer while a WebView2 is live so Esc / picker clicks respond immediately.
        let needs_poll = self.html_embed.active.as_ref().is_some_and(|a| a.view.is_some())
            || self.html_embed.picker_modal.as_ref().is_some_and(|p| p.view.is_some());
        if needs_poll && !self.html_embed.poll_running {
            self.html_embed.poll_running = true;
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(45)).await;
                    let keep = this
                        .update_in(cx, |e, window, cx| {
                            let active_live = e.html_embed.active.as_ref().is_some_and(|a| a.view.is_some());
                            let picker_live = e.html_embed.picker_modal.as_ref().is_some_and(|p| p.view.is_some());
                            if !active_live && !picker_live {
                                e.html_embed.poll_running = false;
                                return false;
                            }
                            let esc_active = e.html_embed.active.as_ref().and_then(|a| a.view.as_ref()).is_some_and(|v| v.take_escape_requested());
                            if esc_active {
                                e.deactivate_html_embed(window, cx);
                                return true;
                            }
                            let esc_picker = e.html_embed.picker_modal.as_ref().and_then(|p| p.view.as_ref()).is_some_and(|v| v.take_escape_requested());
                            if esc_picker {
                                e.close_html_region_picker(window, cx);
                                return true;
                            }
                            if let Some(chain) = e.html_embed.picker_modal.as_ref().and_then(|p| p.view.as_ref()).and_then(|v| v.poll_picked()) {
                                e.apply_picker_chain(chain, cx);
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// Close any live interactive or picker WebView2 and cancel stale queued preview jobs
    /// (called on note switch, entering presentation mode, closing window, or pressing Esc).
    pub fn close_html_webviews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.html_embed.bump_epoch_and_clear_queue();
        self.deactivate_html_embed(window, cx);
        self.close_html_region_picker(window, cx);
    }

    pub fn close_html_modals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_modal = self.html_embed.insert_modal.take().is_some()
            | self.html_embed.script_confirm.take().is_some();
        self.close_html_region_picker(window, cx);
        if had_modal {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub fn has_active_html_embed(&self) -> bool {
        self.html_embed.active.is_some()
    }

    pub(super) fn activate_html_embed(&mut self, id: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        if !html_webview::runtime().available() {
            self.toast(html_webview::runtime().message(), cx);
            return;
        }
        // Always tear down any existing interactive WebView2 first (at most one live per window).
        self.deactivate_html_embed(window, cx);
        let Some(BlockKind::HtmlEmbed(embed)) = self.core.kind_of(id).cloned() else { return };
        let Some(path) = resolve_embed_path(&embed.src) else {
            self.toast(crate::settings::tr("HTML 附件不可用或不在库内受管理目录中", "HTML attachment is unavailable or outside this library"), cx);
            return;
        };
        let Ok(info) = html_webview::inspect_cached(&path, embed.selector.as_deref()) else {
            self.toast(crate::settings::tr("无法读取 HTML 附件", "Failed to read HTML attachment"), cx);
            return;
        };
        if info.selector_err.is_some() {
            self.toast(crate::settings::tr("当前选区无效或未匹配元素", "Selected CSS region is invalid or missing"), cx);
            return;
        }
        let allow_scripts = html_webview::is_script_trusted(&path, &info.sha256);
        let parent_hwnd = crate::printing::parent_of(window);
        let epoch = self.html_embed.epoch;
        let sha256 = info.sha256.clone();
        self.html_embed.active = Some(ActiveInteractive {
            epoch,
            block_id: id,
            src: embed.src.clone(),
            selector: embed.selector.clone(),
            path: path.clone(),
            sha256: sha256.clone(),
            allow_scripts,
            view: None,
            error: None,
        });
        cx.notify();

        let selector = embed.selector.clone();
        let bytes = info.bytes;
        let check_path = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = InteractiveView::open(parent_hwnd, bytes, selector, allow_scripts, false, cx).await;
            let _ = this.update_in(cx, |e, window, cx| {
                let trust_ok = !allow_scripts || html_webview::is_script_trusted(&check_path, &sha256);
                let still_same = e.html_embed.epoch == epoch
                    && trust_ok
                    && e.html_embed.active.as_ref().is_some_and(|a| {
                        a.epoch == epoch && a.block_id == id && a.sha256 == sha256 && a.allow_scripts == allow_scripts
                    });
                if !still_same {
                    if let Ok(mut v) = res {
                        v.close(parent_hwnd);
                    }
                    return;
                }
                match res {
                    Ok(view) => {
                        if let (Some(content), Some(clip)) = (
                            e.html_embed.boxes.borrow().get(&id).copied(),
                            *e.html_embed.viewport.borrow(),
                        ) {
                            view.sync_bounds(content, clip, window.scale_factor(), true);
                            view.focus_webview();
                        }
                        if let Some(a) = e.html_embed.active.as_mut() {
                            a.view = Some(view);
                        }
                    }
                    Err(err) => {
                        if let Some(a) = e.html_embed.active.as_mut() {
                            a.error = Some(err);
                        }
                    }
                }
                e.sync_html_embeds(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn deactivate_html_embed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut active) = self.html_embed.active.take() {
            let parent_hwnd = crate::printing::parent_of(window);
            if let Some(mut v) = active.view.take() {
                v.close(parent_hwnd);
            }
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn drag_html_embed_height(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some(r) = self.html_embed.resize.as_mut() else { return };
        r.3 = (r.2 + (y - r.1)).clamp(HtmlEmbed::MIN_HEIGHT, HtmlEmbed::MAX_HEIGHT);
        cx.notify();
    }

    fn end_html_embed_height(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, _, h0, h)) = self.html_embed.resize.take() else { return };
        if (h - h0).abs() < 2. {
            cx.notify();
            return;
        }
        self.set_html_embed_height(id, Some(h.round()), window, cx);
    }

    fn set_html_embed_height(&mut self, id: BlockId, height: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(BlockKind::HtmlEmbed(mut h)) = self.core.kind_of(id).cloned() else { return };
        h.height = height;
        if self.core.set_html_embed(id, h) {
            self.changed_preserving_viewport(window, cx);
        }
        cx.notify();
    }

    // ---- Script Authorization (content-hash bound) ----

    fn prompt_html_script_trust(
        &mut self,
        block_id: BlockId,
        path: PathBuf,
        name: String,
        sha256: String,
        activate_after: bool,
        cx: &mut Context<Self>,
    ) {
        self.html_embed.script_confirm = Some(ScriptConfirmModal { block_id, path, name, sha256, activate_after });
        cx.notify();
    }

    fn confirm_html_script_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.html_embed.script_confirm.take() else { return };
        html_webview::set_script_trusted(&m.path, &m.sha256, true);
        self.html_embed.invalidate_previews();
        let was_active = self.html_embed.active.as_ref().is_some_and(|a| a.block_id == m.block_id);
        if was_active || m.activate_after {
            self.activate_html_embed(m.block_id, window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        self.toast(crate::settings::tr("已为当前内容的 HTML 附件启用受限脚本", "Enabled restricted scripts for this HTML content"), cx);
        cx.notify();
    }

    fn revoke_html_scripts(&mut self, _id: BlockId, path: &Path, sha256: &str, window: &mut Window, cx: &mut Context<Self>) {
        html_webview::set_script_trusted(path, sha256, false);
        self.html_embed.invalidate_previews();
        if self.html_embed.active.as_ref().is_some_and(|a| a.path == path || a.allow_scripts) {
            self.deactivate_html_embed(window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        self.toast(crate::settings::tr("已禁用该 HTML 附件的脚本", "Disabled scripts for this HTML attachment"), cx);
        cx.notify();
    }

    // ---- Insert HTML Modal (local file / paste source / reuse in note) ----

    pub(super) fn open_insert_html_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_html_webviews(window, cx);
        self.menu = None;
        self.slash = None;
        let name_field = cx.new(|cx| {
            let mut f = TextField::new(crate::settings::tr("文件名，例如 chart.html", "File name, e.g. chart.html"), cx);
            f.text = "report.html".into();
            f
        });
        let source_field = cx.new(|cx| {
            let mut f = TextField::new(crate::settings::tr("粘贴完整自包含 HTML 源码…", "Paste self-contained HTML source…"), cx);
            f.multiline = true;
            f.wrap = true;
            f.mono = true;
            f
        });
        let selector_field = cx.new(|cx| {
            TextField::new(crate::settings::tr("可选 CSS 选择器（如 #fig-1c），留空嵌入整页", "Optional CSS selector (e.g. #fig-1c); empty = full page"), cx)
        });
        let label_field = cx.new(|cx| {
            TextField::new(crate::settings::tr("可选标题 / 区域名称", "Optional region label"), cx)
        });
        let subs = [name_field.clone(), source_field.clone(), selector_field.clone(), label_field.clone()]
            .into_iter()
            .map(|f| {
                cx.subscribe_in(&f, window, |e, _, ev: &TextFieldEvent, window, cx| {
                    if matches!(ev, TextFieldEvent::Cancel) {
                        e.close_html_modals(window, cx);
                    }
                })
            })
            .collect();
        // Collect unique HTML attachments already embedded in this document for 1-click reuse.
        let mut existing: Vec<(String, String)> = vec![];
        self.core.doc.for_each_block(|b| {
            if let BlockKind::HtmlEmbed(h) = &b.kind
                && !h.src.is_empty()
                && resolve_embed_path(&h.src).is_some()
                && !existing.iter().any(|(s, _)| s == &h.src)
            {
                existing.push((h.src.clone(), h.name.clone()));
            }
        });
        self.html_embed.insert_modal = Some(InsertHtmlModal {
            mode_paste: false,
            name_field,
            source_field,
            selector_field,
            label_field,
            existing,
            error: None,
            _subs: subs,
        });
        cx.notify();
    }

    fn insert_html_block(&mut self, src: String, name: String, selector: Option<String>, label: Option<String>, open_picker: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut embed = HtmlEmbed::new(src, name);
        embed.selector = selector.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        embed.label = label.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let nid = self.core.insert_block(Block::new(BlockKind::HtmlEmbed(embed), RichText::default()));
        let after = self.core.ensure_paragraph_after(nid);
        self.core.sel = Selection::caret(Pos::new(after, 0));
        self.html_embed.insert_modal = None;
        self.changed(window, cx);
        if open_picker {
            self.open_html_region_picker(nid, window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    fn pick_local_html_file(&mut self, open_picker: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (sel, lbl) = self
            .html_embed
            .insert_modal
            .as_ref()
            .map(|m| (m.selector_field.read(cx).text.clone(), m.label_field.read(cx).text.clone()))
            .unwrap_or_default();
        if let Some(picked) = crate::devtools::take_pick().and_then(|v| v.into_iter().next()) {
            match import_html_file(&picked) {
                Ok((src, name)) => self.insert_html_block(src, name, Some(sel), Some(lbl), open_picker, window, cx),
                Err(err) => {
                    if let Some(m) = self.html_embed.insert_modal.as_mut() { m.error = Some(err); }
                    cx.notify();
                }
            }
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(crate::settings::tr("选择本地 HTML 文件", "Choose a local HTML file").into()),
            extensions: Some(vec!["html".into(), "htm".into()]),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(p) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |e, window, cx| match import_html_file(&p) {
                Ok((src, name)) => e.insert_html_block(src, name, Some(sel), Some(lbl), open_picker, window, cx),
                Err(err) => {
                    if let Some(m) = e.html_embed.insert_modal.as_mut() { m.error = Some(err); }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn submit_pasted_html(&mut self, open_picker: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &self.html_embed.insert_modal else { return };
        let name = m.name_field.read(cx).text.clone();
        let src_text = m.source_field.read(cx).text.clone();
        let sel = m.selector_field.read(cx).text.clone();
        let lbl = m.label_field.read(cx).text.clone();
        match save_pasted_html(&name, &src_text) {
            Ok((src, saved_name)) => self.insert_html_block(src, saved_name, Some(sel), Some(lbl), open_picker, window, cx),
            Err(err) => {
                if let Some(m) = self.html_embed.insert_modal.as_mut() { m.error = Some(err); }
                cx.notify();
            }
        }
    }

    // ---- Visual Region Picker Modal ----

    pub(super) fn open_html_region_picker(&mut self, id: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_html_webviews(window, cx);
        let Some(BlockKind::HtmlEmbed(embed)) = self.core.kind_of(id).cloned() else { return };
        let Some(path) = resolve_embed_path(&embed.src) else {
            self.toast(crate::settings::tr("HTML 附件不可用或不在库内受管理目录中", "HTML attachment is unavailable or outside this library"), cx);
            return;
        };
        let Ok(info) = html_webview::inspect_cached(&path, None) else {
            self.toast(crate::settings::tr("无法读取或解析 HTML 附件", "Failed to read or parse HTML attachment"), cx);
            return;
        };
        let raw = String::from_utf8_lossy(&info.bytes);
        let candidates = extract_candidates(&raw);
        let init_sel = embed.selector.clone().unwrap_or_default();
        let init_lbl = embed.label.clone().unwrap_or_default();
        let selector_field = cx.new(|cx| {
            let mut f = TextField::new(crate::settings::tr("CSS 选择器（留空 = 整页）", "CSS selector (empty = full page)"), cx);
            f.text = init_sel.clone();
            f
        });
        let label_field = cx.new(|cx| {
            let mut f = TextField::new(crate::settings::tr("显示名称（可选）", "Display label (optional)"), cx);
            f.text = init_lbl;
            f
        });
        let subs = [selector_field.clone(), label_field.clone()]
            .into_iter()
            .map(|f| {
                cx.subscribe_in(&f, window, |e, _, ev: &TextFieldEvent, window, cx| {
                    if matches!(ev, TextFieldEvent::Cancel) {
                        e.close_html_region_picker(window, cx);
                    }
                })
            })
            .collect();
        let box_bounds = Rc::new(RefCell::new(None));
        let epoch = self.html_embed.epoch;
        self.html_embed.picker_modal = Some(RegionPickerModal {
            epoch,
            block_id: id,
            path: path.clone(),
            selector_field,
            label_field,
            chain: vec![],
            chain_idx: 0,
            candidates,
            view: None,
            visual_requested: html_webview::runtime().available(),
            box_bounds: box_bounds.clone(),
            error: None,
            _subs: subs,
        });
        cx.notify();

        if html_webview::runtime().available() {
            let parent_hwnd = crate::printing::parent_of(window);
            let initial_sel = embed.selector.clone();
            let bytes = info.bytes;
            cx.spawn_in(window, async move |this, cx| {
                let res = PickerView::open(parent_hwnd, bytes, initial_sel, cx).await;
                let _ = this.update_in(cx, |e, window, cx| {
                    let same = e.html_embed.epoch == epoch
                        && e.html_embed.picker_modal.as_ref().is_some_and(|p| p.epoch == epoch && p.block_id == id);
                    if !same {
                        if let Ok(mut v) = res { v.close(parent_hwnd); }
                        return;
                    }
                    match res {
                        Ok(v) => {
                            if let Some(p) = e.html_embed.picker_modal.as_mut() {
                                if let Some(b) = *p.box_bounds.borrow() {
                                    v.sync_bounds(b, window.scale_factor(), true);
                                }
                                p.view = Some(v);
                            }
                        }
                        Err(err) => {
                            if let Some(p) = e.html_embed.picker_modal.as_mut() {
                                p.error = Some(err);
                            }
                        }
                    }
                    e.sync_html_embeds(window, cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn apply_picker_chain(&mut self, chain: Vec<PickerNode>, cx: &mut Context<Self>) {
        let Some(p) = self.html_embed.picker_modal.as_mut() else { return };
        if chain.is_empty() {
            return;
        }
        p.chain = chain;
        p.chain_idx = 0;
        let sel = p.chain[0].selector.clone();
        p.selector_field.update(cx, |f, cx| {
            f.text = sel.clone();
            cx.notify();
        });
        if let Some(v) = &p.view {
            v.highlight_selector(Some(&sel));
        }
        cx.notify();
    }

    fn step_picker_parent(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(p) = self.html_embed.picker_modal.as_mut() else { return };
        if p.chain.is_empty() {
            return;
        }
        if up && p.chain_idx + 1 < p.chain.len() {
            p.chain_idx += 1;
        } else if !up && p.chain_idx > 0 {
            p.chain_idx -= 1;
        }
        let sel = p.chain[p.chain_idx].selector.clone();
        p.selector_field.update(cx, |f, cx| {
            f.text = sel.clone();
            cx.notify();
        });
        if let Some(v) = &p.view {
            v.highlight_selector(Some(&sel));
        }
        cx.notify();
    }

    fn close_html_region_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut p) = self.html_embed.picker_modal.take() {
            let parent_hwnd = crate::printing::parent_of(window);
            if let Some(mut v) = p.view.take() {
                v.close(parent_hwnd);
            }
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn commit_html_region_picker(&mut self, whole_page: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, sel, lbl)) = self.html_embed.picker_modal.as_ref().map(|p| {
            (
                p.block_id,
                if whole_page { String::new() } else { p.selector_field.read(cx).text.trim().to_string() },
                p.label_field.read(cx).text.trim().to_string(),
            )
        }) else {
            return;
        };
        if !sel.is_empty()
            && let Some(path) = self.html_embed.picker_modal.as_ref().map(|p| p.path.clone())
            && let Ok(info) = html_webview::inspect_cached(&path, None)
        {
            let raw = String::from_utf8_lossy(&info.bytes);
            if let Err(err) = check_selector(&raw, Some(&sel)) {
                if let Some(p) = self.html_embed.picker_modal.as_mut() {
                    p.error = Some(err.to_string());
                }
                cx.notify();
                return;
            }
        }
        self.close_html_region_picker(window, cx);
        if let Some(BlockKind::HtmlEmbed(mut h)) = self.core.kind_of(id).cloned() {
            h.selector = (!sel.is_empty()).then_some(sel);
            h.label = (!lbl.is_empty()).then_some(lbl);
            if self.core.set_html_embed(id, h) {
                self.html_embed.invalidate_previews();
                if self.html_embed.active.as_ref().is_some_and(|a| a.block_id == id) {
                    self.deactivate_html_embed(window, cx);
                }
                self.changed_preserving_viewport(window, cx);
            }
        }
        cx.notify();
    }

    // ---- Modal Rendering ----

    pub(super) fn render_html_embed_modals(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(m) = &self.html_embed.script_confirm {
            let hash_short = &m.sha256[..m.sha256.len().min(12)];
            return Some(
                scrim()
                    .on_key_down(cx.listener(|e, ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            cx.stop_propagation();
                            window.prevent_default();
                            e.close_html_modals(window, cx);
                        }
                    }))
                    .child(
                        Dialog::alert("html-script-confirm")
                            .w(px(460.))
                            .title(crate::settings::tr("允许此 HTML 附件运行受限脚本？", "Allow restricted scripts for this HTML attachment?"))
                            .description(crate::localized_format!(
                                "文件：{}（内容指纹 {}…）\n仅对当前这份精确内容生效；内容一旦修改将自动撤回信任。仍严格禁止联网、外部导航、弹窗、下载与访问本地文件。",
                                "File: {} (content hash {}…)\nTrust applies strictly to this exact file content and resets automatically if modified. Network, external navigation, popups, downloads, and local file access remain blocked.",
                                m.name,
                                hash_short
                            ))
                            .footer(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(8.))
                                    .child(Button::outline("html-js-cancel").label(crate::settings::tr("取消", "Cancel")).on_click(cx.listener(|e, _, window, cx| {
                                        e.close_html_modals(window, cx);
                                    })))
                                    .child(Button::primary("html-js-allow").label(crate::settings::tr("允许受限脚本", "Allow Restricted Scripts")).on_click(cx.listener(|e, _, window, cx| {
                                        e.confirm_html_script_trust(window, cx);
                                    }))),
                            ),
                    )
                    .into_any_element(),
            );
        }

        if let Some(m) = &self.html_embed.insert_modal {
            let paste = m.mode_paste;
            let src_bytes = m.source_field.read(cx).text.len();
            return Some(
                scrim()
                    .on_key_down(cx.listener(|e, ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            cx.stop_propagation();
                            window.prevent_default();
                            e.close_html_modals(window, cx);
                        }
                    }))
                    .child(
                        Dialog::new("html-insert-modal")
                            .w(px(560.))
                            .title(crate::settings::tr("嵌入 HTML 页面或图表", "Embed HTML Page or Chart"))
                            .description(crate::settings::tr(
                                "将自包含本地 HTML 存入笔记库附件；默认无脚本隔离，可整页嵌入或点选指定图/表容器。",
                                "Stores self-contained local HTML as a library attachment; sandboxed without scripts by default, supporting whole page or picked regions.",
                            ))
                            .closable(cx.listener(|e, _, window, cx| {
                                e.close_html_modals(window, cx);
                            }))
                            .when(!html_webview::runtime().available(), |d| d.child(html_webview::runtime_notice(0, html_webview::runtime())))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                if !paste { Button::primary("html-tab-file") } else { Button::outline("html-tab-file") }
                                                    .sized(ButtonSize::Sm)
                                                    .label(crate::settings::tr("选择本地文件", "Choose Local File"))
                                                    .on_click(cx.listener(|e, _, _, cx| {
                                                        if let Some(m) = e.html_embed.insert_modal.as_mut() { m.mode_paste = false; m.error = None; }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                if paste { Button::primary("html-tab-paste") } else { Button::outline("html-tab-paste") }
                                                    .sized(ButtonSize::Sm)
                                                    .label(crate::settings::tr("粘贴 HTML 源码", "Paste HTML Source"))
                                                    .on_click(cx.listener(|e, _, _, cx| {
                                                        if let Some(m) = e.html_embed.insert_modal.as_mut() { m.mode_paste = true; m.error = None; }
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                    .when(!paste && !m.existing.is_empty(), |col| {
                                        col.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(6.))
                                                .child(div().text_size(px(12.)).text_color(color::muted_foreground()).child(crate::settings::tr("复用当前笔记已嵌入的 HTML（可引用不同区域）：", "Reuse an HTML report already in this note (pick a different region):")))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_wrap()
                                                        .gap(px(6.))
                                                        .children(m.existing.iter().enumerate().map(|(idx, (src, name))| {
                                                            let s = src.clone();
                                                            let n = name.clone();
                                                            Button::outline(("html-reuse", idx))
                                                                .sized(ButtonSize::Xs)
                                                                .label(n.clone())
                                                                .on_click(cx.listener(move |e, _, window, cx| {
                                                                    let (sel, lbl) = e
                                                                        .html_embed
                                                                        .insert_modal
                                                                        .as_ref()
                                                                        .map(|m| (m.selector_field.read(cx).text.clone(), m.label_field.read(cx).text.clone()))
                                                                        .unwrap_or_default();
                                                                    e.insert_html_block(s.clone(), n.clone(), Some(sel), Some(lbl), true, window, cx);
                                                                }))
                                                        })),
                                                ),
                                        )
                                    })
                                    .when(paste, |col| {
                                        col.child(Field::new("html-ins-name").child(m.name_field.clone()))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(8.))
                                                    .child(
                                                        Button::outline("html-ins-from-clip")
                                                            .sized(ButtonSize::Xs)
                                                            .label(crate::settings::tr("从剪贴板填入 HTML", "Paste HTML from Clipboard"))
                                                            .on_click(cx.listener(|e, _, window, cx| {
                                                                let text = crate::clipboard::read_text_or_html(cx);
                                                                if let Some(m) = e.html_embed.insert_modal.as_mut() {
                                                                    match text.filter(|s| !s.trim().is_empty()) {
                                                                        Some(html) if html.len() as u64 > fdl_core::store::HTML_EMBED_MAX_BYTES => {
                                                                            m.error = Some(crate::settings::tr("剪贴板内容超过 16 MB 大小限制", "Clipboard HTML exceeds the 16 MB size limit").into());
                                                                        }
                                                                        Some(html) => {
                                                                            let normalized = html.replace("\r\n", "\n").replace('\r', "\n");
                                                                            let sf = m.source_field.clone();
                                                                            sf.update(cx, |f, cx| f.set_text(&normalized, cx));
                                                                            let fh = sf.read(cx).focus_handle(cx);
                                                                            window.focus(&fh, cx);
                                                                            m.error = None;
                                                                        }
                                                                        None => {
                                                                            m.error = Some(crate::settings::tr("剪贴板中没有文本内容", "Clipboard has no text").into());
                                                                        }
                                                                    }
                                                                }
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .when(src_bytes > 0, |row| {
                                                        row.child(Badge::outline(crate::localized_format!("当前 {} 字节", "{} bytes", src_bytes)))
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .id("html-ins-source-scroll")
                                                    .h(px(148.))
                                                    .rounded(px(crate::design::R))
                                                    .border_1()
                                                    .border_color(color::border())
                                                    .p(px(8.))
                                                    .overflow_y_scroll()
                                                    .child(m.source_field.clone()),
                                            )
                                    })
                                    .child(Field::new("html-ins-sel").child(m.selector_field.clone()))
                                    .child(Field::new("html-ins-lbl").child(m.label_field.clone()))
                                    .when_some(m.error.clone(), |col, err| {
                                        col.child(div().text_size(px(12.)).text_color(Theme::danger()).child(err))
                                    }),
                            )
                            .footer(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(8.))
                                    .child(Button::outline("html-ins-cancel").label(crate::settings::tr("取消", "Cancel")).on_click(cx.listener(|e, _, window, cx| {
                                        e.close_html_modals(window, cx);
                                    })))
                                    .when(!paste, |row| {
                                        row.child(Button::outline("html-ins-file-pick").label(crate::settings::tr("选择文件并点选区域…", "Choose File & Pick Region…")).on_click(cx.listener(|e, _, window, cx| {
                                            e.pick_local_html_file(true, window, cx);
                                        })))
                                        .child(Button::primary("html-ins-file").label(crate::settings::tr("选择 HTML 文件…", "Choose HTML File…")).on_click(cx.listener(|e, _, window, cx| {
                                            e.pick_local_html_file(false, window, cx);
                                        })))
                                    })
                                    .when(paste, |row| {
                                        row.child(Button::outline("html-ins-paste-pick").label(crate::settings::tr("保存并点选区域", "Save & Pick Region")).on_click(cx.listener(|e, _, window, cx| {
                                            e.submit_pasted_html(true, window, cx);
                                        })))
                                        .child(Button::primary("html-ins-paste").label(crate::settings::tr("嵌入", "Embed")).on_click(cx.listener(|e, _, window, cx| {
                                            e.submit_pasted_html(false, window, cx);
                                        })))
                                    }),
                            ),
                    )
                    .into_any_element(),
            );
        }

        if let Some(p) = &self.html_embed.picker_modal {
            let box_bounds = p.box_bounds.clone();
            let can_up = p.chain_idx + 1 < p.chain.len();
            let can_down = p.chain_idx > 0;
            let picked_summary = p.chain.get(p.chain_idx).map(|n| format!("{} ({:.0}×{:.0})", n.label, n.width, n.height));
            return Some(
                scrim()
                    .on_key_down(cx.listener(|e, ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            cx.stop_propagation();
                            window.prevent_default();
                            e.close_html_region_picker(window, cx);
                        }
                    }))
                    .child(
                        Dialog::new("html-region-picker")
                            .w(px(920.))
                            .title(crate::settings::tr("可视化选择 HTML 区域", "Pick HTML Region"))
                            .description(crate::settings::tr(
                                "在下方页面直接点击图、表或容器（脚本已禁用），可通过「扩大到父级」调整层级，或手动输入 CSS 选择器。",
                                "Click any chart, table, or container below (scripts disabled), step up to parent containers, or enter a CSS selector.",
                            ))
                            .closable(cx.listener(|e, _, window, cx| e.close_html_region_picker(window, cx)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(10.))
                                            .h(px(420.))
                                            .child(
                                                div()
                                                    .relative()
                                                    .flex_1()
                                                    .h_full()
                                                    .rounded(px(crate::design::R))
                                                    .border_1()
                                                    .border_color(color::border())
                                                    .bg(Theme::bg_body())
                                                    .overflow_hidden()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .flex_col()
                                                    .when(!html_webview::runtime().available(), |d| d.child(html_webview::runtime_notice(p.block_id.0, html_webview::runtime())))
                                                    .child(div().text_size(px(12.5)).text_color(Theme::text_caption()).child(
                                                        if !p.visual_requested && html_webview::runtime().available() {
                                                            crate::settings::tr("请重新打开选区以启用点选", "Reopen Region to enable the visual picker")
                                                        } else if p.visual_requested && p.error.is_none() {
                                                            crate::settings::tr("正在加载可视化点选视图…", "Loading visual picker…")
                                                        } else {
                                                            crate::settings::tr("请从右侧候选列表或下方选择器输入框选择区域", "Pick from the candidate list or enter a CSS selector below")
                                                        },
                                                    ))
                                                    .child(
                                                        canvas(
                                                            move |b, _, _| { *box_bounds.borrow_mut() = Some(b); },
                                                            |_, _, _, _| {},
                                                        )
                                                        .absolute()
                                                        .inset_0(),
                                                    ),
                                            )
                                            .when(!p.candidates.is_empty(), |row| {
                                                row.child(
                                                    div()
                                                        .id("html-picker-cands")
                                                        .w(px(230.))
                                                        .h_full()
                                                        .rounded(px(crate::design::R))
                                                        .border_1()
                                                        .border_color(color::border())
                                                        .p(px(6.))
                                                        .overflow_y_scroll()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(4.))
                                                        .child(div().px(px(4.)).text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(color::muted_foreground()).child(crate::settings::tr("快速候选区域", "Detected Regions")))
                                                        .children(p.candidates.iter().take(40).enumerate().map(|(i, c)| {
                                                            let sel = c.selector.clone();
                                                            let lbl = c.label.clone();
                                                            Button::ghost(("html-cand", i))
                                                                .sized(ButtonSize::Xs)
                                                                .w_full()
                                                                .label(lbl)
                                                                .on_click(cx.listener(move |e, _, _, cx| {
                                                                    if let Some(pm) = e.html_embed.picker_modal.as_mut() {
                                                                        pm.error = None;
                                                                        pm.selector_field.update(cx, |f, cx| {
                                                                            f.text = sel.clone();
                                                                            cx.notify();
                                                                        });
                                                                        if let Some(v) = &pm.view {
                                                                            v.highlight_selector(Some(&sel));
                                                                        }
                                                                    }
                                                                    cx.notify();
                                                                }))
                                                        })),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(
                                                Button::outline("html-pick-parent")
                                                    .sized(ButtonSize::Xs)
                                                    .disabled(!can_up)
                                                    .label(crate::settings::tr("扩大到父级", "Expand to Parent"))
                                                    .on_click(cx.listener(|e, _, _, cx| e.step_picker_parent(true, cx))),
                                            )
                                            .child(
                                                Button::outline("html-pick-child")
                                                    .sized(ButtonSize::Xs)
                                                    .disabled(!can_down)
                                                    .label(crate::settings::tr("缩小到子级", "Narrow to Child"))
                                                    .on_click(cx.listener(|e, _, _, cx| e.step_picker_parent(false, cx))),
                                            )
                                            .when_some(picked_summary, |r, s| {
                                                r.child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.)).text_color(color::muted_foreground()).child(s))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(div().flex_1().child(Field::new("html-pick-sel").child(p.selector_field.clone())))
                                            .child(div().w(px(220.)).child(Field::new("html-pick-lbl").child(p.label_field.clone())))
                                            .child(
                                                Button::outline("html-pick-preview-sel")
                                                    .sized(ButtonSize::Sm)
                                                    .label(crate::settings::tr("定位高亮", "Highlight"))
                                                    .on_click(cx.listener(|e, _, _, cx| {
                                                        if let Some(pm) = &e.html_embed.picker_modal {
                                                            let sel = pm.selector_field.read(cx).text.trim().to_string();
                                                            if let Some(v) = &pm.view {
                                                                v.highlight_selector((!sel.is_empty()).then_some(sel.as_str()));
                                                            }
                                                        }
                                                    })),
                                            ),
                                    )
                                    .when_some(p.error.clone(), |col, err| {
                                        col.child(div().text_size(px(12.)).text_color(Theme::danger()).child(err))
                                    }),
                            )
                            .footer(
                                div()
                                    .flex()
                                    .justify_between()
                                    .w_full()
                                    .child(Button::outline("html-pick-whole").label(crate::settings::tr("改用整页", "Use Whole Page")).on_click(cx.listener(|e, _, window, cx| {
                                        e.commit_html_region_picker(true, window, cx);
                                    })))
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(8.))
                                            .child(Button::outline("html-pick-cancel").label(crate::settings::tr("取消", "Cancel")).on_click(cx.listener(|e, _, window, cx| {
                                                e.close_html_region_picker(window, cx);
                                            })))
                                            .child(Button::primary("html-pick-apply").label(crate::settings::tr("应用选区", "Apply Region")).on_click(cx.listener(|e, _, window, cx| {
                                                e.commit_html_region_picker(false, window, cx);
                                            }))),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        None
    }
}

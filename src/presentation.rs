//! Fullscreen paginated slide presentation mode (`PresentationView`).
//! Groups the current document's read-only snapshot by `BlockKind::SlideBreak`,
//! fits charts/images/HTML figures to available slide height, scrolls long tables
//! internally, preserves sandboxed on-demand HTML interaction, and cleanly
//! manages Esc layering (leave HTML interaction first, then exit presentation).

use crate::design::{Badge, Button, ButtonSize, Dialog, color, scrim};
use crate::editor::html_embed::resolve_embed_path;
use crate::editor_theme::{self as theme, Theme};
use crate::editor_ui::icon;
use crate::html_webview::{self, InteractiveView};
use crate::model::{Block, BlockId, BlockKind, Document, HtmlEmbed, RichText, Table};
use crate::store::image_path;
use fdl_core::editor::core::{ordered_marker, ordered_number};
use fdl_core::html_embed::PrepareError;
use fdl_core::slides::{Slide, SlideDeck};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const MAX_SLIDE_PREVIEWS: usize = 64;

#[derive(Clone, Debug)]
pub enum PresentationEvent {
    Exit,
}

#[derive(Clone, Debug)]
enum SlidePreview {
    Pending,
    Ready(PathBuf),
    Error(String),
}

struct SlidePreviewJob {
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

struct SlideInteractive {
    epoch: u64,
    block_id: BlockId,
    path: PathBuf,
    selector: Option<String>,
    sha256: Arc<str>,
    allow_scripts: bool,
    view: Option<InteractiveView>,
    error: Option<String>,
}

struct SlideScriptConfirm {
    block_id: BlockId,
    path: PathBuf,
    name: String,
    sha256: String,
}

pub struct PresentationView {
    deck: SlideDeck,
    current: usize,
    pub focus: FocusHandle,
    previews: RefCell<HashMap<String, SlidePreview>>,
    queue: RefCell<VecDeque<SlidePreviewJob>>,
    needed_keys: RefCell<HashSet<String>>,
    worker_running: bool,
    epoch: u64,
    active_html: Option<SlideInteractive>,
    html_boxes: Rc<RefCell<HashMap<BlockId, Bounds<Pixels>>>>,
    slide_clip: Rc<RefCell<Option<Bounds<Pixels>>>>,
    script_confirm: Option<SlideScriptConfirm>,
    poll_running: bool,
}

impl EventEmitter<PresentationEvent> for PresentationView {}

impl Focusable for PresentationView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PresentationView {
    pub fn new(doc: &Document, start_slide: usize, cx: &mut Context<Self>) -> Self {
        let deck = SlideDeck::from_document(doc);
        let current = start_slide.min(deck.len().saturating_sub(1));
        Self {
            deck,
            current,
            focus: cx.focus_handle(),
            previews: RefCell::default(),
            queue: RefCell::default(),
            needed_keys: RefCell::default(),
            worker_running: false,
            epoch: 0,
            active_html: None,
            html_boxes: Rc::default(),
            slide_clip: Rc::default(),
            script_confirm: None,
            poll_running: false,
        }
    }

    fn bump_epoch_and_clear_queue(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.queue.borrow_mut().clear();
        // Cancelled jobs cannot complete their Pending entries when we return to this slide.
        self.previews.borrow_mut().retain(|_, st| matches!(st, SlidePreview::Ready(_)));
    }

    fn invalidate_previews(&mut self) {
        self.bump_epoch_and_clear_queue();
        self.previews.borrow_mut().clear();
    }

    pub fn close_webviews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bump_epoch_and_clear_queue();
        if let Some(mut active) = self.active_html.take() {
            let parent = crate::printing::parent_of(window);
            if let Some(mut v) = active.view.take() {
                v.close(parent);
            }
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub fn goto(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let next = idx.min(self.deck.len().saturating_sub(1));
        if next != self.current {
            self.close_webviews(window, cx);
            self.script_confirm = None;
            self.current = next;
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub fn next_slide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current + 1 < self.deck.len() {
            self.goto(self.current + 1, window, cx);
        }
    }

    pub fn prev_slide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current > 0 {
            self.goto(self.current - 1, window, cx);
        }
    }

    pub fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.script_confirm.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if self.active_html.is_some() {
            self.close_webviews(window, cx);
            return;
        }
        self.close_webviews(window, cx);
        cx.emit(PresentationEvent::Exit);
    }

    fn activate_html(&mut self, id: BlockId, embed: HtmlEmbed, window: &mut Window, cx: &mut Context<Self>) {
        if !html_webview::runtime().available() {
            return;
        }
        self.close_webviews(window, cx);
        let Some(path) = resolve_embed_path(&embed.src) else { return };
        let Ok(info) = html_webview::inspect_cached(&path, embed.selector.as_deref()) else { return };
        if info.selector_err.is_some() {
            return;
        }
        let allow_scripts = html_webview::is_script_trusted(&path, &info.sha256);
        let parent_hwnd = crate::printing::parent_of(window);
        let epoch = self.epoch;
        let sha256 = info.sha256.clone();
        self.active_html = Some(SlideInteractive {
            epoch,
            block_id: id,
            path: path.clone(),
            selector: embed.selector.clone(),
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
            let res = InteractiveView::open(parent_hwnd, bytes, selector, allow_scripts, true, cx).await;
            let _ = this.update_in(cx, |v, window, cx| {
                let trust_ok = !allow_scripts || html_webview::is_script_trusted(&check_path, &sha256);
                let same = v.epoch == epoch
                    && trust_ok
                    && v.active_html.as_ref().is_some_and(|a| {
                        a.epoch == epoch && a.block_id == id && a.sha256 == sha256 && a.allow_scripts == allow_scripts
                    });
                if !same {
                    if let Ok(mut wv) = res { wv.close(parent_hwnd); }
                    return;
                }
                match res {
                    Ok(wv) => {
                        if let (Some(content), Some(clip)) = (
                            v.html_boxes.borrow().get(&id).copied(),
                            *v.slide_clip.borrow(),
                        ) {
                            wv.sync_bounds(content, clip, window.scale_factor(), true);
                            wv.focus_webview();
                        }
                        if let Some(a) = v.active_html.as_mut() {
                            a.view = Some(wv);
                        }
                    }
                    Err(err) => {
                        if let Some(a) = v.active_html.as_mut() {
                            a.error = Some(err);
                        }
                    }
                }
                v.sync_webviews(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_webviews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.worker_running {
            let cur_epoch = self.epoch;
            let next_job = {
                let needed = self.needed_keys.borrow();
                let mut q = self.queue.borrow_mut();
                let mut map = self.previews.borrow_mut();
                let mut picked = None;
                while let Some(job) = q.pop_front() {
                    if job.epoch != cur_epoch
                        || (!needed.is_empty() && !needed.contains(&job.key))
                        || (job.allow_scripts && !html_webview::is_script_trusted(&job.path, &job.sha256))
                    {
                        if matches!(map.get(&job.key), Some(SlidePreview::Pending)) {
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
                self.worker_running = true;
                cx.spawn_in(window, async move |this, cx| {
                    let res = html_webview::render_preview(
                        job.html_bytes,
                        job.selector,
                        job.width,
                        job.height,
                        job.allow_scripts,
                        true,
                        job.out_path,
                        cx,
                    )
                    .await;
                    let _ = this.update_in(cx, |v, window, cx| {
                        v.worker_running = false;
                        let trust_ok = !job.allow_scripts || html_webview::is_script_trusted(&job.path, &job.sha256);
                        if job.epoch == v.epoch && trust_ok {
                            let st = match res {
                                Ok(p) => SlidePreview::Ready(p),
                                Err(e) => SlidePreview::Error(e),
                            };
                            let mut map = v.previews.borrow_mut();
                            if map.len() >= MAX_SLIDE_PREVIEWS { map.clear(); }
                            map.insert(job.key, st);
                        }
                        v.sync_webviews(window, cx);
                        cx.notify();
                        window.refresh();
                    });
                })
                .detach();
            }
        }

        let occluded = self.script_confirm.is_some();
        let mut close_active = false;
        if let Some(active) = &self.active_html {
            if active.allow_scripts && !html_webview::is_script_trusted(&active.path, &active.sha256) {
                close_active = true;
            } else {
                match html_webview::inspect_cached(&active.path, active.selector.as_deref()) {
                    Ok(info) if info.sha256 == active.sha256 && info.selector_err.is_none() => {}
                    _ => close_active = true,
                }
            }
            if !close_active && let Some(view) = &active.view {
                if view.take_escape_requested() {
                    close_active = true;
                } else if occluded {
                    view.hide();
                } else if let (Some(content), Some(clip)) = (
                    self.html_boxes.borrow().get(&active.block_id).copied(),
                    *self.slide_clip.borrow(),
                ) {
                    view.sync_bounds(content, clip, window.scale_factor(), true);
                } else {
                    view.hide();
                }
            }
        }
        if close_active {
            self.close_webviews(window, cx);
        }

        let live = self.active_html.as_ref().is_some_and(|a| a.view.is_some());
        if live && !self.poll_running {
            self.poll_running = true;
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(45)).await;
                    let keep = this
                        .update_in(cx, |v, window, cx| {
                            let Some(active) = &v.active_html else {
                                v.poll_running = false;
                                return false;
                            };
                            if active.view.as_ref().is_some_and(|wv| wv.take_escape_requested()) {
                                v.close_webviews(window, cx);
                                v.poll_running = false;
                                return false;
                            }
                            active.view.is_some()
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

    fn render_rich_text(&self, rt: &RichText, size_px: f32, weight: FontWeight, ink: Hsla) -> AnyElement {
        if rt.text.is_empty() {
            return div().h(px(size_px * 1.4)).into_any_element();
        }
        let mut text = String::new();
        let mut runs = vec![];
        for (range, m) in rt.spans() {
            let seg = &rt.text[range];
            let shown = if let Some(eq) = m.inline.as_ref().and_then(|i| i.equation()) {
                eq.to_string()
            } else if let Some(l) = m.inline.as_ref().and_then(|i| i.doc_link()) {
                l.title.clone()
            } else if let Some(f) = m.inline.as_ref().and_then(|i| i.file()) {
                f.name.clone()
            } else {
                seg.replace('\u{fffc}', "")
            };
            if shown.is_empty() {
                continue;
            }
            let mut f = font(if m.code { theme::MONO_FONT } else { theme::body_font() });
            f.weight = if m.bold { FontWeight::BOLD } else { weight };
            if m.italic {
                f.style = FontStyle::Italic;
            }
            let color = m
                .text_color
                .as_ref()
                .and_then(|c| theme::text_color(&c.0))
                .or_else(|| m.link.as_ref().map(|_| Theme::primary()))
                .unwrap_or(ink);
            let bg = m
                .bg_color
                .as_ref()
                .and_then(|c| theme::bg_color(&c.0))
                .or_else(|| m.code.then(Theme::code_bg));
            runs.push(TextRun {
                len: shown.len(),
                font: f,
                color,
                background_color: bg,
                underline: (m.underline || m.link.is_some()).then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: m.strike.then(|| StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
            });
            text.push_str(&shown);
        }
        div()
            .text_size(px(size_px))
            .line_height(px(size_px * 1.5))
            .text_color(ink)
            .child(StyledText::new(text).with_runs(runs))
            .into_any_element()
    }

    fn render_table(&self, id: BlockId, t: &Table, avail_h: f32) -> AnyElement {
        let max_h = (avail_h * 0.68).clamp(220., 680.);
        let mut rows_el = div().flex().flex_col().w_full();
        for (r, row) in t.rows.iter().enumerate() {
            let is_hdr = r < t.header_rows;
            let mut row_el = div()
                .flex()
                .w_full()
                .border_b_1()
                .border_color(color::border())
                .when(is_hdr, |d| d.bg(color::muted()));
            for (c, cell) in row.iter().enumerate() {
                if cell.is_covered() {
                    continue;
                }
                let cell_hdr = is_hdr || (t.header_col && c == 0);
                let w = t.col_widths.get(c).copied().unwrap_or(140.).max(90.);
                let mut col = div()
                    .min_w(px(w))
                    .flex_1()
                    .px(px(12.))
                    .py(px(8.))
                    .border_r_1()
                    .border_color(color::border())
                    .flex()
                    .flex_col()
                    .gap(px(4.));
                for cb in &cell.blocks {
                    col = col.child(self.render_rich_text(
                        &cb.text,
                        15.,
                        if cell_hdr { FontWeight::SEMIBOLD } else { FontWeight::NORMAL },
                        Theme::text(),
                    ));
                }
                row_el = row_el.child(col);
            }
            rows_el = rows_el.child(row_el);
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when_some(t.caption.as_ref().filter(|c| !c.is_empty()), |d, cap| {
                d.child(div().text_size(px(14.)).text_color(color::muted_foreground()).child(cap.clone()))
            })
            .child(
                div()
                    .id(("pres-table", id.0))
                    .w_full()
                    .max_h(px(max_h))
                    .rounded(px(crate::design::R))
                    .border_1()
                    .border_color(color::border())
                    .overflow_scroll()
                    .child(rows_el),
            )
            .into_any_element()
    }

    fn render_html_block(&self, b: &Block, h: &HtmlEmbed, avail_w: f32, avail_h: f32, cx: &mut Context<Self>) -> AnyElement {
        let id = b.id;
        let frame_w = h.width.map(|w| w.clamp(HtmlEmbed::MIN_WIDTH, avail_w.max(HtmlEmbed::MIN_WIDTH))).unwrap_or(avail_w);
        let frame_h = avail_h.clamp(280., 760.);
        let path = resolve_embed_path(&h.src);
        let inspected = path
            .as_deref()
            .map(|p| html_webview::inspect_cached(p, h.selector.as_deref()));
        let (cached, sel_err) = match inspected {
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
        let is_active = self.active_html.as_ref().is_some_and(|a| a.block_id == id);

        let preview_state = if let (Some(p), Some(info), None) = (&path, &cached, &sel_err)
            && html_webview::runtime().available()
            && !is_active
        {
            let key = html_webview::cache_key(
                p,
                &info.sha256,
                h.selector.as_deref(),
                frame_w.round().max(280.) as u32,
                frame_h.round().max(240.) as u32,
                scripts_allowed,
                true,
            );
            self.needed_keys.borrow_mut().insert(key.clone());
            let existing = self.previews.borrow().get(&key).cloned();
            match existing {
                Some(st) => Some(st),
                None => {
                    if let Some(png) = html_webview::existing_preview(&key, p, info, h.selector.as_deref(), scripts_allowed) {
                        let st = SlidePreview::Ready(png);
                        let mut map = self.previews.borrow_mut();
                        if map.len() >= MAX_SLIDE_PREVIEWS { map.clear(); }
                        map.insert(key, st.clone());
                        Some(st)
                    } else {
                        let mut q = self.queue.borrow_mut();
                        let mut map = self.previews.borrow_mut();
                        q.retain(|j| {
                            let drop_it = j.block_id == id || j.key == key;
                            if drop_it && matches!(map.get(&j.key), Some(SlidePreview::Pending)) {
                                map.remove(&j.key);
                            }
                            !drop_it
                        });
                        if map.len() >= MAX_SLIDE_PREVIEWS { map.clear(); }
                        map.insert(key.clone(), SlidePreview::Pending);
                        drop(map);
                        q.push_back(SlidePreviewJob {
                            epoch: self.epoch,
                            block_id: id,
                            key: key.clone(),
                            path: p.clone(),
                            sha256: info.sha256.clone(),
                            html_bytes: info.bytes.clone(),
                            selector: h.selector.clone(),
                            width: frame_w.round().max(280.) as u32,
                            height: frame_h.round().max(240.) as u32,
                            allow_scripts: scripts_allowed,
                            out_path: html_webview::cached_preview_path(&key),
                        });
                        Some(SlidePreview::Pending)
                    }
                }
            }
        } else {
            None
        };

        let boxes = self.html_boxes.clone();
        let recorder = canvas(move |bounds, _, _| { boxes.borrow_mut().insert(id, bounds); }, |_, _, _, _| {})
            .absolute()
            .inset_0();
        let can_interact = path.is_some() && cached.is_some() && sel_err.is_none() && html_webview::runtime().available();
        let embed_clone = h.clone();
        let embed_clone2 = h.clone();
        let p_for_js = path.clone();
        let sha_for_js = sha256.clone();
        let name_for_js = h.name.clone();
        let header_title = h.header_title();
        let sel_badge = h.selector.as_deref().map(str::trim).filter(|s| !s.is_empty() && *s != header_title).map(str::to_string);

        let bar = div()
            .w_full()
            .px(px(12.))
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
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .child(icon("braces", 14., Theme::primary()))
                    .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(Theme::text()).child(header_title))
                    .when_some(sel_badge, |d, s| d.child(Badge::outline(s)))
                    .when(has_scripts, |d| {
                        let lbl = if scripts_allowed {
                            crate::settings::tr("受限脚本已授权", "Restricted scripts on")
                        } else {
                            crate::settings::tr("无脚本", "Scripts off")
                        };
                        d.child(if scripts_allowed { Badge::primary(lbl) } else { Badge::new(lbl) })
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(can_interact && has_scripts && p_for_js.is_some() && sha_for_js.is_some(), |r| {
                        let p = p_for_js.unwrap();
                        let sha = sha_for_js.unwrap().to_string();
                        if scripts_allowed {
                            r.child(Button::ghost(("pres-js-off", id.0)).sized(ButtonSize::Xs).label(crate::settings::tr("禁用脚本", "Disable JS")).on_click(cx.listener(move |v, _, window, cx| {
                                html_webview::set_script_trusted(&p, &sha, false);
                                v.invalidate_previews();
                                if v.active_html.as_ref().is_some_and(|a| a.path == p || a.allow_scripts) {
                                    v.close_webviews(window, cx);
                                } else {
                                    window.focus(&v.focus, cx);
                                }
                                cx.notify();
                            })))
                        } else {
                            r.child(Button::ghost(("pres-js-on", id.0)).sized(ButtonSize::Xs).label(crate::settings::tr("允许脚本", "Allow JS")).on_click(cx.listener(move |v, _, _, cx| {
                                v.script_confirm = Some(SlideScriptConfirm { block_id: id, path: p.clone(), name: name_for_js.clone(), sha256: sha.clone() });
                                cx.notify();
                            })))
                        }
                    })
                    .when(can_interact, |r| {
                        if is_active {
                            r.child(Button::primary(("pres-html-done", id.0)).sized(ButtonSize::Xs).label(crate::settings::tr("退出交互 (Esc)", "Done (Esc)")).on_click(cx.listener(|v, _, window, cx| {
                                v.close_webviews(window, cx);
                            })))
                        } else {
                            r.child(Button::outline(("pres-html-live", id.0)).sized(ButtonSize::Xs).label(crate::settings::tr("交互", "Interact")).on_click(cx.listener(move |v, _, window, cx| {
                                v.activate_html(id, embed_clone.clone(), window, cx);
                            })))
                        }
                    }),
            );

        let body: AnyElement = if path.is_none() {
            div().size_full().flex().items_center().justify_center().px(px(20.)).text_color(Theme::danger()).text_size(px(14.))
                .child(crate::settings::tr("HTML 附件不可用或不在当前笔记库受管理附件目录内", "HTML attachment is unavailable or outside this library's managed .assets directory"))
                .into_any_element()
        } else if let Some(err) = &sel_err {
            let msg = match err {
                PrepareError::SelectorNotFound(s) => crate::localized_format!("未找到选区「{}」——已阻止回退展示整份报告", "Selector \"{}\" not found — blocked fallback to full report", s),
                PrepareError::InvalidSelector(s) => crate::localized_format!("CSS 选择器无效：「{}」", "Invalid CSS selector: \"{}\"", s),
                PrepareError::SourceTooLarge(_) => crate::settings::tr("HTML 附件超过 16 MB 安全大小限制", "HTML attachment exceeds the 16 MB safety limit").into(),
                PrepareError::NestingTooDeep(max) => crate::localized_format!("HTML 嵌套层级超过安全上限（{} 层）", "HTML nesting depth exceeds safety limit ({})", max),
                PrepareError::EmptySource => crate::settings::tr("HTML 附件内容为空或无法读取", "HTML attachment is empty or unreadable").into(),
            };
            div().size_full().flex().items_center().justify_center().px(px(20.)).text_color(Theme::danger()).text_size(px(14.))
                .child(msg)
                .into_any_element()
        } else if is_active {
            let err = self.active_html.as_ref().and_then(|a| a.error.clone());
            div().size_full().flex().items_center().justify_center().text_size(px(13.)).text_color(if err.is_some() { Theme::danger() } else { color::muted_foreground() })
                .child(err.unwrap_or_else(|| crate::settings::tr("交互网页已启用 · 按 Esc 返回放映", "Interactive HTML active · Press Esc to return to slides").into()))
                .into_any_element()
        } else {
            match preview_state {
                Some(SlidePreview::Ready(png)) => div()
                    .id(("pres-html-click", id.0))
                    .size_full()
                    .cursor_pointer()
                    .child(img(png).w_full().h_full().object_fit(ObjectFit::Contain))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                        cx.stop_propagation();
                        v.activate_html(id, embed_clone2.clone(), window, cx);
                    }))
                    .into_any_element(),
                Some(SlidePreview::Error(err)) => html_webview::static_view(id.0, path.as_deref().unwrap(), cached.as_ref().unwrap(), h.selector.as_deref(), Some(err)),
                Some(SlidePreview::Pending) => div().size_full().flex().items_center().justify_center().text_color(color::muted_foreground()).text_size(px(13.)).child(crate::settings::tr("正在渲染静态预览…", "Rendering static preview…")).into_any_element(),
                None => html_webview::static_view(id.0, path.as_deref().unwrap(), cached.as_ref().unwrap(), h.selector.as_deref(), None),
            }
        };

        let card = div()
            .w(px(frame_w))
            .rounded(px(crate::design::R))
            .border_1()
            .border_color(if is_active { Theme::primary() } else { color::border() })
            .bg(Theme::bg_body())
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(bar)
            .child(div().relative().w_full().h(px(frame_h)).overflow_hidden().child(body).child(recorder));
        div()
            .w_full()
            .flex()
            .map(|d| match b.align {
                crate::model::Align::Left | crate::model::Align::Justify => d.justify_start(),
                crate::model::Align::Center => d.justify_center(),
                crate::model::Align::Right => d.justify_end(),
            })
            .child(card)
            .into_any_element()
    }

    fn render_block(&self, (siblings, index): (&[Block], usize), depth: usize, avail_w: f32, avail_h: f32, html_h: f32, cx: &mut Context<Self>) -> AnyElement {
        if depth > 12 {
            return div().into_any_element();
        }
        let b = &siblings[index];
        let mut node = match &b.kind {
            BlockKind::Text => div().child(self.render_rich_text(&b.text, 20., FontWeight::NORMAL, Theme::text())),
            BlockKind::Heading { level, .. } => {
                let sz = match level {
                    1 => 36.,
                    2 => 28.,
                    3 => 23.,
                    _ => 20.,
                };
                div().pt(px(if *level <= 2 { 6. } else { 2. })).child(self.render_rich_text(&b.text, sz, FontWeight::BOLD, Theme::text()))
            }
            BlockKind::Bullet => div().flex().items_start().gap(px(10.))
                .child(div().mt(px(11.)).size(px(7.)).rounded_full().bg(Theme::primary()).flex_none())
                .child(div().flex_1().min_w_0().child(self.render_rich_text(&b.text, 19., FontWeight::NORMAL, Theme::text()))),
            BlockKind::Ordered { .. } => div().flex().items_start().gap(px(10.))
                .child(div().text_size(px(19.)).line_height(px(28.5)).font_weight(FontWeight::MEDIUM).text_color(Theme::primary()).child(ordered_marker(ordered_number(siblings, index), depth)))
                .child(div().flex_1().min_w_0().child(self.render_rich_text(&b.text, 19., FontWeight::NORMAL, Theme::text()))),
            BlockKind::Todo { done } => div().flex().items_start().gap(px(10.))
                .child(div().mt(px(5.)).size(px(18.)).rounded(px(4.)).border_1().border_color(if *done { Theme::primary() } else { color::border() }).when(*done, |d| d.bg(Theme::primary())).flex().items_center().justify_center().when(*done, |d| d.child(icon("check", 12., gpui::white()))))
                .child(div().flex_1().min_w_0().child(self.render_rich_text(&b.text, 19., FontWeight::NORMAL, if *done { color::muted_foreground() } else { Theme::text() }))),
            BlockKind::Code { lang, .. } => {
                let spans = crate::highlight::spans(lang, &b.text.text);
                let mut code_runs = vec![];
                let mut pos = 0;
                for (r, c, italic) in spans {
                    if r.start > pos {
                        code_runs.push(TextRun { len: r.start - pos, font: font(theme::MONO_FONT), color: Theme::text_code(), background_color: None, underline: None, strikethrough: None });
                    }
                    let mut f = font(theme::MONO_FONT);
                    if italic { f.style = FontStyle::Italic; }
                    code_runs.push(TextRun { len: r.len(), font: f, color: c, background_color: None, underline: None, strikethrough: None });
                    pos = r.end;
                }
                if pos < b.text.text.len() {
                    code_runs.push(TextRun { len: b.text.text.len() - pos, font: font(theme::MONO_FONT), color: Theme::text_code(), background_color: None, underline: None, strikethrough: None });
                }
                return div()
                    .id(("pres-code", b.id.0))
                    .w_full()
                    .max_h(px((avail_h * 0.65).max(200.)))
                    .p(px(16.))
                    .rounded(px(crate::design::R))
                    .border_1()
                    .border_color(color::border())
                    .bg(Theme::code_bg())
                    .overflow_scroll()
                    .font_family(theme::MONO_FONT)
                    .text_size(px(15.))
                    .line_height(px(23.))
                    .child(if b.text.text.is_empty() { StyledText::new(" ") } else { StyledText::new(b.text.text.clone()).with_runs(code_runs) })
                    .into_any_element()
            }
            BlockKind::Quote => {
                let mut col = div().pl(px(16.)).py(px(4.)).border_l_4().border_color(Theme::primary()).flex().flex_col().gap(px(8.));
                for i in 0..b.children.len() {
                    col = col.child(self.render_block((&b.children, i), depth + 1, avail_w - 24., avail_h, html_h, cx));
                }
                return col.into_any_element();
            }
            BlockKind::Callout { emoji, bg, border, .. } => {
                let fill = bg.as_ref().and_then(|c| theme::callout_bg(&c.0)).unwrap_or_else(color::muted);
                let rim = border.as_ref().and_then(|c| theme::callout_border(&c.0)).unwrap_or_else(color::border);
                let mut col = div().flex_1().min_w_0().flex().flex_col().gap(px(6.));
                for i in 0..b.children.len() {
                    col = col.child(self.render_block((&b.children, i), depth + 1, avail_w - 56., avail_h, html_h, cx));
                }
                return div().w_full().p(px(14.)).rounded(px(crate::design::R)).border_1().border_color(rim).bg(fill).flex().items_start().gap(px(12.))
                    .child(div().text_size(px(22.)).child(emoji.clone()))
                    .child(col)
                    .into_any_element();
            }
            BlockKind::Divider | BlockKind::SlideBreak => div().w_full().my(px(8.)).h(px(1.)).bg(color::border()),
            BlockKind::Image { src, caption, .. } => {
                let max_h = (avail_h * 0.72).clamp(220., 680.);
                let media = match image_path(src).filter(|p| p.is_file()) {
                    Some(p) => div().w_full().max_h(px(max_h)).flex().justify_center()
                        .child(img(p).max_h(px(max_h)).max_w_full().object_fit(ObjectFit::Contain))
                        .into_any_element(),
                    None => div().py(px(20.)).text_size(px(14.)).text_color(color::muted_foreground()).child(crate::settings::tr("图片不可用", "Image unavailable")).into_any_element(),
                };
                div().w_full().flex().flex_col().items_center().gap(px(8.))
                    .child(media)
                    .when_some(caption.as_ref().filter(|c| !c.is_empty()), |d, cap| {
                        d.child(div().text_size(px(14.)).text_color(color::muted_foreground()).child(cap.clone()))
                    })
            }
            BlockKind::Table(t) => return self.render_table(b.id, t, avail_h),
            BlockKind::HtmlEmbed(h) => return self.render_html_block(b, h, avail_w, html_h, cx),
            BlockKind::Grid => {
                let mut row = div().w_full().flex().gap(px(20.));
                let ncols = b.children.len().max(1) as f32;
                for col in &b.children {
                    let mut cdiv = div().flex_1().min_w_0().flex().flex_col().gap(px(10.));
                    for i in 0..col.children.len() {
                        cdiv = cdiv.child(self.render_block((&col.children, i), depth + 1, avail_w / ncols, avail_h, html_h, cx));
                    }
                    row = row.child(cdiv);
                }
                return row.into_any_element();
            }
            BlockKind::Column { .. } => {
                let mut col = div().flex().flex_col().gap(px(10.));
                for i in 0..b.children.len() {
                    col = col.child(self.render_block((&b.children, i), depth + 1, avail_w, avail_h, html_h, cx));
                }
                return col.into_any_element();
            }
            BlockKind::File(f) => div().px(px(14.)).py(px(10.)).rounded(px(crate::design::R)).border_1().border_color(color::border()).bg(color::muted()).flex().items_center().gap(px(8.))
                .child(icon("paperclip", 16., Theme::icon()))
                .child(div().text_size(px(15.)).child(f.name.clone())),
            BlockKind::DataTable(t) => {
                let grid = fdl_core::table::block_grid(&crate::store::Store::active_dir(), t);
                let max_h = (avail_h * 0.65).clamp(220., 620.);
                let mut rows_el = div().flex().flex_col().w_full();
                for (i, row) in grid.iter().enumerate() {
                    let mut r_el = div().flex().w_full().border_b_1().border_color(color::border()).when(i == 0, |d| d.bg(color::muted()));
                    for cell in row {
                        r_el = r_el.child(div().min_w(px(110.)).flex_1().px(px(10.)).py(px(6.)).border_r_1().border_color(color::border()).text_size(px(14.)).child(cell.clone()));
                    }
                    rows_el = rows_el.child(r_el);
                }
                return div().id(("pres-dt", b.id.0)).w_full().max_h(px(max_h)).rounded(px(crate::design::R)).border_1().border_color(color::border()).overflow_scroll().child(rows_el).into_any_element();
            }
            BlockKind::Board(bd) => {
                let board = bd.clone();
                let h = bd.height.clamp(220., (avail_h * 0.72).max(240.));
                div().w_full().h(px(h)).rounded(px(crate::design::R)).border_1().border_color(color::border()).bg(crate::board::render::canvas_color(bd)).overflow_hidden()
                    .child(canvas(|_, _, _| {}, move |bounds, _, window, cx| crate::board::render::paint_card(&board, bounds, window, cx)).size_full())
            }
            BlockKind::Countdown(_) | BlockKind::SubPageList | BlockKind::Raw { .. } => div(),
        };
        if !b.children.is_empty() && !b.kind.is_container() {
            let mut kids = div().pl(px(24.)).mt(px(6.)).flex().flex_col().gap(px(8.));
            for i in 0..b.children.len() {
                kids = kids.child(self.render_block((&b.children, i), depth + 1, (avail_w - 24.).max(200.), avail_h, html_h, cx));
            }
            node = div().flex().flex_col().child(node).child(kids);
        }
        node.into_any_element()
    }

    fn render_slide(&self, slide: &Slide, avail_w: f32, avail_h: f32, cx: &mut Context<Self>) -> AnyElement {
        let html_count = slide.blocks.iter().filter(|b| matches!(b.kind, BlockKind::HtmlEmbed(_))).count();
        let non_html_count = slide.blocks.len().saturating_sub(html_count);
        let reserved_for_text = (non_html_count as f32 * 44.).min(avail_h * 0.38) + if slide.show_title && !self.deck.title.is_empty() { 72. } else { 0. };
        let html_h = if html_count > 0 {
            ((avail_h - reserved_for_text - 64.) / html_count as f32).clamp(280., 760.)
        } else {
            420.
        };

        let mut col = div()
            .w_full()
            .max_w(px(1400.))
            .mx_auto()
            .px(px(48.))
            .py(px(36.))
            .flex()
            .flex_col()
            .gap(px(16.));

        if slide.show_title && !self.deck.title.is_empty() {
            col = col.child(
                div()
                    .pb(px(12.))
                    .border_b_1()
                    .border_color(color::border())
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when_some(self.deck.icon.clone(), |d, em| d.child(div().text_size(px(34.)).child(em)))
                    .child(self.render_rich_text(&self.deck.title, 40., FontWeight::BOLD, Theme::text())),
            );
        }

        if slide.blocks.is_empty() && !(slide.show_title && !self.deck.title.is_empty()) {
            col = col.child(
                div()
                    .py(px(48.))
                    .text_center()
                    .text_size(px(18.))
                    .text_color(color::muted_foreground())
                    .child(crate::settings::tr("（空白页）", "(Empty slide)")),
            );
        } else {
            let content_w = avail_w.min(1304.);
            for i in 0..slide.blocks.len() {
                col = col.child(self.render_block((&slide.blocks, i), 0, content_w, avail_h, html_h, cx));
            }
        }
        col.into_any_element()
    }
}

impl Render for PresentationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.html_boxes.borrow_mut().clear();
        self.needed_keys.borrow_mut().clear();

        let vp = window.viewport_size();
        let hud_h = 52.;
        let avail_w = (f32::from(vp.width) - 96.).max(360.);
        let avail_h = (f32::from(vp.height) - hud_h - 32.).max(300.);
        let total = self.deck.len().max(1);
        let cur = self.current.min(total - 1);
        let slide = self.deck.slides[cur].clone();
        let clip_ref = self.slide_clip.clone();
        let title_str = crate::model::display_title(&self.deck.title.text);
        let active_is_html = self.active_html.is_some();

        // Build slide elements FIRST so static HTML previews are enqueued, then
        // immediately pump the worker on this frame (zero idle hang).
        let slide_el = self.render_slide(&slide, avail_w, avail_h, cx);
        self.sync_webviews(window, cx);

        let entity = cx.entity();
        let sync_canvas = canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                entity.update(cx, |v, cx| v.sync_webviews(window, cx));
            },
        )
        .absolute()
        .inset_0();

        let script_modal = self.script_confirm.as_ref().map(|m| {
            let hash_short = &m.sha256[..m.sha256.len().min(12)];
            let block_id = m.block_id;
            let p = m.path.clone();
            let sha = m.sha256.clone();
            fn find_embed(blocks: &[Block], id: BlockId) -> Option<HtmlEmbed> {
                for b in blocks {
                    if b.id == id && let BlockKind::HtmlEmbed(h) = &b.kind {
                        return Some(h.clone());
                    }
                    if let Some(found) = find_embed(&b.children, id) {
                        return Some(found);
                    }
                }
                None
            }
            let embed = find_embed(&slide.blocks, block_id);
            scrim()
                .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        cx.stop_propagation();
                        window.prevent_default();
                        v.handle_escape(window, cx);
                    }
                }))
                .child(
                    Dialog::alert("pres-script-confirm")
                        .w(px(460.))
                        .title(crate::settings::tr("允许此 HTML 附件运行受限脚本？", "Allow restricted scripts for this HTML attachment?"))
                        .description(crate::localized_format!(
                            "文件：{}（内容指纹 {}…）\n仅对当前精确内容生效，内容变更后自动撤回；仍禁止联网、外部导航、弹窗、下载与本地文件读取。",
                            "File: {} (hash {}…)\nTrust applies only to this exact content and resets if modified. Network, navigation, popups, downloads, and local file access remain blocked.",
                            m.name,
                            hash_short
                        ))
                        .footer(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(Button::outline("pres-js-no").label(crate::settings::tr("取消", "Cancel")).on_click(cx.listener(|v, _, window, cx| {
                                    v.script_confirm = None;
                                    window.focus(&v.focus, cx);
                                    cx.notify();
                                })))
                                .child(Button::primary("pres-js-yes").label(crate::settings::tr("允许受限脚本", "Allow Restricted Scripts")).on_click(cx.listener(move |v, _, window, cx| {
                                    v.script_confirm = None;
                                    html_webview::set_script_trusted(&p, &sha, true);
                                    v.invalidate_previews();
                                    if let Some(h) = embed.clone() {
                                        v.activate_html(block_id, h, window, cx);
                                    } else {
                                        window.focus(&v.focus, cx);
                                    }
                                    cx.notify();
                                }))),
                        ),
                )
        });

        div()
            .id("presentation-root")
            .key_context("Presentation")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(Theme::bg_body())
            .text_color(Theme::text())
            .font_family(theme::ui_family())
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        window.prevent_default();
                        v.handle_escape(window, cx);
                    }
                    "right" | "down" | "pagedown" | "space" if !v.active_html.is_some() && v.script_confirm.is_none() => {
                        cx.stop_propagation();
                        window.prevent_default();
                        v.next_slide(window, cx);
                    }
                    "left" | "up" | "pageup" | "backspace" if !v.active_html.is_some() && v.script_confirm.is_none() => {
                        cx.stop_propagation();
                        window.prevent_default();
                        v.prev_slide(window, cx);
                    }
                    "home" if !v.active_html.is_some() && v.script_confirm.is_none() => {
                        cx.stop_propagation();
                        v.goto(0, window, cx);
                    }
                    "end" if !v.active_html.is_some() && v.script_confirm.is_none() => {
                        cx.stop_propagation();
                        let last = v.deck.len().saturating_sub(1);
                        v.goto(last, window, cx);
                    }
                    _ => {}
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|v, _, window, cx| {
                if v.active_html.is_some() {
                    v.close_webviews(window, cx);
                } else {
                    window.focus(&v.focus, cx);
                }
            }))
            .child(
                div()
                    .id("presentation-stage")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(slide_el)
                    .child(
                        canvas(move |b, _, _| { *clip_ref.borrow_mut() = Some(b); }, |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    ),
            )
            .child(sync_canvas)
            .child(
                div()
                    .h(px(hud_h))
                    .flex_none()
                    .w_full()
                    .px(px(20.))
                    .border_t_1()
                    .border_color(color::border())
                    .bg(color::muted())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .min_w_0()
                            .child(div().max_w(px(280.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(title_str))
                            .child(Button::ghost("pres-restart").sized(ButtonSize::Xs).label(crate::settings::tr("从头开始", "From Start")).on_click(cx.listener(|v, _, window, cx| {
                                v.goto(0, window, cx);
                            }))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(Button::outline("pres-prev").sized(ButtonSize::Sm).disabled(cur == 0).label(crate::settings::tr("上一页", "Previous")).on_click(cx.listener(|v, _, window, cx| {
                                v.prev_slide(window, cx);
                            })))
                            .child(Badge::primary(format!("{} / {}", cur + 1, total)))
                            .child(Button::outline("pres-next").sized(ButtonSize::Sm).disabled(cur + 1 >= total).label(crate::settings::tr("下一页", "Next")).on_click(cx.listener(|v, _, window, cx| {
                                v.next_slide(window, cx);
                            }))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(active_is_html, |d| {
                                d.child(Button::outline("pres-leave-html").sized(ButtonSize::Sm).label(crate::settings::tr("退出网页交互 (Esc)", "Leave HTML (Esc)")).on_click(cx.listener(|v, _, window, cx| {
                                    v.close_webviews(window, cx);
                                })))
                            })
                            .child(Button::outline("pres-exit").sized(ButtonSize::Sm).label(crate::settings::tr("退出演示 (Esc)", "Exit (Esc)")).on_click(cx.listener(|v, _, window, cx| {
                                v.close_webviews(window, cx);
                                cx.emit(PresentationEvent::Exit);
                            }))),
                    ),
            )
            .children(script_modal)
    }
}

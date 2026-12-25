//! Sandboxed HTML embed rendering, static preview PNG caching, in-place
//! interactive WebView2 hosting, and visual element picker (Windows WebView2
//! primary; portable read-only fallbacks on other targets).

#[cfg(target_os = "windows")]
use fdl_core::html_embed::{PrepareOptions, prepare_html, prepare_interactive_html};
use fdl_core::html_embed::{PrepareError, check_selector, inspect_html, sha256_hex};
use fdl_core::vfs::PathExt as _;
use gpui::*;
use gpui::prelude::FluentBuilder;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runtime {
    Ready,
    Unsupported,
    #[cfg(windows)]
    Missing,
    #[cfg(windows)]
    CheckFailed,
}

impl Runtime {
    pub fn available(self) -> bool { self == Self::Ready }
    pub fn message(self) -> &'static str {
        use crate::settings::tr;
        match self {
            Self::Ready => "",
            #[cfg(windows)]
            Self::Missing => tr("缺少 Microsoft Edge WebView2 运行时", "Microsoft Edge WebView2 Runtime is missing"),
            #[cfg(windows)]
            Self::CheckFailed => tr("无法检测 WebView2，请检查运行时或系统策略", "WebView2 check failed. Check the runtime or system policy."),
            Self::Unsupported => tr("当前平台仅支持静态预览", "Only static previews are supported on this platform"),
        }
    }
}

// Query the same loader as CreateCoreWebView2EnvironmentWithOptions, once on first HTML use.
// A fresh check after setup does not require restarting PawMD.
thread_local! { static RUNTIME: std::cell::Cell<Option<Runtime>> = const { std::cell::Cell::new(None) }; }

pub fn runtime() -> Runtime {
    RUNTIME.with(|state| state.get().unwrap_or_else(|| {
        let status = probe();
        state.set(Some(status));
        status
    }))
}

#[cfg(not(windows))]
fn probe() -> Runtime { Runtime::Unsupported }

#[cfg(windows)]
fn probe() -> Runtime {
    use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
    use windows::core::{PCWSTR, PWSTR};
    let mut version = PWSTR::null();
    let result = unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) };
    let version = if version.is_null() { String::new() } else { webview2_com::take_pwstr(version) };
    match result {
        Ok(()) if !version.trim().is_empty() => Runtime::Ready,
        Ok(()) => Runtime::Missing,
        Err(e) if e.code() == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND.to_hresult() => Runtime::Missing,
        Err(_) => Runtime::CheckFailed,
    }
}

pub fn runtime_notice(id: u64, status: Runtime) -> AnyElement {
    use crate::design::{Button, ButtonSize, color};
    use crate::settings::tr;
    div().flex().items_center().justify_center().flex_wrap().gap(px(6.)).px(px(8.)).py(px(4.))
        .text_size(px(12.)).text_color(color::muted_foreground()).child(status.message())
        .when(status != Runtime::Unsupported, |row| row
            .child(Button::outline(("webview-install", id)).sized(ButtonSize::Xs)
                .label(tr("下载 WebView2 安装程序", "Get WebView2 installer"))
                .on_click(|_, _, cx| cx.open_url("https://go.microsoft.com/fwlink/p/?LinkId=2124703")))
            .child(Button::ghost(("webview-recheck", id)).sized(ButtonSize::Xs)
                .label(tr("重新检测", "Check again")).on_click(|_, _, cx| {
                    RUNTIME.with(|s| s.set(None));
                    cx.refresh_windows();
                })))
        .into_any_element()
}

const FILE_CACHE_MAX_ENTRIES: usize = 16;
const FILE_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;
const SELECTOR_CACHE_MAX_PER_FILE: usize = 64;

/// Cached inspection result for an HTML attachment + selector (zero per-frame cloning/hashing/parsing).
#[derive(Clone, Debug)]
pub struct CachedHtmlInspect {
    pub bytes: Arc<[u8]>,
    pub sha256: Arc<str>,
    pub has_scripts: bool,
    pub selector_err: Option<PrepareError>,
}

struct FileCacheEntry {
    stamp: (u64, u128),
    bytes: Arc<[u8]>,
    sha256: Arc<str>,
    has_scripts: bool,
    file_err: Option<PrepareError>,
    selectors: HashMap<String, Option<PrepareError>>,
    last_used: u64,
}

#[derive(Default)]
struct HtmlCache {
    entries: HashMap<PathBuf, FileCacheEntry>,
    total_bytes: usize,
}

static HTML_CACHE: LazyLock<RwLock<HtmlCache>> = LazyLock::new(Default::default);
static CACHE_TICK: AtomicU64 = AtomicU64::new(1);

fn next_tick() -> u64 {
    CACHE_TICK.fetch_add(1, Ordering::Relaxed)
}

fn file_stamp(path: &Path) -> Result<(u64, u128), PrepareError> {
    let meta = fdl_core::vfs::metadata(path).map_err(|_| PrepareError::EmptySource)?;
    if !meta.is_file() {
        return Err(PrepareError::EmptySource);
    }
    let len = meta.len();
    if len > fdl_core::store::HTML_EMBED_MAX_BYTES {
        return Err(PrepareError::SourceTooLarge(len as usize));
    }
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(web_time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok((len, mtime_nanos))
}

fn evict_cache_if_needed(cache: &mut HtmlCache) {
    while cache.entries.len() > FILE_CACHE_MAX_ENTRIES || cache.total_bytes > FILE_CACHE_MAX_BYTES {
        let Some(oldest) = cache
            .entries
            .iter()
            .min_by_key(|(_, e)| e.last_used)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        if let Some(removed) = cache.entries.remove(&oldest) {
            cache.total_bytes = cache.total_bytes.saturating_sub(removed.bytes.len());
        }
    }
}

/// Inspect an already-validated HTML attachment path + optional CSS selector
/// through the shared bounded cache (auto-invalidating on exact file length or
/// nanosecond mtime changes).
pub fn inspect_cached(path: &Path, selector: Option<&str>) -> Result<CachedHtmlInspect, PrepareError> {
    let stamp = file_stamp(path)?;
    let sel_key = selector.map(str::trim).unwrap_or("");

    // 1. Fast read-only path: file stamp AND selector check both cached.
    if let Ok(cache) = HTML_CACHE.read()
        && let Some(e) = cache.entries.get(path)
        && e.stamp == stamp
    {
        if let Some(err) = &e.file_err {
            return Err(err.clone());
        }
        if sel_key.is_empty() {
            return Ok(CachedHtmlInspect {
                bytes: e.bytes.clone(),
                sha256: e.sha256.clone(),
                has_scripts: e.has_scripts,
                selector_err: None,
            });
        }
        if let Some(sel_err) = e.selectors.get(sel_key) {
            return Ok(CachedHtmlInspect {
                bytes: e.bytes.clone(),
                sha256: e.sha256.clone(),
                has_scripts: e.has_scripts,
                selector_err: sel_err.clone(),
            });
        }
        // File cached, only this selector needs validation (no disk read, no SHA-256).
        let bytes = e.bytes.clone();
        let sha256 = e.sha256.clone();
        let has_scripts = e.has_scripts;
        drop(cache);
        let raw = String::from_utf8_lossy(&bytes);
        let sel_err = check_selector(&raw, Some(sel_key)).err();
        if let Ok(mut w) = HTML_CACHE.write()
            && let Some(e) = w.entries.get_mut(path)
            && e.stamp == stamp
        {
            if e.selectors.len() >= SELECTOR_CACHE_MAX_PER_FILE {
                e.selectors.clear();
            }
            e.selectors.insert(sel_key.to_string(), sel_err.clone());
            e.last_used = next_tick();
        }
        return Ok(CachedHtmlInspect { bytes, sha256, has_scripts, selector_err: sel_err });
    }

    // 2. Cold miss or file modified on disk: bounded read + single full inspect.
    let raw_bytes = fdl_core::store::read_bounded(path, fdl_core::store::HTML_EMBED_MAX_BYTES)
        .map_err(|_| PrepareError::SourceTooLarge(stamp.0 as usize))?;
    let bytes: Arc<[u8]> = Arc::from(raw_bytes);
    let raw = String::from_utf8_lossy(&bytes);
    let base = inspect_html(&raw, None);
    let (sha256, has_scripts, file_err, sel_err) = match base {
        Ok((sha, js, _)) => {
            let sel_err = if sel_key.is_empty() { None } else { check_selector(&raw, Some(sel_key)).err() };
            (Arc::<str>::from(sha), js, None, sel_err)
        }
        Err(err) => (Arc::<str>::from(""), false, Some(err), None),
    };

    if let Ok(mut w) = HTML_CACHE.write() {
        if let Some(old) = w.entries.remove(path) {
            w.total_bytes = w.total_bytes.saturating_sub(old.bytes.len());
        }
        let mut selectors = HashMap::new();
        if file_err.is_none() && !sel_key.is_empty() {
            selectors.insert(sel_key.to_string(), sel_err.clone());
        }
        let entry_bytes = if file_err.is_some() { Arc::from(&[][..]) } else { bytes.clone() };
        w.total_bytes += entry_bytes.len();
        w.entries.insert(
            path.to_path_buf(),
            FileCacheEntry {
                stamp,
                bytes: entry_bytes,
                sha256: sha256.clone(),
                has_scripts,
                file_err: file_err.clone(),
                selectors,
                last_used: next_tick(),
            },
        );
        evict_cache_if_needed(&mut w);
    }

    if let Some(err) = file_err {
        return Err(err);
    }
    Ok(CachedHtmlInspect { bytes, sha256, has_scripts, selector_err: sel_err })
}

/// Drop cached HTML inspection entries (all when `path` is `None`, or one specific path).
pub fn invalidate_html_cache(path: Option<&Path>) {
    if let Ok(mut w) = HTML_CACHE.write() {
        match path {
            Some(p) => {
                if let Some(old) = w.entries.remove(p) {
                    w.total_bytes = w.total_bytes.saturating_sub(old.bytes.len());
                }
            }
            None => {
                w.entries.clear();
                w.total_bytes = 0;
            }
        }
    }
}

/// Per-session script authorization table keyed strictly by `(canonical_path, sha256)`.
/// Default is ALWAYS disabled; if the attachment content changes by even 1 byte,
/// its SHA-256 changes and trust does not carry over.
static TRUSTED_SCRIPTS: LazyLock<RwLock<HashSet<(String, String)>>> = LazyLock::new(Default::default);

fn canonical_trust_key(path: &Path) -> Option<String> {
    path.fs_canonicalize().ok().map(|p| p.to_string_lossy().to_string())
}

pub fn is_script_trusted(path: &Path, sha256: &str) -> bool {
    if sha256.is_empty() {
        return false;
    }
    let Some(norm) = canonical_trust_key(path) else {
        return false;
    };
    let key = (norm, sha256.to_string());
    TRUSTED_SCRIPTS.read().map(|s| s.contains(&key)).unwrap_or(false)
}

pub fn set_script_trusted(path: &Path, sha256: &str, trusted: bool) {
    if sha256.is_empty() {
        return;
    }
    if let Ok(mut set) = TRUSTED_SCRIPTS.write() {
        if trusted {
            if let Some(norm) = canonical_trust_key(path) {
                set.insert((norm, sha256.to_string()));
            }
        } else {
            if let Some(norm) = canonical_trust_key(path) {
                set.remove(&(norm, sha256.to_string()));
            }
            set.remove(&(path.to_string_lossy().to_string(), sha256.to_string()));
        }
    }
}

/// Stable cache key for a static preview PNG.
pub fn cache_key(
    path: &Path,
    sha256: &str,
    selector: Option<&str>,
    width: u32,
    height: u32,
    allow_scripts: bool,
    presentation_fit: bool,
) -> String {
    let sel = selector.map(str::trim).unwrap_or("");
    let w_bucket = width.max(240).div_ceil(16) * 16;
    let h_bucket = height.max(120).div_ceil(16) * 16;
    let norm = canonical_trust_key(path).unwrap_or_else(|| path.to_string_lossy().to_string());
    let raw = format!(
        "v2|{norm}|{sha256}|{sel}|{w_bucket}x{h_bucket}|s={}|p={}",
        u8::from(allow_scripts),
        u8::from(presentation_fit)
    );
    sha256_hex(raw.as_bytes())[..24].to_string()
}

pub fn cached_preview_path(key: &str) -> PathBuf {
    crate::store::Store::assets_dir().join("thumbs").join("html-embed").join(format!("{key}.png"))
}

pub fn existing_preview(key: &str, path: &Path, info: &CachedHtmlInspect, selector: Option<&str>, scripts_allowed: bool) -> Option<PathBuf> {
    // An imported script-rendered chart can be blank if rendered without permission here.
    if !scripts_allowed && let Some(png) = fdl_core::portable::existing_snapshot(path, &info.sha256, selector) {
        return Some(png);
    }
    let p = cached_preview_path(key);
    p.is_file().then_some(p)
}

/// Keep the imported preview separate from the WebView cache, even on a different DPI or a new device.
pub fn static_view(id: u64, path: &Path, info: &CachedHtmlInspect, selector: Option<&str>, error: Option<String>) -> AnyElement {
    use crate::design::color;
    use crate::settings::tr;
    let png = fdl_core::portable::existing_snapshot(path, &info.sha256, selector);
    let status = runtime();
    div().size_full().flex().flex_col().justify_center().items_center().gap(px(4.))
        .text_size(px(12.)).text_color(color::muted_foreground())
        .when_some(error, |d, e| d.child(e))
        .when(!status.available(), |d| d.child(runtime_notice(id, status)))
        .map(|d| if let Some(png) = png {
            d.child(div().relative().w_full().flex_1().min_h_0().overflow_hidden()
                .child(img(png).absolute().inset_0().size_full().object_fit(ObjectFit::Contain)))
                .child(tr("文档包中的静态预览", "Static preview from the package"))
        } else {
            d.child(tr("没有可用的静态预览，HTML 原件已保留", "No static preview available. The original HTML is preserved."))
        }).into_any_element()
}

pub async fn portable_preview(job: &fdl_core::portable::Capture, cx: &mut AsyncApp) -> anyhow::Result<Vec<u8>> {
    let status = runtime();
    let trusted = is_script_trusted(&job.path, &job.fingerprint);
    if (!status.available() || !trusted)
        && let Some(png) = fdl_core::portable::existing_snapshot(&job.path, &job.fingerprint, job.selector.as_deref()) {
        return crate::store::read_bounded(&png, 32 * 1024 * 1024);
    }
    #[cfg(windows)]
    if status.available() {
        return win::capture(job.bytes.clone(), job.selector.clone(), 1280, 800, trusted, true, cx).await
            .map_err(anyhow::Error::msg);
    }
    let _ = cx;
    anyhow::bail!("{} · {}", status.message(), crate::settings::tr("没有可打包的静态预览", "No saved preview to package"))
}

/// Sidebar bookmark item for interactive full-page HTML mode:
/// Section 1 (`pinned == true`): Top-of-page + selectors pinned by `HtmlEmbed` blocks
/// in this note pointing to the same HTML file.
/// Section 2 (`pinned == false`): Auto-extracted structural outline (`extract_candidates`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtmlBookmarkItem {
    pub selector: Option<String>,
    pub label: String,
    pub pinned: bool,
    pub is_current_cover: bool,
}

fn norm_embed_key(p: &Path) -> PathBuf {
    p.fs_canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn walk_doc_embeds<'a>(blocks: &'a [crate::model::Block], out: &mut Vec<(crate::model::BlockId, &'a crate::model::HtmlEmbed)>) {
    for b in blocks {
        if let crate::model::BlockKind::HtmlEmbed(h) = &b.kind {
            out.push((b.id, h));
        }
        walk_doc_embeds(&b.children, out);
    }
}

/// Build the two-section bookmark sidebar items for an interactive HTML document.
pub fn collect_html_bookmarks(
    doc_blocks: &[crate::model::Block],
    current_block_id: crate::model::BlockId,
    current_path: &Path,
    current_selector: Option<&str>,
    current_label: Option<&str>,
    raw_html: &str,
) -> Vec<HtmlBookmarkItem> {
    let cur_parts: Vec<String> = current_selector
        .map(fdl_core::html_embed::split_selector_list)
        .unwrap_or_default();
    let candidates = fdl_core::html_embed::extract_candidates(raw_html);
    let cand_label = |sel: &str| -> Option<String> {
        candidates.iter().find(|c| c.selector.trim() == sel).map(|c| {
            c.label
                .strip_prefix('<')
                .and_then(|rest| rest.split_once("> "))
                .map(|(_, txt)| txt.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| c.label.clone())
        })
    };
    let mut items = vec![HtmlBookmarkItem {
        selector: None,
        label: crate::settings::tr("整页顶部", "Top of Page").to_string(),
        pinned: true,
        is_current_cover: cur_parts.is_empty(),
    }];
    let mut seen: HashSet<String> = HashSet::new();

    for (idx, sel) in cur_parts.iter().enumerate() {
        if !seen.insert(sel.clone()) {
            continue;
        }
        let label = if cur_parts.len() == 1 {
            current_label
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| cand_label(sel))
                .unwrap_or_else(|| sel.clone())
        } else {
            cand_label(sel).unwrap_or_else(|| sel.clone())
        };
        items.push(HtmlBookmarkItem {
            selector: Some(sel.clone()),
            label,
            pinned: true,
            is_current_cover: idx == 0,
        });
    }

    let target_key = norm_embed_key(current_path);
    let mut all_embeds = Vec::new();
    walk_doc_embeds(doc_blocks, &mut all_embeds);
    for (bid, h) in all_embeds {
        if bid == current_block_id {
            continue;
        }
        let Some(p) = crate::editor::html_embed::resolve_embed_path(&h.src) else { continue };
        if norm_embed_key(&p) != target_key {
            continue;
        }
        let parts = h.selector.as_deref().map(fdl_core::html_embed::split_selector_list).unwrap_or_default();
        for sel in &parts {
            if !seen.insert(sel.clone()) {
                continue;
            }
            let label = if parts.len() == 1 {
                h.label
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| cand_label(sel))
                    .unwrap_or_else(|| sel.clone())
            } else {
                cand_label(sel).unwrap_or_else(|| sel.clone())
            };
            items.push(HtmlBookmarkItem {
                selector: Some(sel.clone()),
                label,
                pinned: true,
                is_current_cover: false,
            });
        }
    }

    for cand in candidates {
        let sel = cand.selector.trim();
        if sel.is_empty() || !seen.insert(sel.to_string()) {
            continue;
        }
        let clean_label = cand
            .label
            .strip_prefix('<')
            .and_then(|rest| rest.split_once("> "))
            .map(|(_, txt)| txt.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or(cand.label);
        items.push(HtmlBookmarkItem {
            selector: Some(sel.to_string()),
            label: clean_label,
            pinned: false,
            is_current_cover: false,
        });
    }
    items
}

/// Shared collapsible two-section bookmark sidebar for interactive full-page HTML mode
/// (used by both Editor and PresentationView).
#[allow(clippy::too_many_arguments)]
pub fn render_bookmark_sidebar<V: 'static>(
    id_prefix: &'static str,
    block_id: crate::model::BlockId,
    width: f32,
    bookmarks: &[HtmlBookmarkItem],
    active_bookmark: Option<&str>,
    on_close: impl Fn(&mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    on_jump: impl Fn(&mut V, Option<String>, &mut Window, &mut Context<V>) + Clone + 'static,
    on_pin: impl Fn(&mut V, Option<String>, Option<String>, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    use crate::design::{Button, ButtonSize, color};
    use crate::editor_theme::Theme;
    use crate::editor_ui::{TipExt, icon};

    let pinned_items: Vec<(usize, &HtmlBookmarkItem)> = bookmarks.iter().enumerate().filter(|(_, it)| it.pinned).collect();
    let outline_items: Vec<(usize, &HtmlBookmarkItem)> = bookmarks.iter().enumerate().filter(|(_, it)| !it.pinned).collect();
    let mut scroll = div()
        .id((id_prefix, block_id.0))
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .px(px(6.))
        .py(px(6.))
        .flex()
        .flex_col()
        .gap(px(2.));

    let add_row = |list: Stateful<Div>, idx: usize, item: &HtmlBookmarkItem, subtle: bool, cx: &mut Context<V>| {
        let is_cur = active_bookmark == item.selector.as_deref();
        let sel_click = item.selector.clone();
        let sel_pin = item.selector.clone();
        let lbl_pin = item.selector.as_ref().map(|_| item.label.clone());
        let is_cover = item.is_current_cover;
        let jump_cb = on_jump.clone();
        let pin_cb = on_pin.clone();
        let row_key = block_id.0.wrapping_mul(1000).wrapping_add(idx as u64);
        let text_col = if is_cur {
            Theme::primary()
        } else if subtle {
            color::muted_foreground()
        } else {
            Theme::text()
        };
        list.child(
            div()
                .id((if subtle { "bm-out" } else { "bm-pin" }, row_key))
                .w_full()
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .cursor_pointer()
                .when(is_cur, |d| d.bg(color::muted()))
                .when(!is_cur, |d| d.hover(|s| s.bg(color::muted())))
                .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                    cx.stop_propagation();
                    jump_cb(v, sel_click.clone(), window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.))
                        .font_weight(if is_cur { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(text_col)
                        .child(item.label.clone()),
                )
                .when(is_cover, |d| {
                    d.child(
                        div()
                            .id(("bm-cover-mark", row_key))
                            .flex_none()
                            .flex()
                            .items_center()
                            .tip_above(crate::settings::tr("当前静态封面", "Current static cover"), None)
                            .child(icon("pin-filled", 12., Theme::primary())),
                    )
                })
                .when(!is_cover && is_cur, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Button::ghost((if subtle { "bm-set-o" } else { "bm-set-p" }, row_key))
                                    .sized(ButtonSize::Xs)
                                    .icon("pin")
                                    .tip_above(crate::settings::tr("设为静态封面", "Pin as static cover"), None)
                                    .on_click(cx.listener(move |v, _, window, cx| {
                                        pin_cb(v, sel_pin.clone(), lbl_pin.clone(), window, cx);
                                    })),
                            ),
                    )
                }),
        )
    };

    scroll = scroll.child(
        div()
            .px(px(8.))
            .pt(px(2.))
            .pb(px(3.))
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color::muted_foreground())
            .child(crate::settings::tr("已固定选区", "Pinned")),
    );
    for (idx, item) in pinned_items {
        scroll = add_row(scroll, idx, item, false, cx);
    }

    if !outline_items.is_empty() {
        scroll = scroll.child(
            div()
                .mt(px(6.))
                .pt(px(8.))
                .border_t_1()
                .border_color(color::border())
                .px(px(8.))
                .pb(px(3.))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color::muted_foreground())
                .child(crate::settings::tr("文档目录", "Outline")),
        );
        for (idx, item) in outline_items {
            scroll = add_row(scroll, idx, item, true, cx);
        }
    }

    div()
        .w(px(width))
        .flex_none()
        .h_full()
        .border_r_1()
        .border_color(color::border())
        .bg(Theme::bg_body())
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .h(px(32.))
                .flex_none()
                .px(px(10.))
                .border_b_1()
                .border_color(color::border())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(Theme::text())
                        .child(icon("sidebar", 13., color::muted_foreground()))
                        .child(crate::settings::tr("书签导航", "Bookmarks")),
                )
                .child(
                    Button::ghost(("bm-sidebar-close", block_id.0))
                        .sized(ButtonSize::Xs)
                        .icon("chevron-left")
                        .tip_above(crate::settings::tr("收起侧栏", "Collapse sidebar"), None)
                        .on_click(cx.listener(move |v, _, window, cx| {
                            on_close(v, window, cx);
                        })),
                ),
        )
        .child(scroll)
        .into_any_element()
}

/// Element node in the ancestor chain returned by the visual region picker.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct PickerNode {
    pub selector: String,
    pub label: String,
    #[serde(default)]
    pub width: f32,
    #[serde(default)]
    pub height: f32,
}

/// Render a static PNG preview of `html_bytes` into `out_path` using an ephemeral
/// offscreen sandboxed WebView2 on Windows.
#[allow(clippy::too_many_arguments)]
pub async fn render_preview(
    html_bytes: Arc<[u8]>,
    selector: Option<String>,
    width: u32,
    height: u32,
    allow_scripts: bool,
    presentation_fit: bool,
    out_path: PathBuf,
    cx: &mut AsyncApp,
) -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        let png = win::capture(html_bytes, selector, width, height, allow_scripts, presentation_fit, cx).await?;
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = out_path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, png).map_err(|e| format!("Write preview failed: {e}"))?;
        if let Err(e) = std::fs::rename(&tmp, &out_path) {
            let _ = std::fs::remove_file(tmp);
            return Err(format!("Save preview failed: {e}"));
        }
        Ok(out_path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (html_bytes, selector, width, height, allow_scripts, presentation_fit, out_path, cx);
        Err(crate::settings::tr("当前平台暂不支持原位 HTML 网页渲染，已以静态摘要显示", "In-place HTML rendering is not supported on this platform; showing summary fallback").into())
    }
}

/// In-place interactive sandboxed WebView2 hosted inside a clipping child HWND.
pub struct InteractiveView {
    #[cfg(target_os = "windows")]
    inner: win::InteractiveInner,
}

impl InteractiveView {
    pub async fn open(
        parent_hwnd: usize,
        html_bytes: Arc<[u8]>,
        bookmarks: Vec<String>,
        initial_selector: Option<String>,
        allow_scripts: bool,
        presentation_fit: bool,
        cx: &mut AsyncApp,
    ) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        {
            let inner = win::InteractiveInner::open(
                parent_hwnd,
                html_bytes,
                bookmarks,
                initial_selector,
                allow_scripts,
                presentation_fit,
                cx,
            )
            .await?;
            Ok(Self { inner })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (parent_hwnd, html_bytes, bookmarks, initial_selector, allow_scripts, presentation_fit, cx);
            Err(crate::settings::tr("当前平台暂不支持原位 HTML 交互视图", "In-place interactive HTML view is not supported on this platform").into())
        }
    }

    /// Scroll the interactive full-page HTML to a pre-registered bookmark selector
    /// (or top of page when `selector` is `None`). Works even with scripts disabled.
    pub fn jump_to_bookmark(&self, selector: Option<&str>) {
        #[cfg(target_os = "windows")]
        self.inner.jump_to_bookmark(selector);
        #[cfg(not(target_os = "windows"))]
        let _ = selector;
    }

    pub fn sync_bounds(&self, content: Bounds<Pixels>, clip: Bounds<Pixels>, scale: f32, visible: bool) {
        #[cfg(target_os = "windows")]
        self.inner.sync_bounds(content, clip, scale, visible);
        #[cfg(not(target_os = "windows"))]
        let _ = (content, clip, scale, visible);
    }

    pub fn hide(&self) {
        #[cfg(target_os = "windows")]
        self.inner.hide();
    }

    pub fn take_escape_requested(&self) -> bool {
        #[cfg(target_os = "windows")]
        { self.inner.take_escape_requested() }
        #[cfg(not(target_os = "windows"))]
        { false }
    }

    pub fn focus_webview(&self) {
        #[cfg(target_os = "windows")]
        self.inner.focus_webview();
    }

    pub fn close(&mut self, restore_parent_hwnd: usize) {
        #[cfg(target_os = "windows")]
        self.inner.close(restore_parent_hwnd);
        #[cfg(not(target_os = "windows"))]
        let _ = restore_parent_hwnd;
    }
}

/// Visual region picker hosting a script-stripped HTML preview with a trusted
/// highlight/click overlay.
pub struct PickerView {
    #[cfg(target_os = "windows")]
    inner: win::PickerInner,
}

impl PickerView {
    pub async fn open(
        parent_hwnd: usize,
        html_bytes: Arc<[u8]>,
        initial_selector: Option<String>,
        cx: &mut AsyncApp,
    ) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        {
            let inner = win::PickerInner::open(parent_hwnd, html_bytes, initial_selector, cx).await?;
            Ok(Self { inner })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (parent_hwnd, html_bytes, initial_selector, cx);
            Err(crate::settings::tr("当前平台请使用下方候选列表或选择器输入", "Use the candidate list or CSS selector input on this platform").into())
        }
    }

    pub fn sync_bounds(&self, content: Bounds<Pixels>, scale: f32, visible: bool) {
        #[cfg(target_os = "windows")]
        self.inner.sync_bounds(content, scale, visible);
        #[cfg(not(target_os = "windows"))]
        let _ = (content, scale, visible);
    }

    pub fn highlight_selector(&self, selector: Option<&str>) {
        #[cfg(target_os = "windows")]
        self.inner.highlight_selector(selector);
        #[cfg(not(target_os = "windows"))]
        let _ = selector;
    }

    pub fn poll_picked(&self) -> Option<Vec<PickerNode>> {
        #[cfg(target_os = "windows")]
        { self.inner.poll_picked() }
        #[cfg(not(target_os = "windows"))]
        { None }
    }

    pub fn take_escape_requested(&self) -> bool {
        #[cfg(target_os = "windows")]
        { self.inner.take_escape_requested() }
        #[cfg(not(target_os = "windows"))]
        { false }
    }

    pub fn close(&mut self, restore_parent_hwnd: usize) {
        #[cfg(target_os = "windows")]
        self.inner.close(restore_parent_hwnd);
        #[cfg(not(target_os = "windows"))]
        let _ = restore_parent_hwnd;
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn percent_encode_fragment(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for b in id.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'~') {
            out.push(*b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Strictly validate a dynamic interactive shell URL (`shell_base`, `?bm=top`, or `?bm=<idx>`
/// with optional `&r=<u64>` cache-buster). Returns `Some(None)` for top-of-page,
/// `Some(Some(anchor_id))` for a pre-validated DOM anchor, or `None` to reject (fail-closed).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn parse_shell_jump<'a>(uri: &str, shell_base: &str, anchors: &'a [String]) -> Option<Option<&'a str>> {
    if uri == shell_base {
        return Some(None);
    }
    let query = uri.strip_prefix(shell_base)?.strip_prefix('?')?;
    let mut bm: Option<&str> = None;
    for part in query.split('&') {
        if let Some(v) = part.strip_prefix("bm=") {
            if bm.is_some() {
                return None;
            }
            bm = Some(v);
        } else {
            let v = part.strip_prefix("r=")?;
            if v.is_empty() || v.parse::<u64>().is_err() {
                return None;
            }
        }
    }
    match bm? {
        "top" => Some(None),
        idx_str => {
            let idx: usize = idx_str.parse().ok()?;
            anchors.get(idx).map(|id| Some(id.as_str()))
        }
    }
}

/// Allow same-document `#fragment` navigations inside the sandboxed iframe while
/// blocking any URL whose base differs from the pre-authorized virtual routes.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_allowed_frame_uri(uri: &str, allowed_urls: &[String]) -> bool {
    let base = uri.split('#').next().unwrap_or(uri);
    allowed_urls.iter().any(|u| u == base)
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use fdl_core::html_embed::{csp_policy, prepare_picker_html, shell_html};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;
    use web_time::Instant;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{
        AcceleratorKeyPressedEventHandler, AddScriptToExecuteOnDocumentCreatedCompletedHandler,
        CapturePreviewCompletedHandler, CreateCoreWebView2ControllerCompletedHandler,
        CreateCoreWebView2EnvironmentCompletedHandler, DownloadStartingEventHandler,
        NavigationCompletedEventHandler, NavigationStartingEventHandler,
        NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
        WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
    };
    use windows::Win32::Foundation::{E_POINTER, HWND, RECT};
    use windows::Win32::System::Com::{IStream, STREAM_SEEK_SET};
    use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW,
        SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, Result as WinResult, w};

    #[link(name = "shlwapi")]
    unsafe extern "system" {
        fn SHCreateMemStream(pinit: *const u8, cbinit: u32) -> *mut core::ffi::c_void;
    }

    type Slot<T> = Rc<RefCell<Option<T>>>;
    const LOAD_TIMEOUT: Duration = Duration::from_secs(15);
    static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

    /// Shared WebView2 environment plus one hidden, locked-down keepalive controller
    /// so `msedgewebview2.exe` stays warm across static previews instead of shutting
    /// down after every preview (which caused 4s cold starts and `ERROR_BUSY`).
    struct SharedEnv {
        env: ICoreWebView2Environment,
        keepalive_host: HWND,
        keepalive_ctl: ICoreWebView2Controller,
        _profile_lock: std::fs::File,
    }

    impl Drop for SharedEnv {
        fn drop(&mut self) {
            unsafe {
                let _ = self.keepalive_ctl.Close();
                let _ = DestroyWindow(self.keepalive_host);
            }
        }
    }

    struct LocalBusyGuard(&'static std::thread::LocalKey<std::cell::Cell<bool>>);
    impl Drop for LocalBusyGuard {
        fn drop(&mut self) {
            self.0.with(|b| b.set(false));
        }
    }

    async fn acquire_local(flag: &'static std::thread::LocalKey<std::cell::Cell<bool>>, cx: &mut AsyncApp) -> LocalBusyGuard {
        loop {
            if !flag.with(|b| b.get()) {
                flag.with(|b| b.set(true));
                return LocalBusyGuard(flag);
            }
            cx.background_executor().timer(Duration::from_millis(10)).await;
        }
    }

    thread_local! {
        static SHARED_ENV: RefCell<Option<SharedEnv>> = const { RefCell::new(None) };
        static ENV_INIT_BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static PREVIEW_BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    async fn wait<T>(slot: &Slot<T>, limit: Option<Duration>, cx: &mut AsyncApp) -> Option<T> {
        let started = Instant::now();
        loop {
            if let Some(v) = slot.borrow_mut().take() {
                return Some(v);
            }
            if limit.is_some_and(|l| started.elapsed() > l) {
                return None;
            }
            cx.background_executor().timer(Duration::from_millis(8)).await;
        }
    }

    fn mem_stream(data: &[u8]) -> Result<IStream, String> {
        let len = u32::try_from(data.len()).map_err(|_| "HTML buffer exceeds 4 GB".to_string())?;
        let ptr = unsafe { SHCreateMemStream(if data.is_empty() { core::ptr::null() } else { data.as_ptr() }, len) };
        if ptr.is_null() {
            return Err("SHCreateMemStream returned null".into());
        }
        Ok(unsafe { IStream::from_raw(ptr) })
    }

    fn read_stream_all(stream: &IStream) -> Result<Vec<u8>, String> {
        unsafe {
            let mut pos = 0u64;
            stream.Seek(0, STREAM_SEEK_SET, Some(&mut pos)).map_err(|e| format!("Stream seek failed: {e}"))?;
            let mut out = Vec::new();
            let mut chunk = [0u8; 16384];
            loop {
                let mut read = 0u32;
                let hr = stream.Read(chunk.as_mut_ptr() as *mut core::ffi::c_void, chunk.len() as u32, Some(&mut read));
                if hr.is_err() || read == 0 {
                    break;
                }
                out.extend_from_slice(&chunk[..read as usize]);
            }
            Ok(out)
        }
    }

    fn create_offscreen_host(w: i32, h: i32) -> Result<HWND, String> {
        unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                -20000,
                -20000,
                w,
                h,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(|e| format!("Offscreen host failed: {e}"))
    }

    // Each active instance holds an exclusive handle. Reuse free profiles across
    // launches without guessing whether another instance's directory is stale.
    fn reserve_embed_profile() -> std::io::Result<(PathBuf, std::fs::File)> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;
        let base = dirs::data_local_dir().unwrap_or_else(fdl_core::vfs::temp_dir)
            .join("pawmd").join("WebView2-Embed");
        std::fs::create_dir_all(&base)?;
        for n in 0u32.. {
            let lock = std::fs::OpenOptions::new().write(true).create(true).truncate(false)
                .share_mode(0).open(base.join(format!("profile-{n}.lock")));
            match lock {
                Ok(file) => return Ok((base.join(format!("profile-{n}")), file)),
                Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::other("No WebView2 profile available"))
    }

    async fn get_or_create_env(cx: &mut AsyncApp) -> Result<ICoreWebView2Environment, String> {
        if let Some(env) = SHARED_ENV.with(|c| c.borrow().as_ref().map(|s| s.env.clone())) {
            return Ok(env);
        }
        let _guard = acquire_local(&ENV_INIT_BUSY, cx).await;
        if let Some(env) = SHARED_ENV.with(|c| c.borrow().as_ref().map(|s| s.env.clone())) {
            return Ok(env);
        }
        let (data, profile_lock) = reserve_embed_profile().map_err(|e| format!("WebView2 profile: {e}"))?;
        let opts = webview2_com::CoreWebView2EnvironmentOptions::default();
        unsafe {
            // Hard network/DNS/proxy isolation at Chromium level: avoids 4s Windows WPAD/DNS stalls
            // on synthetic https://pawmd-embed.invalid URLs and reinforces offline sandboxing.
            opts.set_additional_browser_arguments("--no-proxy-server --host-resolver-rules=\"MAP * ~NOTFOUND\"".into());
        }
        let env_opts: ICoreWebView2EnvironmentOptions = opts.into();
        let failed = |e: windows::core::Error| format!("WebView2: {e}");
        let mut delays = [250, 500, 1000].into_iter();
        let env = loop {
            let env_slot: Slot<WinResult<ICoreWebView2Environment>> = Rc::default();
            let s = env_slot.clone();
            let made = unsafe {
                CreateCoreWebView2EnvironmentWithOptions(
                    PCWSTR::null(),
                    &HSTRING::from(data.as_os_str()),
                    &env_opts,
                    &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
                        *s.borrow_mut() = Some(hr.and_then(|_| env.ok_or_else(|| windows::core::Error::from(E_POINTER))));
                        Ok(())
                    })),
                )
            };
            made.map_err(failed)?;
            match wait(&env_slot, Some(LOAD_TIMEOUT), cx).await {
                Some(Ok(env)) => break env,
                Some(Err(e)) if e.code() == windows::Win32::Foundation::ERROR_BUSY.to_hresult() => {
                    let Some(ms) = delays.next() else { return Err(failed(e)) };
                    cx.background_executor().timer(Duration::from_millis(ms)).await;
                }
                Some(Err(e)) => return Err(failed(e)),
                None => return Err(crate::settings::tr("WebView2 启动超时", "WebView2 startup timed out").into()),
            }
        };

        // Keep one hidden, locked-down blank controller alive so msedgewebview2.exe
        // does not tear down and lock the user data folder between previews.
        let keepalive_host = create_offscreen_host(1, 1)?;
        let keepalive_ctl = match create_controller_with(&env, keepalive_host, cx).await {
            Ok(ctl) => ctl,
            Err(e) => {
                unsafe { let _ = DestroyWindow(keepalive_host); }
                return Err(format!("WebView2 controller error: {e}"));
            }
        };
        unsafe {
            let _ = keepalive_ctl.SetIsVisible(false);
            if let Ok(web) = keepalive_ctl.CoreWebView2()
                && let Ok(settings) = web.Settings()
            {
                let _ = settings.SetIsScriptEnabled(false);
                let _ = settings.SetAreHostObjectsAllowed(false);
                let _ = settings.SetIsWebMessageEnabled(false);
                let _ = settings.SetAreDevToolsEnabled(false);
            }
        }
        SHARED_ENV.with(|c| {
            *c.borrow_mut() = Some(SharedEnv { env: env.clone(), keepalive_host, keepalive_ctl, _profile_lock: profile_lock });
        });
        Ok(env)
    }

    async fn create_controller_with(
        env: &ICoreWebView2Environment,
        host: HWND,
        cx: &mut AsyncApp,
    ) -> WinResult<ICoreWebView2Controller> {
        let ctl_slot: Slot<WinResult<ICoreWebView2Controller>> = Rc::default();
        let s = ctl_slot.clone();
        unsafe {
            env.CreateCoreWebView2Controller(
                host,
                &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, c| {
                    *s.borrow_mut() = Some(hr.and_then(|_| c.ok_or_else(|| windows::core::Error::from(E_POINTER))));
                    Ok(())
                })),
            )?;
        }
        wait(&ctl_slot, Some(LOAD_TIMEOUT), cx)
            .await
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::ERROR_TIMEOUT))?
    }

    async fn create_embed_controller(host: HWND, cx: &mut AsyncApp) -> Result<(ICoreWebView2Environment, ICoreWebView2Controller), String> {
        let mut had_cached = SHARED_ENV.with(|c| c.borrow().is_some());
        let mut delays = [250, 500, 1000].into_iter();
        loop {
            let env = get_or_create_env(cx).await?;
            match create_controller_with(&env, host, cx).await {
                Ok(ctl) => return Ok((env, ctl)),
                Err(e) if e.code() == windows::Win32::Foundation::ERROR_BUSY.to_hresult() => {
                    SHARED_ENV.with(|c| *c.borrow_mut() = None);
                    had_cached = false;
                    let Some(ms) = delays.next() else { return Err(format!("WebView2 controller error: {e}")) };
                    cx.background_executor().timer(Duration::from_millis(ms)).await;
                }
                Err(_) if had_cached => {
                    // Recreate a cached environment once if its browser has exited.
                    had_cached = false;
                    SHARED_ENV.with(|c| *c.borrow_mut() = None);
                    cx.background_executor().timer(Duration::from_millis(150)).await;
                }
                Err(e) => return Err(format!("WebView2 controller error: {e}")),
            }
        }
    }

    #[derive(Clone)]
    struct DynamicShell {
        shell_base: String,
        content_url: String,
        allow_scripts: bool,
        shell_headers: String,
        anchors: Arc<Vec<String>>,
    }

    /// Lock down a WebView2 instance (fail-closed: ANY critical isolation failure
    /// aborts setup so the page is NEVER navigated without full sandboxing):
    /// - Intercepts ALL requests via `WebResourceRequested`: serves ONLY `allowed_pages`, blocks every external/local URL with 403.
    /// - Blocks navigation to any URL outside `allowed_nav_urls`.
    /// - Blocks popups (`NewWindowRequested`), downloads (`DownloadStarting`), permissions (`PermissionRequested`), host objects, DevTools, context menus, and browser accelerator keys.
    /// - Disables WebMessage in content mode; enables it ONLY for the script-stripped picker.
    fn lockdown_webview(
        env: &ICoreWebView2Environment,
        web: &ICoreWebView2,
        allow_scripts: bool,
        allow_web_message: bool,
        routes: Vec<(String, Vec<u8>, String)>,
        dynamic_shell: Option<DynamicShell>,
    ) -> Result<(), String> {
        unsafe {
            let settings = web.Settings().map_err(|e| format!("WebView2 settings unavailable: {e}"))?;
            settings.SetIsScriptEnabled(allow_scripts).map_err(|e| format!("SetIsScriptEnabled failed: {e}"))?;
            settings.SetAreHostObjectsAllowed(false).map_err(|e| format!("SetAreHostObjectsAllowed failed: {e}"))?;
            settings.SetIsWebMessageEnabled(allow_web_message).map_err(|e| format!("SetIsWebMessageEnabled failed: {e}"))?;
            settings.SetAreDefaultContextMenusEnabled(false).map_err(|e| format!("SetAreDefaultContextMenusEnabled failed: {e}"))?;
            settings.SetAreDevToolsEnabled(false).map_err(|e| format!("SetAreDevToolsEnabled failed: {e}"))?;
            settings.SetIsStatusBarEnabled(false).map_err(|e| format!("SetIsStatusBarEnabled failed: {e}"))?;
            settings.SetAreDefaultScriptDialogsEnabled(false).map_err(|e| format!("SetAreDefaultScriptDialogsEnabled failed: {e}"))?;
            settings.SetIsBuiltInErrorPageEnabled(false).map_err(|e| format!("SetIsBuiltInErrorPageEnabled failed: {e}"))?;
            if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
            }

            web.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
                .map_err(|e| format!("AddWebResourceRequestedFilter failed: {e}"))?;

            let allowed_urls: Vec<String> = routes.iter().map(|(u, _, _)| u.clone()).collect();
            let env_clone = env.clone();
            let ds_req = dynamic_shell.clone();
            let mut tok = 0i64;
            web.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let Ok(req) = args.Request() else { return Ok(()) };
                    let mut uri_raw = PWSTR::null();
                    let uri = if req.Uri(&mut uri_raw).is_ok() && !uri_raw.is_null() {
                        let s = uri_raw.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(uri_raw.0 as *const _));
                        s
                    } else {
                        String::new()
                    };
                    let mut responded = false;
                    let req_base = uri.split('#').next().unwrap_or(&uri);
                    if let Some((_, body, headers)) = routes.iter().find(|(u, _, _)| u == req_base)
                        && let Ok(stream) = mem_stream(body)
                        && let Ok(resp) = env_clone.CreateWebResourceResponse(
                            &stream,
                            200,
                            w!("OK"),
                            &HSTRING::from(headers.as_str()),
                        )
                        && args.SetResponse(&resp).is_ok()
                    {
                        responded = true;
                    } else if let Some(ds) = &ds_req
                        && let Some(anchor) = parse_shell_jump(req_base, &ds.shell_base, &ds.anchors)
                    {
                        let iframe_url = match anchor {
                            Some(id) => format!("{}#{}", ds.content_url, percent_encode_fragment(id)),
                            None => ds.content_url.clone(),
                        };
                        let body = shell_html(&iframe_url, ds.allow_scripts).into_bytes();
                        if let Ok(stream) = mem_stream(&body)
                            && let Ok(resp) = env_clone.CreateWebResourceResponse(
                                &stream,
                                200,
                                w!("OK"),
                                &HSTRING::from(ds.shell_headers.as_str()),
                            )
                            && args.SetResponse(&resp).is_ok()
                        {
                            responded = true;
                        }
                    }
                    if !responded {
                        // Fail-closed: block ALL external/network/file/ws or failed requests.
                        if let Ok(resp) = env_clone.CreateWebResourceResponse(
                            None::<&IStream>,
                            403,
                            w!("Blocked"),
                            w!("Content-Type: text/plain\r\nX-Content-Type-Options: nosniff"),
                        ) {
                            let _ = args.SetResponse(&resp);
                        }
                    }
                    Ok(())
                })),
                &mut tok,
            )
            .map_err(|e| format!("WebResourceRequested failed: {e}"))?;

            let nav_urls = allowed_urls.clone();
            let ds_nav = dynamic_shell.clone();
            let mut nav_tok = 0i64;
            web.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut uri_raw = PWSTR::null();
                    let uri = if args.Uri(&mut uri_raw).is_ok() && !uri_raw.is_null() {
                        let s = uri_raw.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(uri_raw.0 as *const _));
                        s
                    } else {
                        String::new()
                    };
                    let ok = nav_urls.iter().any(|u| u == &uri)
                        || ds_nav
                            .as_ref()
                            .is_some_and(|ds| parse_shell_jump(&uri, &ds.shell_base, &ds.anchors).is_some());
                    if !ok {
                        let _ = args.SetCancel(true);
                    }
                    Ok(())
                })),
                &mut nav_tok,
            )
            .map_err(|e| format!("NavigationStarting isolation failed: {e}"))?;

            let frame_urls = allowed_urls;
            let mut frame_tok = 0i64;
            web.add_FrameNavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut uri_raw = PWSTR::null();
                    let uri = if args.Uri(&mut uri_raw).is_ok() && !uri_raw.is_null() {
                        let s = uri_raw.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(uri_raw.0 as *const _));
                        s
                    } else {
                        String::new()
                    };
                    if !is_allowed_frame_uri(&uri, &frame_urls) {
                        let _ = args.SetCancel(true);
                    }
                    Ok(())
                })),
                &mut frame_tok,
            )
            .map_err(|e| format!("FrameNavigationStarting isolation failed: {e}"))?;

            let mut nw_tok = 0i64;
            web.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let _ = args.SetHandled(true);
                    }
                    Ok(())
                })),
                &mut nw_tok,
            )
            .map_err(|e| format!("NewWindowRequested isolation failed: {e}"))?;

            let mut perm_tok = 0i64;
            web.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let _ = args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY);
                    }
                    Ok(())
                })),
                &mut perm_tok,
            )
            .map_err(|e| format!("PermissionRequested isolation failed: {e}"))?;

            let web4 = web.cast::<ICoreWebView2_4>().map_err(|e| format!("ICoreWebView2_4 unavailable for download isolation: {e}"))?;
            let mut dl_tok = 0i64;
            web4.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let _ = args.SetCancel(true);
                        let _ = args.SetHandled(true);
                    }
                    Ok(())
                })),
                &mut dl_tok,
            )
            .map_err(|e| format!("DownloadStarting isolation failed: {e}"))?;
        }
        Ok(())
    }

    fn build_sandboxed_routes(
        raw_html: &str,
        selector: Option<&str>,
        allow_scripts: bool,
        presentation_fit: bool,
    ) -> Result<(String, Vec<(String, Vec<u8>, String)>), String> {
        let prepared = prepare_html(
            raw_html,
            &PrepareOptions { selector, allow_scripts, presentation_fit },
        )
        .map_err(|e| e.to_string())?;
        let tok = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
        let shell_url = format!("https://pawmd-embed.invalid/shell/{tok}");
        let content_url = format!("https://pawmd-embed.invalid/content/{tok}");
        let shell = shell_html(&content_url, allow_scripts);
        let shell_headers = "Content-Type: text/html; charset=utf-8\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; frame-src https://pawmd-embed.invalid; style-src 'unsafe-inline'; script-src 'none'".to_string();
        let content_headers = format!(
            "Content-Type: text/html; charset=utf-8\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: {}",
            csp_policy(allow_scripts)
        );
        Ok((
            shell_url.clone(),
            vec![
                (shell_url, shell.into_bytes(), shell_headers),
                (content_url, prepared.html.into_bytes(), content_headers),
            ],
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn capture(
        html_bytes: Arc<[u8]>,
        selector: Option<String>,
        width: u32,
        height: u32,
        allow_scripts: bool,
        presentation_fit: bool,
        cx: &mut AsyncApp,
    ) -> Result<Vec<u8>, String> {
        let raw_html = String::from_utf8_lossy(&html_bytes).into_owned();
        let (shell_url, routes) = build_sandboxed_routes(&raw_html, selector.as_deref(), allow_scripts, presentation_fit)?;
        let w = width.clamp(240, 1920) as i32;
        let h = height.clamp(120, 1800) as i32;
        let preview_scale: f64 = 1.5;
        let phys_w = ((w as f64) * preview_scale).round() as i32;
        let phys_h = ((h as f64) * preview_scale).round() as i32;

        let _preview_guard = acquire_local(&PREVIEW_BUSY, cx).await;
        let host = create_offscreen_host(phys_w, phys_h)?;

        let res = render_preview_in(host, &shell_url, routes, phys_w, phys_h, preview_scale, allow_scripts, cx).await;
        unsafe {
            let _ = DestroyWindow(host);
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    async fn render_preview_in(
        host: HWND,
        shell_url: &str,
        routes: Vec<(String, Vec<u8>, String)>,
        w: i32,
        h: i32,
        scale: f64,
        allow_scripts: bool,
        cx: &mut AsyncApp,
    ) -> Result<Vec<u8>, String> {
        let (env, controller) = create_embed_controller(host, cx).await?;
        let res = async {
            let web = unsafe {
                if let Ok(ctl3) = controller.cast::<ICoreWebView2Controller3>() {
                    let _ = ctl3.SetShouldDetectMonitorScaleChanges(false);
                    let _ = ctl3.SetRasterizationScale(scale);
                }
                let _ = controller.SetBounds(RECT { left: 0, top: 0, right: w, bottom: h });
                let _ = controller.SetIsVisible(true);
                controller.CoreWebView2().map_err(|e| format!("CoreWebView2 error: {e}"))?
            };
            lockdown_webview(&env, &web, allow_scripts, false, routes, None)?;

            let nav_slot: Slot<bool> = Rc::default();
            let s = nav_slot.clone();
            let mut tok = 0i64;
            unsafe {
                web.add_NavigationCompleted(
                    &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                        let mut ok = BOOL(0);
                        if let Some(a) = args {
                            let _ = a.IsSuccess(&mut ok);
                        }
                        *s.borrow_mut() = Some(ok.as_bool());
                        Ok(())
                    })),
                    &mut tok,
                )
                .map_err(|e| format!("NavigationCompleted failed: {e}"))?;
                web.Navigate(&HSTRING::from(shell_url)).map_err(|e| format!("Navigate failed: {e}"))?;
            }
            match wait(&nav_slot, Some(LOAD_TIMEOUT), cx).await {
                Some(true) => {}
                Some(false) => return Err("HTML preview navigation failed".into()),
                None => return Err("HTML preview navigation timeout".into()),
            }
            // Wait briefly for SVG/CSS/iframe layout (and authorized scripts) to paint.
            cx.background_executor().timer(Duration::from_millis(if allow_scripts { 260 } else { 140 })).await;

            let stream = mem_stream(&[])?;
            let cap_slot: Slot<bool> = Rc::default();
            let s = cap_slot.clone();
            unsafe {
                web.CapturePreview(
                    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                    &stream,
                    &CapturePreviewCompletedHandler::create(Box::new(move |hr| {
                        *s.borrow_mut() = Some(hr.is_ok());
                        Ok(())
                    })),
                )
                .map_err(|e| format!("CapturePreview failed: {e}"))?;
            }
            if !wait(&cap_slot, Some(LOAD_TIMEOUT), cx).await.unwrap_or(false) {
                return Err("CapturePreview failed".into());
            }
            let png_bytes = read_stream_all(&stream)?;
            if png_bytes.is_empty() {
                return Err("Captured empty preview".into());
            }
            Ok(png_bytes)
        }
        .await;

        unsafe {
            let _ = controller.Close();
        }
        res
    }

    pub struct InteractiveInner {
        host: HWND,
        controller: Option<ICoreWebView2Controller>,
        web: Option<ICoreWebView2>,
        shell_base: String,
        bookmark_indices: HashMap<String, usize>,
        jump_seq: AtomicU64,
        escape_requested: Arc<AtomicBool>,
    }

    impl InteractiveInner {
        pub async fn open(
            parent_hwnd: usize,
            html_bytes: Arc<[u8]>,
            bookmarks: Vec<String>,
            initial_selector: Option<String>,
            allow_scripts: bool,
            presentation_fit: bool,
            cx: &mut AsyncApp,
        ) -> Result<Self, String> {
            if parent_hwnd == 0 {
                return Err("Missing parent window handle".into());
            }
            let raw_html = String::from_utf8_lossy(&html_bytes).into_owned();
            let bm_refs: Vec<&str> = bookmarks.iter().map(String::as_str).collect();
            let initial_first = initial_selector
                .as_deref()
                .and_then(|s| fdl_core::html_embed::split_selector_list(s).into_iter().next());
            let prepared = prepare_interactive_html(
                &raw_html,
                &bm_refs,
                initial_first.as_deref(),
                allow_scripts,
                presentation_fit,
            )
            .map_err(|e| e.to_string())?;
            let tok = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
            let shell_base = format!("https://pawmd-embed.invalid/shell/{tok}");
            let content_url = format!("https://pawmd-embed.invalid/content/{tok}");
            let shell_headers = "Content-Type: text/html; charset=utf-8\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; frame-src https://pawmd-embed.invalid; style-src 'unsafe-inline'; script-src 'none'".to_string();
            let content_headers = format!(
                "Content-Type: text/html; charset=utf-8\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: {}",
                csp_policy(allow_scripts)
            );
            let mut anchors = Vec::with_capacity(prepared.anchors.len());
            let mut bookmark_indices = HashMap::with_capacity(prepared.anchors.len());
            for a in prepared.anchors {
                let idx = anchors.len();
                anchors.push(a.anchor_id);
                bookmark_indices.insert(a.selector, idx);
            }
            let initial_url = match initial_first
                .as_deref()
                .and_then(|s| bookmark_indices.get(s).copied())
            {
                Some(idx) => format!("{shell_base}?bm={idx}"),
                None => shell_base.clone(),
            };
            let dynamic_shell = DynamicShell {
                shell_base: shell_base.clone(),
                content_url: content_url.clone(),
                allow_scripts,
                shell_headers,
                anchors: Arc::new(anchors),
            };
            let routes = vec![(content_url, prepared.html.into_bytes(), content_headers)];

            let parent = HWND(parent_hwnd as *mut core::ffi::c_void);
            // Clipping child window: clips WebView2 cleanly at scroll/header/sidebar edges.
            let host = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    PCWSTR::null(),
                    WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                    0,
                    0,
                    1,
                    1,
                    Some(parent),
                    None,
                    None,
                    None,
                )
            }
            .map_err(|e| format!("Child host failed: {e}"))?;

            let created = create_embed_controller(host, cx).await;
            let (env, controller) = match created {
                Ok(pair) => pair,
                Err(e) => {
                    unsafe { let _ = DestroyWindow(host); }
                    return Err(e);
                }
            };

            let escape_requested = Arc::new(AtomicBool::new(false));
            let esc_flag = escape_requested.clone();
            let setup = unsafe {
                let mut acc_tok = 0i64;
                let _ = controller.add_AcceleratorKeyPressed(
                    &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut vk = 0u32;
                        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND(0);
                        let _ = args.VirtualKey(&mut vk);
                        let _ = args.KeyEventKind(&mut kind);
                        if vk == VK_ESCAPE.0 as u32
                            && (kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN)
                        {
                            let _ = args.SetHandled(true);
                            esc_flag.store(true, Ordering::SeqCst);
                        }
                        Ok(())
                    })),
                    &mut acc_tok,
                );
                let web = controller.CoreWebView2().map_err(|e| format!("CoreWebView2 error: {e}"))?;
                lockdown_webview(&env, &web, allow_scripts, false, routes, Some(dynamic_shell))?;
                web.Navigate(&HSTRING::from(initial_url)).map_err(|e| format!("Navigate failed: {e}"))?;
                Ok::<ICoreWebView2, String>(web)
            };
            let web = match setup {
                Ok(w) => w,
                Err(e) => {
                    unsafe {
                        let _ = controller.Close();
                        let _ = DestroyWindow(host);
                    }
                    return Err(e);
                }
            };

            Ok(Self {
                host,
                controller: Some(controller),
                web: Some(web),
                shell_base,
                bookmark_indices,
                jump_seq: AtomicU64::new(1),
                escape_requested,
            })
        }

        pub fn jump_to_bookmark(&self, selector: Option<&str>) {
            let Some(web) = &self.web else { return };
            let r = self.jump_seq.fetch_add(1, Ordering::Relaxed);
            let target = match selector.map(str::trim).filter(|s| !s.is_empty()) {
                Some(sel) => {
                    let Some(idx) = self.bookmark_indices.get(sel).copied() else { return };
                    format!("{}?bm={idx}&r={r}", self.shell_base)
                }
                None => format!("{}?bm=top&r={r}", self.shell_base),
            };
            unsafe {
                let _ = web.Navigate(&HSTRING::from(target));
            }
        }

        pub fn sync_bounds(&self, content: Bounds<Pixels>, clip: Bounds<Pixels>, scale: f32, visible: bool) {
            let Some(ctl) = &self.controller else { return };
            let inter = content.intersect(&clip);
            let iw = f32::from(inter.size.width);
            let ih = f32::from(inter.size.height);
            if !visible || iw <= 2. || ih <= 2. {
                self.hide();
                return;
            }
            let s = scale.max(0.5);
            let cx0 = (f32::from(content.origin.x) * s).round() as i32;
            let cy0 = (f32::from(content.origin.y) * s).round() as i32;
            let cx1 = ((f32::from(content.origin.x) + f32::from(content.size.width)) * s).round() as i32;
            let cy1 = ((f32::from(content.origin.y) + f32::from(content.size.height)) * s).round() as i32;

            let lx0 = (f32::from(inter.origin.x) * s).round() as i32;
            let ly0 = (f32::from(inter.origin.y) * s).round() as i32;
            let lw = (iw * s).round().max(1.) as i32;
            let lh = (ih * s).round().max(1.) as i32;

            unsafe {
                let _ = SetWindowPos(
                    self.host,
                    None,
                    lx0,
                    ly0,
                    lw,
                    lh,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                );
                let _ = ctl.SetBounds(RECT {
                    left: cx0 - lx0,
                    top: cy0 - ly0,
                    right: cx1 - lx0,
                    bottom: cy1 - ly0,
                });
                let _ = ctl.SetIsVisible(true);
            }
        }

        pub fn hide(&self) {
            if let Some(ctl) = &self.controller {
                unsafe {
                    let _ = ctl.SetIsVisible(false);
                    let _ = ShowWindow(self.host, SW_HIDE);
                }
            }
        }

        pub fn take_escape_requested(&self) -> bool {
            self.escape_requested.swap(false, Ordering::SeqCst)
        }

        pub fn focus_webview(&self) {
            if let Some(ctl) = &self.controller {
                unsafe {
                    let _ = ctl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }
        }

        pub fn close(&mut self, restore_parent_hwnd: usize) {
            self.web = None;
            if let Some(ctl) = self.controller.take() {
                unsafe {
                    let _ = ctl.SetIsVisible(false);
                    let _ = ctl.Close();
                    let _ = DestroyWindow(self.host);
                    if restore_parent_hwnd != 0 {
                        let _ = SetFocus(Some(HWND(restore_parent_hwnd as *mut core::ffi::c_void)));
                    }
                }
            }
        }
    }

    impl Drop for InteractiveInner {
        fn drop(&mut self) {
            self.close(0);
        }
    }

    /// Trusted picker overlay script injected ONLY after Rust has stripped every
    /// untrusted `<script>`, `on*` attribute, and `javascript:` URI from the document.
    const PICKER_SCRIPT: &str = r#"
(function() {
  if (window.__pawPickerInit) return;
  window.__pawPickerInit = true;
  let hoverEl = null;
  let selectedEl = null;
  let hoverBox = null;
  let selBox = null;
  let badge = null;

  function ensureBoxes() {
    if (hoverBox) return;
    const mk = (color, bg, z) => {
      const d = document.createElement('div');
      d.setAttribute('data-paw-picker-ui', '1');
      d.style.cssText = 'position:fixed;pointer-events:none;box-sizing:border-box;border:2px solid ' + color + ';background:' + bg + ';z-index:' + z + ';display:none;border-radius:3px;';
      document.documentElement.appendChild(d);
      return d;
    };
    hoverBox = mk('#336df4', 'rgba(51,109,244,0.10)', '2147483645');
    selBox = mk('#059669', 'rgba(5,150,105,0.12)', '2147483646');
    badge = document.createElement('div');
    badge.setAttribute('data-paw-picker-ui', '1');
    badge.style.cssText = 'position:fixed;pointer-events:none;z-index:2147483647;display:none;background:#111827;color:#fff;font:12px/1.35 system-ui,sans-serif;padding:2px 7px;border-radius:4px;max-width:420px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;box-shadow:0 2px 8px rgba(0,0,0,.25);';
    document.documentElement.appendChild(badge);
  }

  function cssEsc(s) {
    return (window.CSS && CSS.escape) ? CSS.escape(s) : s.replace(/([^a-zA-Z0-9_-])/g, '\\$1');
  }

  function uniqueId(el) {
    if (!el.id) return null;
    try {
      const q = '#' + cssEsc(el.id);
      if (document.querySelectorAll(q).length === 1) return q;
    } catch (_) {}
    return null;
  }

  function selectorFor(el) {
    const uid = uniqueId(el);
    if (uid) return uid;
    const parts = [];
    let cur = el;
    while (cur && cur.nodeType === 1 && cur !== document.body && cur !== document.documentElement) {
      const cid = uniqueId(cur);
      if (cid) { parts.unshift(cid); break; }
      let seg = cur.tagName.toLowerCase();
      if (cur.parentElement) {
        const same = Array.from(cur.parentElement.children).filter(c => c.tagName === cur.tagName);
        if (same.length > 1) seg += ':nth-of-type(' + (same.indexOf(cur) + 1) + ')';
      }
      parts.unshift(seg);
      cur = cur.parentElement;
    }
    return parts.join(' > ');
  }

  function place(box, el, showBadge) {
    ensureBoxes();
    if (!el || el === document.documentElement) { box.style.display = 'none'; if (showBadge) badge.style.display = 'none'; return; }
    const r = el.getBoundingClientRect();
    box.style.left = r.left + 'px';
    box.style.top = r.top + 'px';
    box.style.width = Math.max(0, r.width) + 'px';
    box.style.height = Math.max(0, r.height) + 'px';
    box.style.display = 'block';
    if (showBadge) {
      badge.textContent = selectorFor(el) + ' (' + Math.round(r.width) + 'x' + Math.round(r.height) + ')';
      badge.style.left = Math.max(4, Math.min(window.innerWidth - 200, r.left)) + 'px';
      badge.style.top = Math.max(4, r.top > 26 ? r.top - 24 : r.top + 4) + 'px';
      badge.style.display = 'block';
    }
  }

  function nodeInfo(el) {
    const r = el.getBoundingClientRect();
    const sel = selectorFor(el);
    const tag = el.tagName.toLowerCase();
    const id = el.id || null;
    const txt = (el.innerText || '').trim().replace(/\s+/g, ' ').slice(0, 42);
    const label = id ? ('#' + id + (txt ? ' — ' + txt : ' (' + tag + ')')) : ('<' + tag + '>' + (txt ? ' ' + txt : ''));
    return { selector: sel, tag, id, label, width: Math.round(r.width), height: Math.round(r.height) };
  }

  function chainFor(el) {
    const out = [];
    let cur = el;
    while (cur && cur.nodeType === 1 && cur !== document.body && cur !== document.documentElement) {
      if (!cur.hasAttribute('data-paw-picker-ui')) out.push(nodeInfo(cur));
      cur = cur.parentElement;
    }
    return out;
  }

  document.addEventListener('mousemove', function(e) {
    const t = e.target;
    if (!t || t.nodeType !== 1 || t.hasAttribute('data-paw-picker-ui') || t === document.body || t === document.documentElement) return;
    hoverEl = t;
    place(hoverBox, hoverEl, true);
  }, true);

  document.addEventListener('click', function(e) {
    const t = e.target;
    if (!t || t.nodeType !== 1 || t.hasAttribute('data-paw-picker-ui') || t === document.body || t === document.documentElement) return;
    e.preventDefault();
    e.stopPropagation();
    selectedEl = t;
    place(selBox, selectedEl, false);
    if (window.chrome && window.chrome.webview) {
      window.chrome.webview.postMessage(JSON.stringify({ type: 'pick', chain: chainFor(t) }));
    }
  }, true);

  window.addEventListener('scroll', function() {
    if (hoverEl) place(hoverBox, hoverEl, true);
    if (selectedEl) place(selBox, selectedEl, false);
  }, true);

  if (window.chrome && window.chrome.webview) {
    window.chrome.webview.addEventListener('message', function(ev) {
      try {
        const msg = typeof ev.data === 'string' ? JSON.parse(ev.data) : ev.data;
        if (msg && msg.type === 'highlight') {
          if (!msg.selector) {
            selectedEl = null;
            if (selBox) selBox.style.display = 'none';
            return;
          }
          const el = document.querySelector(msg.selector);
          if (el) {
            selectedEl = el;
            el.scrollIntoView({ block: 'center', inline: 'nearest' });
            place(selBox, selectedEl, false);
          } else if (selBox) {
            selBox.style.display = 'none';
          }
        }
      } catch (_) {}
    });
  }
})();
"#;

    #[derive(serde::Deserialize)]
    struct PickerMsg {
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        chain: Vec<PickerNode>,
    }

    pub struct PickerInner {
        host: HWND,
        controller: Option<ICoreWebView2Controller>,
        web: Option<ICoreWebView2>,
        picked: Arc<std::sync::Mutex<Option<Vec<PickerNode>>>>,
        escape_requested: Arc<AtomicBool>,
    }

    impl PickerInner {
        pub async fn open(
            parent_hwnd: usize,
            html_bytes: Arc<[u8]>,
            initial_selector: Option<String>,
            cx: &mut AsyncApp,
        ) -> Result<Self, String> {
            if parent_hwnd == 0 {
                return Err("Missing parent window handle".into());
            }
            let raw_html = String::from_utf8_lossy(&html_bytes).into_owned();
            // All untrusted scripts & handlers are stripped by Rust before loading in picker!
            let cleaned = prepare_picker_html(&raw_html).map_err(|e| e.to_string())?;
            let tok = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
            let url = format!("https://pawmd-embed.invalid/picker/{tok}");
            let headers = "Content-Type: text/html; charset=utf-8\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline' data:; img-src data: blob:; font-src data:; media-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'".to_string();

            let parent = HWND(parent_hwnd as *mut core::ffi::c_void);
            let host = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    PCWSTR::null(),
                    WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                    0,
                    0,
                    1,
                    1,
                    Some(parent),
                    None,
                    None,
                    None,
                )
            }
            .map_err(|e| format!("Picker host failed: {e}"))?;

            let (env, controller) = match create_embed_controller(host, cx).await {
                Ok(p) => p,
                Err(e) => {
                    unsafe { let _ = DestroyWindow(host); }
                    return Err(e);
                }
            };

            let picked: Arc<std::sync::Mutex<Option<Vec<PickerNode>>>> = Arc::default();
            let escape_requested = Arc::new(AtomicBool::new(false));
            let esc_flag = escape_requested.clone();
            let picked_cb = picked.clone();

            let setup: Result<(ICoreWebView2, Slot<bool>), String> = unsafe {
                let mut acc_tok = 0i64;
                let _ = controller.add_AcceleratorKeyPressed(
                    &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut vk = 0u32;
                        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND(0);
                        let _ = args.VirtualKey(&mut vk);
                        let _ = args.KeyEventKind(&mut kind);
                        if vk == VK_ESCAPE.0 as u32
                            && (kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN)
                        {
                            let _ = args.SetHandled(true);
                            esc_flag.store(true, Ordering::SeqCst);
                        }
                        Ok(())
                    })),
                    &mut acc_tok,
                );
                let web = controller.CoreWebView2().map_err(|e| format!("CoreWebView2 error: {e}"))?;
                // Trusted picker script runs via AddScriptToExecuteOnDocumentCreated;
                // all untrusted page scripts were already stripped by `prepare_picker_html`.
                lockdown_webview(&env, &web, true, true, vec![(url.clone(), cleaned.into_bytes(), headers)], None)?;

                let mut msg_tok = 0i64;
                web.add_WebMessageReceived(
                    &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut raw = PWSTR::null();
                        if args.TryGetWebMessageAsString(&mut raw).is_ok() && !raw.is_null() {
                            let s = raw.to_string().unwrap_or_default();
                            windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as *const _));
                            if let Ok(m) = serde_json::from_str::<PickerMsg>(&s)
                                && m.kind == "pick"
                                && !m.chain.is_empty()
                                && let Ok(mut g) = picked_cb.lock()
                            {
                                *g = Some(m.chain);
                            }
                        }
                        Ok(())
                    })),
                    &mut msg_tok,
                )
                .map_err(|e| format!("WebMessageReceived failed: {e}"))?;

                let script_done: Slot<bool> = Rc::default();
                let s = script_done.clone();
                web.AddScriptToExecuteOnDocumentCreated(
                    &HSTRING::from(PICKER_SCRIPT),
                    &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |hr, _| {
                        *s.borrow_mut() = Some(hr.is_ok());
                        Ok(())
                    })),
                )
                .map_err(|e| format!("AddScriptToExecuteOnDocumentCreated failed: {e}"))?;
                Ok((web, script_done))
            };

            let (web, script_done) = match setup {
                Ok(pair) => pair,
                Err(e) => {
                    unsafe {
                        let _ = controller.Close();
                        let _ = DestroyWindow(host);
                    }
                    return Err(e);
                }
            };

            if wait(&script_done, Some(LOAD_TIMEOUT), cx).await != Some(true) {
                unsafe {
                    let _ = controller.Close();
                    let _ = DestroyWindow(host);
                }
                return Err("Picker script registration failed".into());
            }
            let nav_slot: Slot<bool> = Rc::default();
            let s = nav_slot.clone();
            let mut nav_tok = 0i64;
            let nav_res: Result<(), String> = unsafe {
                web.add_NavigationCompleted(
                    &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                        let mut ok = BOOL(0);
                        if let Some(a) = args {
                            let _ = a.IsSuccess(&mut ok);
                        }
                        *s.borrow_mut() = Some(ok.as_bool());
                        Ok(())
                    })),
                    &mut nav_tok,
                )
                .map_err(|e| format!("Picker NavigationCompleted failed: {e}"))?;
                web.Navigate(&HSTRING::from(url)).map_err(|e| format!("Picker Navigate failed: {e}"))?;
                Ok(())
            };
            if let Err(e) = nav_res {
                unsafe {
                    let _ = controller.Close();
                    let _ = DestroyWindow(host);
                }
                return Err(e);
            }
            let _ = wait(&nav_slot, Some(LOAD_TIMEOUT), cx).await;

            let inner = Self {
                host,
                controller: Some(controller),
                web: Some(web),
                picked,
                escape_requested,
            };
            if let Some(sel) = initial_selector.as_deref().filter(|s| !s.trim().is_empty()) {
                inner.highlight_selector(Some(sel));
            }
            Ok(inner)
        }

        pub fn sync_bounds(&self, content: Bounds<Pixels>, scale: f32, visible: bool) {
            let Some(ctl) = &self.controller else { return };
            let w = f32::from(content.size.width);
            let h = f32::from(content.size.height);
            if !visible || w <= 2. || h <= 2. {
                unsafe {
                    let _ = ctl.SetIsVisible(false);
                    let _ = ShowWindow(self.host, SW_HIDE);
                }
                return;
            }
            let s = scale.max(0.5);
            let x = (f32::from(content.origin.x) * s).round() as i32;
            let y = (f32::from(content.origin.y) * s).round() as i32;
            let pw = (w * s).round().max(1.) as i32;
            let ph = (h * s).round().max(1.) as i32;
            unsafe {
                let _ = SetWindowPos(self.host, None, x, y, pw, ph, SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW);
                let _ = ctl.SetBounds(RECT { left: 0, top: 0, right: pw, bottom: ph });
                let _ = ctl.SetIsVisible(true);
            }
        }

        pub fn highlight_selector(&self, selector: Option<&str>) {
            let Some(web) = &self.web else { return };
            let payload = serde_json::json!({ "type": "highlight", "selector": selector.unwrap_or("") }).to_string();
            unsafe {
                let _ = web.PostWebMessageAsString(&HSTRING::from(payload));
            }
        }

        pub fn poll_picked(&self) -> Option<Vec<PickerNode>> {
            self.picked.lock().ok().and_then(|mut g| g.take())
        }

        pub fn take_escape_requested(&self) -> bool {
            self.escape_requested.swap(false, Ordering::SeqCst)
        }

        pub fn close(&mut self, restore_parent_hwnd: usize) {
            self.web = None;
            if let Some(ctl) = self.controller.take() {
                unsafe {
                    let _ = ctl.SetIsVisible(false);
                    let _ = ctl.Close();
                    let _ = DestroyWindow(self.host);
                    if restore_parent_hwnd != 0 {
                        let _ = SetFocus(Some(HWND(restore_parent_hwnd as *mut core::ffi::c_void)));
                    }
                }
            }
        }
    }

    impl Drop for PickerInner {
        fn drop(&mut self) {
            self.close(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{cache_key, is_script_trusted, set_script_trusted};
    use fdl_core::html_embed::sha256_hex;
    use std::path::Path;

    #[test]
    fn script_trust_is_bound_to_content_sha256_and_resets_on_change() {
        let p = std::env::temp_dir().join(format!("pawmd-trust-unit-test-{}.html", uuid::Uuid::new_v4()));
        std::fs::write(&p, b"<html><body><script>1</script></body></html>").unwrap();
        let h1 = sha256_hex(b"<html><body><script>1</script></body></html>");
        let h2 = sha256_hex(b"<html><body><script>2</script></body></html>");
        assert!(!is_script_trusted(&p, &h1), "scripts must be disabled by default");
        set_script_trusted(&p, &h1, true);
        assert!(is_script_trusted(&p, &h1), "explicit trust applies to exact hash");
        assert!(!is_script_trusted(&p, &h2), "modified content MUST NOT inherit trust");
        set_script_trusted(&p, &h1, false);
        assert!(!is_script_trusted(&p, &h1), "revoking trust must disable scripts");
        let _ = std::fs::remove_file(&p);
        assert!(!is_script_trusted(&p, &h1), "missing file must fail closed");
    }

    #[test]
    fn preview_cache_key_distinguishes_selector_scripts_and_fit() {
        let p = Path::new("report.html");
        let sha = sha256_hex(b"<html></html>");
        let k_whole = cache_key(p, &sha, None, 800, 420, false, false);
        let k_fig = cache_key(p, &sha, Some("#fig-1c"), 800, 420, false, false);
        let k_js = cache_key(p, &sha, Some("#fig-1c"), 800, 420, true, false);
        let k_pres = cache_key(p, &sha, Some("#fig-1c"), 800, 420, false, true);
        assert_ne!(k_whole, k_fig);
        assert_ne!(k_fig, k_js);
        assert_ne!(k_fig, k_pres);
    }

    #[test]
    fn shared_html_cache_tracks_selectors_and_invalidates_on_file_change() {
        let p = std::env::temp_dir().join(format!("pawmd-cache-unit-{}.html", uuid::Uuid::new_v4()));
        std::fs::write(&p, b"<html><body><figure id=\"fig-1\">A</figure></body></html>").unwrap();
        let a = super::inspect_cached(&p, Some("#fig-1")).unwrap();
        assert!(a.selector_err.is_none());
        let b = super::inspect_cached(&p, Some("#missing")).unwrap();
        assert!(b.selector_err.is_some());
        assert_eq!(a.sha256, b.sha256);
        // Modify file (different length -> guaranteed stamp change even on coarse clocks).
        std::fs::write(&p, b"<html><body><figure id=\"missing\">NOW PRESENT!</figure><script>1</script></body></html>").unwrap();
        let c = super::inspect_cached(&p, Some("#missing")).unwrap();
        assert!(c.selector_err.is_none());
        assert!(c.has_scripts);
        assert_ne!(c.sha256, a.sha256);
        super::invalidate_html_cache(Some(&p));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn dynamic_shell_jump_and_frame_fragment_routes_fail_closed() {
        let base = "https://pawmd-embed.invalid/shell/42";
        let anchors = vec!["fig-1".to_string(), "paw-bm-0".to_string()];
        assert_eq!(super::parse_shell_jump(base, base, &anchors), Some(None));
        assert_eq!(super::parse_shell_jump(&format!("{base}?bm=top&r=7"), base, &anchors), Some(None));
        assert_eq!(super::parse_shell_jump(&format!("{base}?bm=0"), base, &anchors), Some(Some("fig-1")));
        assert_eq!(super::parse_shell_jump(&format!("{base}?bm=1&r=99"), base, &anchors), Some(Some("paw-bm-0")));
        // Out of range, unknown params, or other origins must be rejected.
        assert_eq!(super::parse_shell_jump(&format!("{base}?bm=2"), base, &anchors), None);
        assert_eq!(super::parse_shell_jump(&format!("{base}?bm=0&evil=1"), base, &anchors), None);
        assert_eq!(super::parse_shell_jump("https://evil.example/shell/42?bm=0", base, &anchors), None);

        let allowed = vec!["https://pawmd-embed.invalid/content/42".to_string()];
        assert!(super::is_allowed_frame_uri("https://pawmd-embed.invalid/content/42#fig-1", &allowed));
        assert!(!super::is_allowed_frame_uri("https://evil.example/#fig-1", &allowed));
    }
}

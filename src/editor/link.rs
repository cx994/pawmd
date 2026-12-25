//! Links: the URL rules, the link panel, the hover card
//! with its 更多 menu, and opening links on click.

use fdl_core::vfs::PathExt as _;
use super::core::{DropPlace, EditKind, Pos, Selection, TITLE};
use super::overlays::at;
use super::view::{Editor, Menu};
use crate::model::*;
use crate::editor_ui::{TipExt, ToastKind, icon};
use crate::design::{Button, ButtonSize, Field, FieldSize, MenuItem, MenuLabel, MenuSeparator, Popover, Separator, color};
use gpui::{prelude::FluentBuilder, *};
use regex::Regex;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

// ---- URL rules
//
// Ported from the docx bundle; `{1,256}`-style repeats are `+` here (same
// language for any sane input, without blowing up the automaton) and the
// email rule's `(?!data:)` is checked by hand.

const PROTO: &str = "(?:https?|s?ftp|ftps|nfs|vscode|svn|git)";
const PCT: &str = "%[0-9a-f]{2}";
const PORT: &str = "(?::[0-9]{2,5})?";
const TLD: &str = "[a-z\\-]{2,15}";
const IPV4: &str = r"(?:(?:[0-9]|[1-9][0-9]|1[0-9]{2}|2[0-4][0-9]|25[0-5])\.){3}(?:2[0-4][0-9]|25[0-5]|1[0-9]{2}|[1-9][0-9]|[0-9])";
const LABELS: &str = r"(?:[\-A-Z0-9_+~#@]+\.)+";
const HOST: &str = r"[\-A-Z0-9_+#@]+";
const EMAIL: &str = r"[0-9A-Za-z_.!#$%&'*+,\-./=?^`{|}~]+@[A-Za-z0-9_.\-]+\.";
const EMAIL_TLDS: &str = "com|org|net|int|edu|gov|mil|ac|ad|ae|af|ag|ai|al|am|an|ao|aq|ar|as|at|au|aw|ax|az|ba|bb|bd|be|bf|bg|bh|bi|bj|bm|bn|bo|br|bs|bt|bv|bw|by|bz|ca|cc|cf|cg|ch|ci|ck|cl|cm|cn|co|cr|cu|cv|cw|cx|cy|cz|de|dj|dk|dm|do|dz|ec|ee|eg|eh|er|es|et|eu|fi|fj|fk|fm|fo|fr|ga|gb|gd|ge|gf|gh|gi|gl|gm|gn|gp|gr|gs|gt|gu|gw|gy|hk|hm|hn|hr|ht|hu|id|ie|il|im|in|io|iq|ir|is|it|jm|jo|jp|ke|kg|kh|ki|km|kn|kp|kr|kw|ky|kz|la|lb|lc|li|lk|lr|ls|lt|lu|lv|ly|ma|mc|md|me|mf|mg|mh|mk|ml|mm|mn|mo|mp|mq|mr|ms|mt|mu|mv|mw|mx|my|mz|na|nc|ne|nf|ng|ni|nl|no|np|nr|nu|nz|om|pa|pe|pf|pg|ph|pk|pl|pm|pn|pr|ps|pt|pw|py|qa|re|ro|rs|ru|rw|sa|sb|sc|sd|se|sg|sh|si|sj|sk|sl|sm|sn|so|sr|ss|st|su|sv|sx|sy|sz|tc|td|tf|tg|th|tj|tk|tl|tm|tn|to|tp|tr|tt|tv|tw|tz|ua|ug|uk|um|us|uy|uz|va|vc|ve|vg|vi|vn|vu|wf|ws|ye|yt|za|zm|zw|site|top|wtf|xxx|xyz|cloud|engineering|help|one";

/// Path / query / fragment (`c`).
fn tail() -> String {
    format!(r"(?:[/#?](?:[\-A-Z0-9@:_+.~#?&'/=;$,!*\[\](){{}}^|<>]|{PCT})*(?:[\-A-Z0-9&@#/=~()_|]|{PCT})?)?")
}

/// The URL alternatives of the input rule (`p|u|v|_`) and the
/// contains-a-URL rule (`g|u|v|_`).
fn url_rules(lenient_host: bool) -> String {
    let c = tail();
    let l = format!(r"(?-u:\b){c}");
    let u = format!(r"(?:(?:{PROTO}://)?localhost{PORT}|{PROTO}://{IPV4}{PORT}){l}");
    let host = if lenient_host {
        // p: any dotted name, protocol optional.
        format!(r"(?:{PROTO}://)?{LABELS}{TLD}{PORT}{l}")
    } else {
        // g: a protocol, or one of the common TLDs.
        format!(r"(?:{PROTO}://{LABELS}{TLD}|{LABELS}(?:com|cn|tk|de|net|org|uk|info|nl|ru|hk)){PORT}{l}")
    };
    let v = format!(r"{PROTO}://{HOST}{PORT}{c}");
    let w = format!(r"{PROTO}://{HOST}{PORT}{l}");
    format!("{host}|{u}|{v}|{w}")
}

/// `b`: an email address (or `mailto:`), anchored at the start.
static EMAIL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i)^(?:mailto:{EMAIL}{TLD}|{EMAIL}(?:{EMAIL_TLDS}))(?-u:\b)")).unwrap());
static EMAIL_FULL: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i)^(?:mailto:{EMAIL}{TLD}|{EMAIL}(?:{EMAIL_TLDS}))(?-u:\b)$")).unwrap());
static INPUT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?i)^(?:{})$", url_rules(true))).unwrap());
static CONTAINS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?i){}", url_rules(false))).unwrap());
static SCHEME_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?i)^(?:{PROTO}|mailto):")).unwrap());

fn is_data(s: &str) -> bool {
    s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:"))
}

fn is_email(s: &str) -> bool {
    !is_data(s) && EMAIL_RE.is_match(s)
}

/// `lU(e, true, true)`: the whole input is a link (enables 确认).
pub fn is_link_input(s: &str) -> bool {
    (!is_data(s) && EMAIL_FULL.is_match(s)) || INPUT_RE.is_match(s)
}

/// `#heading`: a link to a heading of this page.
pub fn is_anchor_input(s: &str) -> bool {
    s.len() > 1 && s.starts_with('#')
}

/// `gU`: the text contains something URL-like.
pub fn contains_url(s: &str) -> bool {
    is_email(s) || CONTAINS_RE.is_match(s)
}

/// `zE(e, false)`: add the scheme a bare address lacks.
pub fn normalize(s: &str) -> String {
    if SCHEME_RE.is_match(s) {
        s.to_string()
    } else if is_email(s) {
        format!("mailto:{s}")
    } else {
        format!("http://{s}")
    }
}

/// Only web pages, mail and VS Code are opened (`normalize` gives bare addresses
/// `http://`); other schemes a link is recognized by (`PROTO`: ftp, git …) stay
/// links but are not opened, nor is anything a control character splits.
fn openable(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| ["http", "https", "mailto", "vscode"].iter().any(|s| s.eq_ignore_ascii_case(scheme)))
        && !url.chars().any(char::is_control)
}

/// The toast for a link `open` would not open.
pub(crate) fn not_opened() -> &'static str { crate::settings::tr("这种链接不能直接打开", "This kind of link can't be opened directly") }

fn strip_wrapping_quotes(s: &str) -> &str {
    if s.len() >= 2 && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\''))) {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

pub(crate) fn clean_shown_path(p: &Path) -> String {
    let shown = crate::copy_path::shown(p);
    if let Some(unc) = shown.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        shown.strip_prefix(r"\\?\").unwrap_or(&shown).to_string()
    }
}

pub(crate) fn local_path_input(s: &str) -> Option<PathBuf> {
    let s = strip_wrapping_quotes(s.trim()).trim();
    if s.is_empty() || s.chars().any(char::is_control) {
        return None;
    }
    if let Some(p) = crate::markdown::file_url(s) {
        return (p.fs_is_absolute() || fdl_core::paths::is_absolute_anywhere(&p.to_string_lossy())).then_some(p);
    }
    (!s.contains("://") && (Path::new(s).fs_is_absolute() || fdl_core::paths::is_absolute_anywhere(s))).then(|| PathBuf::from(s))
}

#[cfg(test)]
pub(crate) fn local_folder_path(s: &str) -> Option<PathBuf> {
    local_path_input(s).filter(|p| p.fs_is_dir())
}

#[cfg(test)]
pub(crate) fn local_file_path(s: &str) -> Option<PathBuf> {
    local_path_input(s).filter(|p| p.fs_is_file())
}

pub(crate) fn local_existing_path(s: &str) -> Option<PathBuf> {
    local_path_input(s).filter(|p| p.fs_exists())
}

pub(crate) fn folder_link_pair(p: &Path) -> Option<(String, String)> {
    Some((clean_shown_path(p), crate::markdown::to_file_url(p)?))
}

pub(crate) fn file_link_pair(p: &Path) -> Option<(String, String)> {
    let url = crate::markdown::to_file_url(p)?;
    let label = p
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| clean_shown_path(p));
    Some((label, url))
}

pub(crate) fn local_link_pair(p: &Path) -> Option<(String, String)> {
    if p.fs_is_dir() { folder_link_pair(p) } else { file_link_pair(p) }
}

fn is_bundle_program_dir(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["app", "pkg", "mpkg", "workflow", "action", "prefpane"].contains(&e.to_ascii_lowercase().as_str()))
}

fn write_clipboard_string(text: String, cx: &mut App) {
    match crate::clipboard::FAKE_CLIPBOARD.lock().unwrap().as_mut() {
        Some(f) => { f.text = text; f.html = None; }
        None => cx.write_to_clipboard(ClipboardItem::new_string(text)),
    }
}

/// Opens a link in the browser picked in 设置 › 通用 (the system default when
/// none is picked). `open -a` takes the app's name; if it fails, the system
/// default still gets the link, so a browser that was uninstalled can't make
/// clicking a link do nothing. False when it is not one that opens (`openable`):
/// the caller says so (`not_opened`).
pub(crate) fn open(cx: &mut App, url: &str) -> bool {
    if !openable(url) { return false; }
    #[cfg(target_os = "macos")]
    {
        let app = crate::settings::prefs().browser;
        if !app.is_empty()
            && std::process::Command::new("open")
                .arg("-a")
                .arg(&app)
                .arg(url)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        {
            return true;
        }
    }
    cx.open_url(url);
    true
}

/// The link around `offset` (adjacent runs with the same URL merge).
pub fn link_at(t: &RichText, offset: usize) -> Option<(Range<usize>, String)> {
    let mut cur: Option<(Range<usize>, String)> = None;
    for (r, m) in t.spans() {
        let joins = matches!((&cur, &m.link), (Some((cr, u)), Some(l)) if cr.end == r.start && u == l);
        if joins {
            cur.as_mut().unwrap().0.end = r.end;
            continue;
        }
        if cur.as_ref().is_some_and(|(cr, _)| cr.contains(&offset)) {
            break;
        }
        cur = m.link.clone().map(|l| (r, l));
    }
    cur.filter(|(r, _)| r.contains(&offset))
}

type LinkRef = (BlockId, Range<usize>);

/// Show / hide delay of the hover card.
const CARD_DELAY: Duration = Duration::from_millis(1000);
const CARD_W: f32 = 8. + 184. + 8. + 32. + 32. + 9. + 32. + 8.;
const CARD_H: f32 = 40.;
/// The 更多 button's left edge in the card.
const CARD_MORE_X: f32 = CARD_W - 8. - 24.;
/// The 更多 menus: native-style, 200 wide.
const SUBMENU_W: f32 = crate::design::menu_w::SM;

#[derive(Default)]
pub struct LinkUi {
    /// Touch: the link a long press lifted over its menu.
    held: Option<LinkRef>,
    /// The link under the pointer.
    pub(super) target: Option<LinkRef>,
    /// The link the hover card is showing.
    pub(super) card: Option<LinkRef>,
    /// Pointer over the card / its 更多 button / the 更多 menu.
    over: [bool; 3],
    /// The card's 更多 menu.
    pub(super) more: bool,
    /// A pending card change.
    pending: Option<(Option<LinkRef>, Task<()>)>,
    more_task: Option<Task<()>>,
    /// Counts card appearances (restarts the fade-in).
    shown: u64,
    /// The panel's text and link when it opened.
    orig: (String, String),
    /// A plain press on a link: opened on release unless it became a drag.
    pub(super) click: Option<String>,
    /// Parts of the open toolbar dropdown under the pointer: 0 its button,
    /// 1 the dropdown itself.
    tb_over: Vec<usize>,
    tb_task: Option<Task<()>>,
}

impl Editor {
    // ---- panel

    /// Open the link panel on `range` of `block` (`only_link`: the
    /// selection keeps its text, only the URL is asked for).
    pub fn open_link_panel(&mut self, block: BlockId, range: Range<usize>, only_link: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.core.text_of(block) else { return };
        let range = range.start.min(t.len())..range.end.min(t.len());
        let text = t.text[range.clone()].to_string();
        let raw_link = link_at(t, range.start).filter(|(r, _)| r.end >= range.end).map(|(_, l)| l).unwrap_or_default();
        let shown_link = crate::markdown::file_url(&raw_link).map(|p| clean_shown_path(&p)).unwrap_or_else(|| raw_link.clone());
        self.hide_link_card(cx);
        self.link_ui.orig = (text.clone(), raw_link.clone());
        // 13pt inputs (the fields are made with the 14pt default).
        for f in [&self.link_text_field, &self.link_field] {
            f.update(cx, |f, _| {
                f.size = 13.;
                f.line_height = 20.;
            });
        }
        self.link_text_field.update(cx, |f, cx| f.set_text(&text, cx));
        self.link_field.update(cx, |f, cx| f.set_text(&shown_link, cx));
        self.menu = Some(Menu::Link { block, range, only_link });
        let field = if !only_link && text.is_empty() {
            &self.link_text_field
        } else if !only_link && (text == shown_link || text == raw_link) {
            self.link_text_field.update(cx, |f, cx| f.select_all_text(cx));
            &self.link_text_field
        } else {
            &self.link_field
        };
        let fh = field.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    /// ⌘K / the toolbar / slash 链接: a selection asks for a URL only; a
    /// caret inside a link edits it; elsewhere a new link is inserted.
    pub fn link_from_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (s, e) = self.core.ordered();
        if s.block == TITLE || self.core.is_code(s.block) {
            return;
        }
        self.core.clear_block_sel();
        if s == e {
            let r = self.core.text_of(s.block).and_then(|t| link_at(t, s.offset)).map(|(r, _)| r);
            return match r {
                Some(r) => self.open_link_panel(s.block, r, false, window, cx),
                None => self.open_link_panel(s.block, s.offset..s.offset, false, window, cx),
            };
        }
        let end = if s.block == e.block { e.offset } else { self.core.len_of(s.block) };
        self.open_link_panel(s.block, s.offset..end, true, window, cx);
    }

    pub(super) fn link_input_ok(&self, cx: &App) -> bool {
        let link = self.link_field.read(cx).text.trim();
        is_link_input(link)
            || is_anchor_input(link)
            || self.keeps_file_link(link)
            || (!cfg!(target_family = "wasm") && local_path_input(link).and_then(|p| crate::markdown::to_file_url(&p)).is_some())
    }

    fn pick_link_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(target_family = "wasm") { return }
        let picked = crate::devtools::take_pick();
        let rx = picked.is_none().then(|| cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(crate::settings::tr("选择文件", "Choose file").into()),
            extensions: None,
        }));
        cx.spawn_in(window, async move |this, cx| {
            let file = match rx {
                Some(rx) => rx.await.ok().and_then(Result::ok).flatten(),
                None => picked,
            }.and_then(|p| p.into_iter().next());
            let Some(file) = file else { return };
            let _ = this.update_in(cx, |e, window, cx| {
                if !matches!(e.menu, Some(Menu::Link { .. })) { return }
                let shown = clean_shown_path(&file);
                let label = file
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| shown.clone());
                let prev_link = e.link_field.read(cx).text.clone();
                let prev_name = Path::new(&prev_link).file_name().and_then(|s| s.to_str()).unwrap_or_default().to_string();
                let cur_text = e.link_text_field.read(cx).text.clone();
                let only_link = matches!(e.menu, Some(Menu::Link { only_link: true, .. }));
                if !only_link && (cur_text.trim().is_empty() || cur_text == prev_link || (!prev_name.is_empty() && cur_text == prev_name)) {
                    e.link_text_field.update(cx, |f, cx| f.set_text(&label, cx));
                }
                e.link_field.update(cx, |f, cx| f.set_text(&shown, cx));
                let fh = e.link_field.read(cx).focus_handle(cx);
                window.focus(&fh, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn pick_file_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(target_family = "wasm") { return }
        let picked = crate::devtools::take_pick();
        let rx = picked.is_none().then(|| cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(crate::settings::tr("插入文件超链接", "Insert file hyperlink").into()),
            extensions: None,
        }));
        cx.spawn_in(window, async move |this, cx| {
            let paths = match rx {
                Some(rx) => rx.await.ok().and_then(Result::ok).flatten(),
                None => picked,
            };
            let Some(paths) = paths.filter(|p| !p.is_empty()) else { return };
            let _ = this.update_in(cx, |e, window, cx| { e.insert_file_links(&paths, None, window, cx); });
        })
        .detach();
    }

    pub(super) fn file_link_blocks(paths: &[PathBuf]) -> Vec<Block> {
        paths.iter().filter_map(|p| {
            let (shown, url) = file_link_pair(p)?;
            let mut t = RichText::default();
            t.push(&shown, Marks { link: Some(url), ..Default::default() });
            Some(Block::new(BlockKind::Text, t))
        }).collect()
    }

    pub(super) fn local_link_blocks(paths: &[PathBuf]) -> Vec<Block> {
        paths.iter().filter_map(|p| {
            let (shown, url) = local_link_pair(p)?;
            let mut t = RichText::default();
            t.push(&shown, Marks { link: Some(url), ..Default::default() });
            Some(Block::new(BlockKind::Text, t))
        }).collect()
    }

    pub(super) fn insert_file_links(&mut self, paths: &[PathBuf], target: Option<(BlockId, DropPlace)>, window: &mut Window, cx: &mut Context<Self>) -> Option<BlockId> {
        let blocks = Self::file_link_blocks(paths);
        let last = blocks.last().map(|b| b.id)?;
        self.core.clear_block_sel();
        self.core.cell_sel = None;
        match target.filter(|(t, _)| self.core.block(*t).is_some()) {
            Some((t, place)) => {
                let end = blocks.last().map(|b| b.text.len()).unwrap_or(0);
                self.core.insert_blocks_at(blocks, t, place);
                self.core.sel = Selection::caret(Pos::new(last, end));
            }
            None => self.core.paste_blocks(blocks),
        }
        window.focus(&self.focus, cx);
        self.changed(window, cx);
        Some(self.core.sel.head.block)
    }

    fn pick_link_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(target_family = "wasm") { return }
        let picked = crate::devtools::take_pick();
        let rx = picked.is_none().then(|| cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(crate::settings::tr("选择文件夹", "Choose folder").into()),
            extensions: None,
        }));
        cx.spawn_in(window, async move |this, cx| {
            let dir = match rx {
                Some(rx) => rx.await.ok().and_then(Result::ok).flatten(),
                None => picked,
            }.and_then(|p| p.into_iter().next());
            let Some(dir) = dir else { return };
            let _ = this.update_in(cx, |e, window, cx| {
                if !matches!(e.menu, Some(Menu::Link { .. })) { return }
                let shown = clean_shown_path(&dir);
                let prev_link = e.link_field.read(cx).text.clone();
                let cur_text = e.link_text_field.read(cx).text.clone();
                let only_link = matches!(e.menu, Some(Menu::Link { only_link: true, .. }));
                if !only_link && (cur_text.trim().is_empty() || cur_text == prev_link) {
                    e.link_text_field.update(cx, |f, cx| f.set_text(&shown, cx));
                }
                e.link_field.update(cx, |f, cx| f.set_text(&shown, cx));
                let fh = e.link_field.read(cx).focus_handle(cx);
                window.focus(&fh, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(target_family = "wasm") { return }
        let picked = crate::devtools::take_pick();
        let rx = picked.is_none().then(|| cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(crate::settings::tr("插入文件夹路径", "Insert folder path").into()),
            extensions: None,
        }));
        cx.spawn_in(window, async move |this, cx| {
            let paths = match rx {
                Some(rx) => rx.await.ok().and_then(Result::ok).flatten(),
                None => picked,
            };
            let Some(paths) = paths.filter(|p| !p.is_empty()) else { return };
            let _ = this.update_in(cx, |e, window, cx| { e.insert_folder_links(&paths, None, window, cx); });
        })
        .detach();
    }

    pub(super) fn folder_blocks(paths: &[PathBuf]) -> Vec<Block> {
        paths.iter().filter_map(|p| {
            let (shown, url) = folder_link_pair(p)?;
            let mut t = RichText::default();
            t.push(&shown, Marks { link: Some(url), ..Default::default() });
            Some(Block::new(BlockKind::Text, t))
        }).collect()
    }

    pub(super) fn insert_folder_links(&mut self, paths: &[PathBuf], target: Option<(BlockId, DropPlace)>, window: &mut Window, cx: &mut Context<Self>) -> Option<BlockId> {
        let blocks = Self::folder_blocks(paths);
        let last = blocks.last().map(|b| b.id)?;
        self.core.clear_block_sel();
        self.core.cell_sel = None;
        match target.filter(|(t, _)| self.core.block(*t).is_some()) {
            Some((t, place)) => {
                let end = blocks.last().map(|b| b.text.len()).unwrap_or(0);
                self.core.insert_blocks_at(blocks, t, place);
                self.core.sel = Selection::caret(Pos::new(last, end));
            }
            None => self.core.paste_blocks(blocks),
        }
        window.focus(&self.focus, cx);
        self.changed(window, cx);
        Some(self.core.sel.head.block)
    }

    /// The heading a `#…` link names: its id, text and anchor.
    fn anchor_heading(&self, link: &str) -> Option<(BlockId, String, String)> {
        let id = crate::markdown::find_heading(&self.core.doc, link)?;
        crate::markdown::heading_anchors(&self.core.doc).into_iter().find(|h| h.0 == id)
    }

    /// Headings of this page matching the `#…` being typed (本文标题).
    fn anchor_candidates(&self, cx: &App) -> Vec<(BlockId, u8, String, String)> {
        let t = self.link_field.read(cx).text.trim().to_string();
        let Some(q) = t.strip_prefix('#') else { return vec![] };
        let q = q.to_lowercase();
        let level = |id: BlockId| match self.core.block(id).map(|b| &b.kind) { Some(BlockKind::Heading { level, .. }) => *level, _ => 1 };
        crate::markdown::heading_anchors(&self.core.doc).into_iter()
            .filter(|(_, text, slug)| !text.is_empty() && (text.to_lowercase().contains(&q) || slug.contains(&q) || fdl_core::spell::matches(text, &q)))
            .take(8).map(|(id, text, slug)| (id, level(id), text, slug)).collect()
    }

    fn pick_anchor(&mut self, text: &str, slug: &str, window: &mut Window, cx: &mut Context<Self>) {
        let only_link = matches!(self.menu, Some(Menu::Link { only_link: true, .. }));
        if !only_link && self.link_text_field.read(cx).text.is_empty() {
            self.link_text_field.update(cx, |f, cx| f.set_text(text, cx));
        }
        self.link_field.update(cx, |f, cx| f.set_text(&format!("#{slug}"), cx));
        self.submit_link(window, cx);
    }

    /// A link to a file beside the document stays as written: `./` or `../`
    /// typed, or the one the link already had (a Markdown file's `报告.pdf`),
    /// not made into `http://`.
    fn keeps_file_link(&self, link: &str) -> bool {
        (link.starts_with("./") || link.starts_with("../") || link == self.link_ui.orig.1) && crate::store::file_link(link)
    }

    pub(super) fn submit_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Menu::Link { block, range, only_link }) = self.menu.clone() else { return };
        let link = self.link_field.read(cx).text.trim().to_string();
        let file = self.keeps_file_link(&link);
        let anchor = is_anchor_input(&link);
        let local = (!cfg!(target_family = "wasm")).then(|| local_path_input(&link)).flatten();
        let local_url = local.as_deref().and_then(crate::markdown::to_file_url);
        if !is_link_input(&link) && !file && !anchor && local_url.is_none() {
            return;
        }
        // `#…`: a heading of this page, kept by its anchor — the first one
        // offered when what was typed names none; with none offered it stays
        // as typed.
        let heading = if anchor { self.anchor_heading(&link).or_else(|| self.anchor_candidates(cx).into_iter().next().map(|(id, _, t, s)| (id, t, s))) } else { None };
        let (orig_text, orig_link) = self.link_ui.orig.clone();
        let mut text = if only_link { orig_text.clone() } else { self.link_text_field.read(cx).text.clone() };
        if text.is_empty() {
            text = if let Some(h) = &heading {
                h.1.clone()
            } else if let Some(p) = &local {
                if p.fs_is_file() {
                    file_link_pair(p).map(|(label, _)| label).unwrap_or_else(|| clean_shown_path(p))
                } else {
                    clean_shown_path(p)
                }
            } else {
                link.clone()
            };
        }
        self.close_link_panel(window, cx);
        let url = match (&heading, anchor) {
            (Some(h), _) => format!("#{}", h.2),
            (None, true) => link.clone(),
            _ if file => link.clone(),
            _ if let Some(u) = local_url.clone() => u,
            _ => normalize(&link),
        };
        if text == orig_text && (link == orig_link || url == orig_link) {
            return;
        }
        if !file && !anchor && local_url.is_none() && !contains_url(&url) {
            return self.toast(crate::settings::tr("请输入有效的链接", "Enter a valid link"), cx);
        }
        self.core.sel = Selection { anchor: Pos::new(block, range.start), head: Pos::new(block, range.end) };
        self.core.checkpoint(EditKind::Other);
        self.core.break_coalescing();
        let end = if text == orig_text {
            range.end
        } else {
            self.core.replace_in_block(block, range.clone(), &text);
            range.start + text.len()
        };
        if let Some(t) = self.core.text_mut(block) {
            t.update_marks(range.start..end, |m| m.link = Some(url.clone()));
        }
        self.core.break_coalescing();
        self.core.sel = Selection::caret(Pos::new(block, end));
        self.changed(window, cx);
    }

    pub(super) fn close_link_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.menu, Some(Menu::Link { .. })) {
            self.menu = None;
        }
        window.focus(&self.focus, cx);
        self.restart_blink(window, cx);
        cx.notify();
    }

    /// The link panel: 文本 / 链接 rows, or just the URL, and 确认.
    pub(super) fn link_panel(&self, block: BlockId, range: Range<usize>, only_link: bool, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (x, bottom) = {
            let cache = self.cache.borrow();
            let l = cache.get(&block)?;
            let p = l.position_for(range.start);
            let rects = l.rects_for(range.clone());
            let bottom = rects.last().map_or(p.y + l.line_height, |r| r.bottom());
            (p.x, bottom)
        };
        self.probed(super::overlays::Probe::Point(Pos::new(block, range.start)));
        // The input: a small field, ringed while focused.
        let input = |id: &'static str, field: &Entity<TextField>| {
            let focused = field.read(cx).is_focused(window);
            Field::new(id).sized(FieldSize::Sm).focused(focused).w(px(280.)).child(field.clone())
        };
        let label = |t: &'static str| div().h(px(32.)).mr(px(8.)).flex().items_center().child(t);
        let ok = self.link_input_ok(cx);
        let candidates = self.anchor_candidates(cx);
        let can_pick_local = !cfg!(target_family = "wasm");
        let file_btn = can_pick_local.then(|| {
            Button::ghost("link-pick-file")
                .sized(ButtonSize::Sm)
                .icon("file-text")
                .ml(px(6.))
                .tip_above(crate::settings::tr("选择文件", "Choose file"), None)
                .on_click(cx.listener(|e, _, window, cx| e.pick_link_file(window, cx)))
        });
        let folder_btn = can_pick_local.then(|| {
            Button::ghost("link-pick-folder")
                .sized(ButtonSize::Sm)
                .icon("folder")
                .ml(px(2.))
                .tip_above(crate::settings::tr("选择文件夹", "Choose folder"), None)
                .on_click(cx.listener(|e, _, window, cx| e.pick_link_folder(window, cx)))
        });
        let button = Button::primary("link-ok").sized(ButtonSize::Sm).label(crate::settings::text("确认")).ml(px(if can_pick_local { 8. } else { 16. })).min_w(px(72.)).disabled(!ok)
            .when(ok, |d| d.on_click(cx.listener(|e, _, window, cx| e.submit_link(window, cx))));
        let rows = if only_link {
            div().child(input("link-url-input", &self.link_field))
        } else {
            div()
                .flex()
                .child(div().flex().flex_col().gap(px(10.)).child(label(crate::settings::text("文本"))).child(label(crate::settings::text("链接"))))
                .child(div().flex().flex_col().gap(px(10.)).child(input("link-text-input", &self.link_text_field)).child(input("link-url-input", &self.link_field)))
        };
        // Typing `#` offers this page's headings (本文标题) under the fields.
        let anchors = (!candidates.is_empty()).then(|| {
            let items = candidates.into_iter().enumerate().map(|(i, (_, level, text, slug))| {
                let glyph = if level <= 6 { format!("heading-{level}") } else { "heading".into() };
                let label = text.clone();
                MenuItem::new(SharedString::from(format!("link-anchor-{i}"))).editor_icon(glyph).label(label)
                    .on_click(cx.listener(move |e, _, window, cx| e.pick_anchor(&text, &slug, window, cx)))
            });
            div().px(px(4.)).pb(px(4.)).flex().flex_col()
                .child(MenuSeparator::new())
                .child(MenuLabel::new(crate::settings::tr("本文标题", "Headings in this document")))
                .children(items)
        });
        let el = Popover::new("link-panel")
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().p(px(16.)).flex().items_end().child(rows).children(file_btn).children(folder_btn).child(button))
            .children(anchors);
        Some(at(self.rel(point(x, bottom)), Anchor::TopLeft, el))
    }

    // ---- hover card

    /// The link at window point `p` (only over its glyphs).
    pub(super) fn link_under(&self, p: Point<Pixels>) -> Option<LinkRef> {
        let cache = self.cache.borrow();
        for (id, l) in cache.iter() {
            if !l.bounds.contains(&p) {
                continue;
            }
            let Some(t) = self.core.text_of(*id) else { continue };
            for (r, m) in t.spans() {
                if m.link.is_some() && l.rects_for(r.clone()).iter().any(|b| b.contains(&p)) {
                    return link_at(t, r.start).map(|(r, _)| (*id, r));
                }
            }
        }
        None
    }

    /// Pointer moved over the page (no button pressed).
    pub(super) fn link_hover(&mut self, p: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let target = p.and_then(|p| self.link_under(p)).filter(|(b, _)| *b != TITLE);
        if target != self.link_ui.target {
            self.link_ui.target = target;
            cx.notify();
        }
        self.sync_card(cx);
    }

    /// Move the card towards what the pointer is over, after the delay.
    fn sync_card(&mut self, cx: &mut Context<Self>) {
        let u = &mut self.link_ui;
        let busy = matches!(self.menu, Some(Menu::Link { .. })) || self.dragging;
        let want = if busy {
            None
        } else if u.over[0] || u.over[2] {
            u.card.clone()
        } else {
            u.target.clone()
        };
        if want == u.card {
            u.pending = None;
            return;
        }
        if u.pending.as_ref().is_some_and(|(w, _)| *w == want) {
            return;
        }
        let w = want.clone();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CARD_DELAY).await;
            let _ = this.update(cx, |e, cx| {
                if e.link_ui.pending.as_ref().is_some_and(|(p, _)| *p == w) {
                    e.link_ui.pending = None;
                    e.set_card(w, cx);
                }
            });
        });
        u.pending = Some((want, task));
    }

    fn set_card(&mut self, card: Option<LinkRef>, cx: &mut Context<Self>) {
        let u = &mut self.link_ui;
        if card.is_some() {
            u.shown += 1;
        }
        u.card = card;
        u.more = false;
        u.over = [false; 3];
        cx.notify();
    }

    /// Touch: a long press on a link lifts it over a menu, as Safari previews one
    /// (there is no web view to load the page in: the preview is where it leads).
    /// Returns whether the press was a link's.
    pub(super) fn hold_link(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        if !crate::design::touch() { return false }
        let Some(lr) = self.link_under(p) else { return false };
        crate::phone::haptic(crate::phone::Haptic::Medium);
        self.touch.menu = false;
        self.link_ui.held = Some(lr);
        cx.notify();
        true
    }

    pub(super) fn link_held(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lr = self.link_ui.held.clone()?;
        let url = self.link_url(&lr)?;
        let local_path = crate::markdown::file_url(&url).map(|p| PathBuf::from(clean_shown_path(&p)));
        let local_shown = local_path.as_deref().map(clean_shown_path);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let label = self.core.text_of(lr.0).and_then(|t| t.text.get(lr.1.clone()).map(str::to_string)).unwrap_or_default();
        let host = local_shown.clone().unwrap_or_else(|| url.split("://").nth(1).unwrap_or(&url).split(['/', '?', '#']).next().unwrap_or_default().to_string());
        let subtitle = local_shown.clone().unwrap_or_else(|| url.clone());
        let is_local_file = local_path.as_deref().is_some_and(|p| p.fs_is_file());
        let lead_icon = if is_local_file { "file-text" } else if local_shown.is_some() { "folder-input" } else { "globe" };
        let open_icon = if is_local_file { "file-text" } else if local_shown.is_some() { "folder" } else { "globe" };
        let is_local = local_shown.is_some();
        let row = |id: &'static str, glyph: &'static str, label: &'static str| MenuItem::new(id).icon(glyph).label(label);
        let (go, copy, edit, remove) = (url.clone(), subtitle.clone(), lr.clone(), lr.clone());
        let preview = div().w(px(vw - 32.)).p(px(16.)).rounded(px(14.)).bg(color::popover()).shadow(crate::design::shadow::popover()).occlude().flex().items_center().gap(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().size(px(40.)).flex_none().rounded(px(10.)).bg(color::muted()).flex().items_center().justify_center().child(icon(lead_icon, 22., color::muted_foreground())))
            .child(div().flex_1().min_w_0()
                .child(div().text_size(px(17.)).line_height(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(color::foreground()).truncate().child(crate::editor_ui::ui_text(if label.trim().is_empty() { host } else { label })))
                .child(div().text_size(px(13.)).line_height(px(18.)).text_color(color::muted_foreground()).line_clamp(3).child(crate::editor_ui::ui_text(subtitle))));
        let menu = div().w(px(250.)).p(px(6.)).rounded(px(14.)).bg(color::popover()).shadow(crate::design::shadow::popover()).occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(row("lh-open", open_icon, crate::settings::tr("打开链接", "Open link")).on_click(cx.listener(move |e, _, _, cx| {
                e.link_ui.held = None;
                if is_local { e.open_local_url(&go, cx); } else { open(cx, &go); }
                cx.notify();
            })))
            .child(row("lh-copy", "copy", if is_local { crate::settings::tr("复制路径", "Copy Path") } else { crate::settings::tr("拷贝链接", "Copy link") }).on_click(cx.listener(move |e, _, _, cx| {
                e.link_ui.held = None;
                write_clipboard_string(copy.clone(), cx);
                cx.notify();
            })))
            .when(!self.read_only, |d| d
                .child(row("lh-edit", "square-pen", crate::settings::text("编辑链接")).on_click(cx.listener(move |e, _, window, cx| { e.link_ui.held = None; e.open_link_panel(edit.0, edit.1.clone(), true, window, cx); })))
                .child(row("lh-remove", "bin", crate::settings::text("移除链接")).destructive(true).on_click(cx.listener(move |e, _, window, cx| { e.link_ui.held = None; e.remove_link(remove.clone(), window, cx); }))));
        Some(deferred(anchored().position(point(px(0.), px(0.))).child(
            div().id("link-held").relative().w(px(vw)).h(px(vh)).px(px(16.)).flex().flex_col().justify_center().gap(px(12.))
                .child(div().id("link-held-scrim").absolute().inset_0().bg(gpui::black().opacity(0.28)).occlude()
                    .on_mouse_down(MouseButton::Left, cx.listener(|e, _, _, cx| { cx.stop_propagation(); e.link_ui.held = None; cx.notify(); })))
                .child(preview).child(menu))).with_priority(2).into_any_element())
    }

    pub(super) fn hide_link_card(&mut self, cx: &mut Context<Self>) {
        self.link_ui.pending = None;
        if self.link_ui.card.is_some() {
            self.set_card(None, cx);
        }
    }

    fn card_over(&mut self, i: usize, on: bool, cx: &mut Context<Self>) {
        self.link_ui.over[i] = on;
        if i > 0 {
            // 更多 opens on hover and closes shortly after the pointer
            // leaves both the button and its menu.
            if on {
                self.link_ui.more_task = None;
                if !self.link_ui.more {
                    self.link_ui.more = true;
                    cx.notify();
                }
            } else if !self.link_ui.over[1] && !self.link_ui.over[2] {
                self.link_ui.more_task = Some(cx.spawn(async |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                    let _ = this.update(cx, |e, cx| {
                        if !e.link_ui.over[1] && !e.link_ui.over[2] {
                            e.link_ui.more = false;
                            cx.notify();
                        }
                    });
                }));
            }
        }
        self.sync_card(cx);
    }

    fn remove_link(&mut self, (block, range): LinkRef, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_link_card(cx);
        self.core.checkpoint(EditKind::Other);
        if let Some(t) = self.core.text_mut(block) {
            t.update_marks(range, |m| m.link = None);
        }
        self.core.break_coalescing();
        self.changed(window, cx);
    }

    /// The URL of a link reference.
    fn link_url(&self, (block, range): &LinkRef) -> Option<String> {
        self.core.text_of(*block).and_then(|t| link_at(t, range.start)).map(|(_, l)| l)
    }

    /// The hover card: URL, 编辑链接, 移除链接 | 更多.
    pub(super) fn link_card(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lr = self.link_ui.card.clone()?;
        if self.menu.is_some() {
            return None;
        }
        let url = self.link_url(&lr)?;
        let rects = self.cache.borrow().get(&lr.0)?.rects_for(lr.1.clone());
        let first = *rects.first()?;
        let union = rects.iter().skip(1).fold(first, |a, b| a.union(b));
        let view_top = self.list.viewport_bounds().top();
        let x = union.center().x - px(CARD_W / 2.);
        let above = first.top() - px(7. + CARD_H) >= view_top;
        let (pos, corner) = if above { (point(x, first.top() - px(7.)), Anchor::BottomLeft) } else { (point(x, union.bottom() + px(7.)), Anchor::TopLeft) };
        let btn = |id: &'static str, ic: &'static str, on: bool| {
            Button::ghost(id).sized(ButtonSize::Xs).ml(px(8.)).selected(on).when(on, |d| d.bg(color::accent()))
                .child(icon(ic, 18., if on { color::foreground() } else { color::muted_foreground() }))
        };
        let edit = lr.clone();
        let remove = lr.clone();
        let more = self.link_ui.more;
        let local_path = crate::markdown::file_url(&url).map(|p| PathBuf::from(clean_shown_path(&p)));
        let local_shown = local_path.as_deref().map(clean_shown_path);
        let card_text = local_shown.clone().unwrap_or_else(|| url.clone());
        let submenu = more.then(|| {
            let is_local = local_shown.is_some();
            let is_local_file = local_path.as_deref().is_some_and(|p| p.fs_is_file());
            let open_url = url.clone();
            let reveal_target = local_path.clone().filter(|p| p.fs_exists());
            let copied = local_shown.unwrap_or_else(|| url.clone());
            Popover::new("link-card-more")
                .menu()
                .absolute()
                .left(px(CARD_MORE_X - 9.))
                .top(px(8. + 24. + 2.))
                .w(px(SUBMENU_W))
                .on_hover(cx.listener(|e, h: &bool, _, cx| e.card_over(2, *h, cx)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(is_local, |d| {
                    d.child(
                        menu_item(
                            "lc-open-local",
                            if is_local_file { "file-text" } else { "folder" },
                            if is_local_file { crate::settings::tr("打开文件", "Open File") } else { crate::settings::tr("打开文件夹", "Open Folder") },
                        )
                        .on_click(cx.listener(move |e, _, _, cx| {
                            e.link_ui.more = false;
                            e.open_local_url(&open_url, cx);
                        })),
                    )
                })
                .when_some(reveal_target, |d, p| {
                    d.child(
                        menu_item("lc-reveal-local", "folder-open", crate::local_folders::show_in_files())
                            .on_click(cx.listener(move |e, _, _, cx| {
                                e.link_ui.more = false;
                                if crate::devtools::scripted() {
                                    eprintln!("reveal-local {}", p.display());
                                } else {
                                    cx.reveal_path(&p);
                                }
                            })),
                    )
                })
                .child(menu_item("lc-copy", if is_local { "copy" } else { "globe" }, if is_local { crate::settings::tr("复制路径", "Copy Path") } else { crate::settings::text("复制原始网页链接") }).on_click(cx.listener(move |e, _, _, cx| {
                    write_clipboard_string(copied.clone(), cx);
                    e.link_ui.more = false;
                    e.toast_kind(ToastKind::Success, if is_local { crate::settings::tr("已复制路径", "Path copied") } else { crate::settings::text("链接已复制到剪贴板") }, cx);
                })))
        });
        let el = Popover::new("link-card")
            .relative()
            .h(px(CARD_H))
            .w(px(CARD_W))
            .p(px(8.))
            .flex()
            .items_center()
            .on_hover(cx.listener(|e, h: &bool, _, cx| e.card_over(0, *h, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(184.))
                    .h(px(24.))
                    .flex_none()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .child(div().ml(px(4.)).pr(px(4.)).flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(color::muted_foreground()).child(crate::editor_ui::ui_text(card_text))),
            )
            .child(
                btn("lc-edit", "pen-line", false)
                    .tip_above(crate::settings::text("编辑链接"), None)
                    .on_click(cx.listener(move |e, _, window, cx| {
                        let (b, r) = edit.clone();
                        e.open_link_panel(b, r, false, window, cx);
                    })),
            )
            .child(
                btn("lc-remove", "unlink", false)
                    .tip_above(crate::settings::text("移除链接"), None)
                    .on_click(cx.listener(move |e, _, window, cx| e.remove_link(remove.clone(), window, cx))),
            )
            .child(Separator::new().vertical().ml(px(8.)).h(px(18.)))
            .child(
                btn("lc-more", "layout-grid", more)
                    .on_hover(cx.listener(|e, h: &bool, _, cx| e.card_over(1, *h, cx)))
                    .on_click(cx.listener(|e, _, _, cx| {
                        e.link_ui.more = true;
                        cx.notify();
                    })),
            )
            .children(submenu)
            .with_animation(("link-card-fade", self.link_ui.shown), Animation::new(Duration::from_millis(150)), |el, k| el.opacity(k));
        let _ = window;
        Some(at(self.rel(pos), corner, el))
    }

    // ---- click

    /// A plain press on a link remembers it; the release opens it.
    pub(super) fn link_press(&mut self, p: Pos) {
        self.link_ui.click = self.core.text_of(p.block).and_then(|t| link_at(t, p.offset)).map(|(_, l)| l);
    }

    pub(super) fn open_local_url(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some(raw) = crate::markdown::file_url(url) else {
            return self.toast_kind(ToastKind::Info, not_opened(), cx);
        };
        let native = PathBuf::from(clean_shown_path(&raw));
        if !native.fs_exists() {
            return self.toast_kind(ToastKind::Error, crate::settings::tr("文件夹或文件已移走或删除", "The folder or file was moved or deleted"), cx);
        }
        if crate::devtools::scripted() {
            let kind = if native.fs_is_dir() { "dir" } else { "file" };
            eprintln!("open-local {kind} {}", native.display());
            return;
        }
        if native.fs_is_dir() {
            if is_bundle_program_dir(&native) {
                cx.reveal_path(&native);
            } else {
                cx.open_with_system(&native);
            }
        } else if crate::local_files::opens_here(&native) {
            cx.emit(super::view::EditorEvent::OpenFile(native));
        } else if crate::local_files::runs_program(&native) {
            cx.reveal_path(&native);
        } else {
            cx.open_with_system(&native);
        }
    }

    pub(super) fn link_release(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self.link_ui.click.take()
            && self.core.sel.is_collapsed()
        {
            if url.starts_with('#') {
                match crate::markdown::find_heading(&self.core.doc, &url) {
                    Some(id) => self.go_to_heading(id, cx),
                    None => self.toast(crate::settings::tr("找不到这个标题", "Heading not found"), cx),
                }
            } else if crate::markdown::file_url(&url).is_some() {
                self.open_local_url(&url, cx);
            } else if url.starts_with("quiet-wiki:") || crate::paste::relative_link(&url) && !url.starts_with("www.") {
                cx.emit(super::view::EditorEvent::OpenRelative(url));
            } else if !open(cx, &normalize(&url)) { self.toast_kind(ToastKind::Info, not_opened(), cx); }
        }
    }

    /// Window rects of the link under the pointer (pointer cursor).
    pub(super) fn pointer_rects(&self) -> Vec<Bounds<Pixels>> {
        let Some((b, r)) = &self.link_ui.target else { return vec![] };
        self.cache.borrow().get(b).map(|l| l.rects_for(r.clone())).unwrap_or_default()
    }

    // ---- toolbar 更多

    /// Hover only tracks an already open dropdown; clicks control its lifetime.
    pub(super) fn tb_drop_over(&mut self, m: Menu, i: usize, on: bool, _cx: &mut Context<Self>) {
        self.link_ui.tb_task = None;
        if self.menu.as_ref() != Some(&m) { return; }
        self.link_ui.tb_over.retain(|value| *value != i);
        if on { self.link_ui.tb_over.push(i); }
    }

    /// The toolbar's 更多 menu: 文档库内搜索, 网页搜索.
    pub(super) fn tb_more_menu(&self, cx: &mut Context<Self>) -> Popover {
        Popover::new("tb-more-menu")
            .menu()
            .w(px(SUBMENU_W))
            .on_hover(cx.listener(|e, h: &bool, _, cx| e.tb_drop_over(Menu::TbMore, 1, *h, cx)))
            .child(menu_item("tm-search", "search", crate::settings::text("文档库内搜索")).on_click(cx.listener(|e, _, _, cx| {
                e.menu = None;
                let q = e.core.selected_text();
                cx.emit(super::view::EditorEvent::Search(q));
            })))
            .child(menu_item("tm-web", "globe", crate::settings::text("网页搜索")).on_click(cx.listener(|e, _, _, cx| {
                e.menu = None;
                let q = e.core.selected_text();
                open(cx, &web_search_url(&q));
                cx.notify();
            })))
    }
}

/// Percent-encode for a query value (`encodeURIComponent`).
fn encode_query(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 网页搜索: the site is a preference (设置 › 通用), Google by default.
fn web_search_url(s: &str) -> String {
    let base = match crate::settings::prefs().search_engine.as_str() {
        "bing" => "https://www.bing.com/search?q=",
        "baidu" => "https://www.baidu.com/s?wd=",
        "duckduckgo" => "https://duckduckgo.com/?q=",
        _ => "https://www.google.com/search?q=",
    };
    format!("{base}{}", encode_query(s))
}

/// A menu row: glyph and label.
fn menu_item(id: &'static str, ic: &'static str, label: &'static str) -> MenuItem {
    MenuItem::new(id).icon(ic).label(label)
}

use crate::input::TextField;

#[cfg(test)]
mod tests {
    use super::{clean_shown_path, contains_url, file_link_pair, folder_link_pair, is_bundle_program_dir, is_link_input, link_at, local_existing_path, local_file_path, local_folder_path, local_link_pair, local_path_input, normalize, openable};
    use crate::model::{Marks, RichText};
    use std::path::Path;

    #[test]
    fn input_rule() {
        for ok in ["example.com", "https://example.com/a?b=c#d", "www.baidu.com", "localhost:8080", "http://127.0.0.1/x", "a@b.com", "mailto:a@b.cn", "ftp://host", "git://x"] {
            assert!(is_link_input(ok), "{ok}");
        }
        for bad in ["", "hello", "hello world", "一个链接", "data:a@b.com", "http://"] {
            assert!(!is_link_input(bad), "{bad}");
        }
    }

    #[test]
    fn normalizes() {
        assert_eq!(normalize("example.com"), "http://example.com");
        assert_eq!(normalize("HTTPS://x.cn"), "HTTPS://x.cn");
        assert_eq!(normalize("a@b.com"), "mailto:a@b.com");
        assert_eq!(normalize("svn://repo"), "svn://repo");
        assert!(contains_url("http://example.com"));
        assert!(contains_url("http://a.io"));
        assert!(!contains_url("hello"));
    }

    #[test]
    fn opens_only_web_and_mail_schemes() {
        for ok in ["https://example.com/a?b", "HTTP://X.CN", "mailto:a@b.cn", "vscode://file/x", "VSCode:x"] { assert!(openable(ok), "{ok}"); }
        // Recognized as links, not opened.
        for scheme in ["ftp", "sftp", "ftps", "nfs", "svn", "git"] { let u = format!("{scheme}://host/x"); assert!(is_link_input(&u) && !openable(&u), "{u}"); }
        for bad in ["javascript:alert(1)", "JavaScript:x", "file:///etc/passwd", "FILE:/Applications/Calculator.app", "data:text/html,x", "x-apple.systempreferences:", "smb://host/share",
            " https://x", "https://x\n-a", "https://x\u{7f}", "https://x\u{0}", "/etc/passwd", "\\\\host\\share"] {
            assert!(!openable(bad), "{bad:?}");
        }
        // A bare address gets `http://`, whatever it looks like.
        assert!(normalize("javascript:alert(1)").starts_with("http://"));
        assert!(normalize("file:///etc/passwd").starts_with("http://"));
    }

    #[test]
    fn link_ranges() {
        let mut t = RichText::default();
        t.push("ab", Marks::default());
        t.push("cd", Marks { link: Some("u".into()), ..Default::default() });
        t.push("ef", Marks { link: Some("u".into()), bold: true, ..Default::default() });
        t.push("g", Marks::default());
        assert_eq!(link_at(&t, 3), Some((2..6, "u".into())));
        assert_eq!(link_at(&t, 5), Some((2..6, "u".into())));
        assert_eq!(link_at(&t, 1), None);
        assert_eq!(link_at(&t, 6), None);
    }

    #[test]
    fn local_folder_inputs_and_safety_guards() {
        for ok in [r#""D:\RawData\2026-12\exp 01""#, r"D:\RawData\exp-01", "C:/Data/run1", r"\\nas\lab\raw", "/Volumes/Data/exp-01", "file:///D:/RawData/exp%2001"] {
            assert!(local_path_input(ok).is_some(), "{ok}");
        }
        for bad in ["", "https://example.com/data", "relative/folder", "./sub", "../up", "D:\\bad\npath"] {
            assert!(local_path_input(bad).is_none(), "{bad:?}");
        }
        assert_eq!(clean_shown_path(Path::new(r"\\?\D:\RawData\exp 01")), if cfg!(windows) { r"D:\RawData\exp 01" } else { r"\\?\D:\RawData\exp 01" });
        let (shown, url) = folder_link_pair(Path::new(r"D:\RawData\2026 (batch 1)")).unwrap();
        assert_eq!(url, "file:///D:/RawData/2026%20%28batch%201%29");
        if cfg!(windows) {
            assert_eq!(shown, r"D:\RawData\2026 (batch 1)");
        }
        assert!(is_bundle_program_dir(Path::new("/Applications/Calculator.app")));
        assert!(is_bundle_program_dir(Path::new("/tmp/Installer.PKG")));
        assert!(!is_bundle_program_dir(Path::new(r"D:\RawData\exp.v2")));
        assert!(!is_bundle_program_dir(Path::new(r"D:\RawData\2026-12")));

        let dir = fdl_core::vfs::temp_dir().join(format!("pawmd-folder-link-{}", uuid::Uuid::new_v4()));
        fdl_core::vfs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample (v1).csv");
        fdl_core::vfs::write(&file, b"a,b\n1,2\n").unwrap();
        assert_eq!(local_folder_path(&format!("\"{}\"", dir.display())), Some(dir.clone()));
        assert_eq!(local_folder_path(&file.to_string_lossy()), None);
        assert_eq!(local_file_path(&format!("\"{}\"", file.display())), Some(file.clone()));
        assert_eq!(local_file_path(&dir.to_string_lossy()), None);
        assert_eq!(local_existing_path(&file.to_string_lossy()), Some(file.clone()));
        assert_eq!(local_existing_path(&dir.to_string_lossy()), Some(dir.clone()));
        let (flabel, furl) = file_link_pair(&file).unwrap();
        assert_eq!(flabel, "sample (v1).csv");
        assert!(furl.starts_with("file:///") && furl.ends_with("sample%20%28v1%29.csv"), "{furl}");
        assert_eq!(local_link_pair(&file).unwrap().0, "sample (v1).csv");
        assert_eq!(local_link_pair(&dir).unwrap().0, clean_shown_path(&dir));
        let _ = fdl_core::vfs::remove_dir_all(&dir);
    }
}

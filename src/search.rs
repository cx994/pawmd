//! 搜索 dialog: a 540-wide white dialog with the input row, 最近浏览 / hit
//! rows and a gray footer. Locally there is one owner and no sessions or
//! spaces, so each row's extra line is just 所有者 + the opened / modified
//! times. The design's `Dialog` shell, quiet row fills, monochrome page glyphs.

use crate::app::Workspace;
use crate::settings::display_title;
use crate::store::Entry;
use crate::design::{Button, ButtonSize, Dialog, Separator, scrim};
use crate::theme::{self, Theme};
use crate::ui::{ROW_RADIUS, TipExt, TipSide, format_visit, icon, ui_runs, ui_text};
use gpui::{prelude::FluentBuilder, *};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/// How many documents 最近浏览 lists.
const RECENT: usize = 20;
/// Body text kept for a hit's two-line summary.
const SUMMARY_CHARS: usize = 160;
/// The summary joins its blocks with three no-break spaces.
const SUMMARY_SEP: &str = "\u{a0}\u{a0}\u{a0}";
/// A hit row without a summary: padding 8 / 8, title 20, extra line 2 + 20.
const ROW_H: f32 = 58.;
/// Horizontal padding/chrome around `result_info` inside the search dialog:
/// list px(6) * 2 + row pl(12) + icon slot (24 + mr 10) + row pr(10) = 68.
const LIST_PAD_X: f32 = 6.;
const ROW_PAD_L: f32 = 12.;
const ROW_PAD_R: f32 = 10.;
const ICON_SLOT_W: f32 = 24. + 10.;
const ROW_CHROME_W: f32 = 2. * LIST_PAD_X + ROW_PAD_L + ICON_SLOT_W + ROW_PAD_R;

/// True net width available to `result_info` (matched by `search_heights` and
/// identical whether a row is selected or not).
fn info_width(dialog_w: f32, scroll_room: f32) -> f32 { (dialog_w - ROW_CHROME_W - scroll_room).max(180.) }
/// How many further hits a result lists under its row (#467).
const MORE: usize = 3;
/// A further hit's row: padding 4 / 4, one line of 20.
const MORE_H: f32 = 28.;
/// Body text kept for a further hit's line.
const LINE_CHARS: usize = 120;
/// A phone's results: how many, and each row's height (a title and one line).
const PHONE_ROWS: usize = 200;
const PHONE_ROW_H: f32 = 60.;

/// Case-insensitive match position in `hay`, in `hay`'s own byte offsets.
pub(crate) fn find_ci(hay: &str, needle_lower: &str) -> Option<Range<usize>> {
    if needle_lower.is_empty() {
        return None;
    }
    find_folded(hay, &hay.to_lowercase(), needle_lower)
}

/// [`find_ci`] with `hay.to_lowercase()` already at hand.
fn find_folded(hay: &str, lower: &str, needle_lower: &str) -> Option<Range<usize>> {
    if lower.len() == hay.len() {
        let i = lower.find(needle_lower)?;
        (hay.is_char_boundary(i) && hay.is_char_boundary(i + needle_lower.len())).then(|| i..i + needle_lower.len())
    } else {
        let i = hay.find(needle_lower)?;
        Some(i..i + needle_lower.len())
    }
}

/// The 搜索 toggles at the right of the input row.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SearchOptions {
    /// 区分大小写: the query is matched as typed, not lowercased.
    pub case: bool,
    /// 全词匹配: a match may not run on into the letters or digits around it.
    pub word: bool,
    /// 只搜标题: bodies are not searched.
    pub title_only: bool,
}

/// A letter, digit or `_` that 全词匹配 won't cut through. CJK ideographs,
/// kana and Hangul are written without spaces, so each stands alone.
fn wordy(c: char) -> bool {
    (c.is_alphanumeric() || c == '_') && !matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0x20000..=0x2fa1f)
}

/// `m` (a match of `q`) is a whole word of `hay`: a word character at
/// either end of `q` doesn't continue into one outside.
fn whole(hay: &str, m: &Range<usize>, q: &str) -> bool {
    let joins = |inner: Option<char>, outer: Option<char>| inner.is_some_and(wordy) && outer.is_some_and(wordy);
    !joins(q.chars().next(), hay[..m.start].chars().next_back()) && !joins(q.chars().next_back(), hay[m.end..].chars().next())
}

/// The first match of `q` in `hay` at or after `from`, under `o`, in `hay`'s
/// byte offsets. `lower` is `hay.to_lowercase()` (unused with `o.case`); `q`
/// is lowercase unless `o.case`.
fn find_opt(hay: &str, lower: &str, q: &str, o: SearchOptions, mut from: usize) -> Option<Range<usize>> {
    if q.is_empty() {
        return None;
    }
    loop {
        let r = if o.case {
            hay[from..].find(q).map(|i| i..i + q.len())
        } else if lower.len() == hay.len() && lower.is_char_boundary(from) {
            find_folded(&hay[from..], &lower[from..], q)
        } else {
            find_ci(&hay[from..], q)
        }?;
        let m = from + r.start..from + r.end;
        if !o.word || whole(hay, &m, q) {
            return Some(m);
        }
        from = m.start + hay[m.start..].chars().next().map_or(1, char::len_utf8);
    }
}

/// The query's terms (#467): words set apart by spaces are each to be found,
/// anywhere in the document; text written without them (CJK) is one term.
fn terms(q: &str) -> Vec<&str> {
    let mut ts: Vec<&str> = vec![];
    for t in q.split_whitespace() { if !ts.contains(&t) { ts.push(t) } }
    ts
}

/// [`find_opt`] for whichever term of `q` comes first (the longer at a tie).
fn find_any(hay: &str, lower: &str, q: &str, o: SearchOptions, from: usize) -> Option<Range<usize>> {
    terms(q).into_iter().filter_map(|t| find_opt(hay, lower, t, o, from)).min_by_key(|m| (m.start, std::cmp::Reverse(m.end)))
}

/// Every term of `q` is in `hay`.
fn has_all(hay: &str, lower: &str, q: &str, o: SearchOptions) -> bool {
    let ts = terms(q);
    !ts.is_empty() && ts.into_iter().all(|t| find_opt(hay, lower, t, o, 0).is_some())
}

/// Every match of a term of `q` in `hay`, in order, none overlapping.
fn find_all(hay: &str, q: &str, o: SearchOptions) -> Vec<Range<usize>> {
    let lower = if o.case { String::new() } else { hay.to_lowercase() };
    let mut out = vec![];
    let mut at = 0;
    while let Some(m) = find_any(hay, &lower, q, o, at) {
        at = m.end;
        out.push(m);
    }
    out
}

/// Where a result's further hits are (#467): in `body`, the first hit on
/// each of up to `MORE` lines after the line of its first hit.
fn more_hits(body: &str, lower: &str, q: &str, o: SearchOptions) -> Vec<usize> {
    let mut out = vec![];
    let Some(mut m) = find_any(body, lower, q, o, 0) else { return out };
    while out.len() < MORE {
        let Some(nl) = body[m.end..].find('\n') else { break };
        let Some(next) = find_any(body, lower, q, o, m.end + nl + 1) else { break };
        out.push(next.start);
        m = next;
    }
    out
}

/// A further hit's line: its body line from about 16 characters before the
/// hit at `at`, with the hits in it.
fn hit_line(body: &str, at: usize, q: &str, o: SearchOptions) -> (String, Vec<Range<usize>>) {
    let start = body[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = body[at..].find('\n').map_or(body.len(), |i| at + i);
    let before: Vec<usize> = body[start..at].char_indices().map(|(i, _)| start + i).collect();
    let cut = if before.len() > 16 { before[before.len() - 16] } else { start };
    let mut text = String::from(if cut > start { "…" } else { "" });
    text.extend(body[cut..end].trim_end().chars().take(LINE_CHARS));
    let hits = find_all(&text, q, o);
    (text, hits)
}

/// Where the editor finds the body hit at `at` (#467): its text lowercased,
/// the body line it is on, and how many hits of that text (as the editor
/// finds them, without regard to case) come before it on lines reading the same.
pub(crate) fn hit_anchor(body: &str, at: usize, q: &str, o: SearchOptions) -> Option<(String, String, usize)> {
    let lower = if o.case { String::new() } else { body.to_lowercase() };
    let m = find_any(body, &lower, q, o, at)?;
    let term = body[m.clone()].to_lowercase();
    let start = body[..m.start].rfind('\n').map_or(0, |i| i + 1);
    let end = body[m.start..].find('\n').map_or(body.len(), |i| m.start + i);
    let line = &body[start..end];
    let count = |s: &str| fdl_core::find::find_in(&fdl_core::model::RichText::plain(s), &term).len();
    let nth = body[..start].split('\n').filter(|l| *l == line).map(count).sum::<usize>() + count(&line[..m.start - start]);
    Some((term, line.to_string(), nth))
}

/// Body text from the block holding the first match, with about 16
/// characters of context before it and the following blocks after it.
pub(crate) fn snippet(body: &str, q: &str, o: SearchOptions) -> Option<(String, Vec<Range<usize>>)> {
    if q.is_empty() || o.title_only {
        return None;
    }
    snippet_folded(body, &if o.case { String::new() } else { body.to_lowercase() }, q, o)
}

/// [`snippet`] with `body.to_lowercase()` already at hand.
fn snippet_folded(body: &str, lower: &str, q: &str, o: SearchOptions) -> Option<(String, Vec<Range<usize>>)> {
    let text = snippet_text(body, lower, q, o)?;
    let hits = find_all(&text, q, o);
    Some((text, hits))
}

/// [`snippet_folded`]'s text without the hits; none under 只搜标题.
fn snippet_text(body: &str, lower: &str, q: &str, o: SearchOptions) -> Option<String> {
    if q.is_empty() || o.title_only {
        return None;
    }
    let m = find_any(body, lower, q, o, 0)?;
    let line_start = body[..m.start].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let before: Vec<(usize, char)> = body[line_start..m.start].char_indices().collect();
    let cut = if before.len() > 16 { line_start + before[before.len() - 16].0 } else { line_start };
    let mut text = String::from(if cut > line_start { "…" } else { "" });
    let mut chars = 0;
    for line in body[cut..].lines().map(str::trim_end).filter(|l| !l.trim().is_empty()) {
        if !text.is_empty() && text != "…" {
            text.push_str(SUMMARY_SEP);
        }
        for ch in line.chars() {
            text.push(ch);
            chars += 1;
            if chars >= SUMMARY_CHARS {
                break;
            }
        }
        if chars >= SUMMARY_CHARS {
            break;
        }
    }
    Some(text)
}

/// The summary as two lines at most, ending in "…" when cut. GPUI's own
/// `line_clamp` truncates at twice the width, ignoring wrap leftovers.
pub(crate) fn summary_text(text: String, mut hits: Vec<Range<usize>>, width: f32, window: &Window) -> StyledText {
    let style = summary_style(window);
    let lines = |s: &str| summary_lines(s, &style, &[], width, window);
    let text = if lines(&text) <= 2 {
        text
    } else {
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let (mut lo, mut hi) = (0, ends.len());
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if lines(&format!("{}…", &text[..ends[mid]])) <= 2 { lo = mid } else { hi = mid }
        }
        let cut = ends[lo];
        hits.retain(|r| r.end <= cut);
        format!("{}…", &text[..cut])
    };
    let runs = ui_runs(&text, &style, &hits, Theme::link());
    StyledText::new(text).with_runs(runs)
}

fn summary_style(window: &Window) -> TextStyle {
    let mut style = window.text_style();
    style.font_family = theme::ui_family().into();
    style.font_size = px(12.).into();
    style.color = Theme::text_caption();
    style
}

/// How many lines `s`, with `hits` in the link colour, wraps to in a summary `width` wide.
fn summary_lines(s: &str, style: &TextStyle, hits: &[Range<usize>], width: f32, window: &Window) -> usize {
    window
        .text_system()
        .shape_text(s.to_string().into(), px(12.), &ui_runs(s, style, hits, Theme::link()), Some(px(width)), None)
        .map(|ls| ls.iter().map(|l| l.wrap_boundaries().len() + 1).sum::<usize>())
        .unwrap_or(1)
}

/// A library document's title and body, lowercased once (`None` when that
/// changes nothing): lowercasing all of them on every keystroke, several
/// times a frame, made typing in 搜索 lag on big libraries (#332).
struct Folded {
    id: String,
    title: String,
    body: Arc<str>,
    title_l: Option<String>,
    body_l: Option<Box<str>>,
    /// The title in 拼音, where it has Chinese (#563).
    spelling: Option<fdl_core::spell::Spelling>,
}

impl Folded {
    fn new(e: &Entry) -> Self {
        let title_l = e.title.to_lowercase();
        let body_l = e.body.to_lowercase();
        Folded {
            id: e.id.clone(),
            title: e.title.clone(),
            body: e.body.clone(),
            title_l: (title_l != e.title).then_some(title_l),
            body_l: (*body_l != *e.body).then(|| body_l.into()),
            spelling: fdl_core::spell::spelling(&e.title),
        }
    }
    fn title_l(&self) -> &str { self.title_l.as_deref().unwrap_or(&self.title) }
    fn body_l(&self) -> &str { self.body_l.as_deref().unwrap_or(&self.body) }
    /// Still describes `e`'s text.
    fn holds(&self, e: &Entry) -> bool {
        self.id == e.id && self.title == e.title && (Arc::ptr_eq(&self.body, &e.body) || self.body == e.body)
    }
}

/// The search index: [`Folded`] copies aligned with `Workspace::entries`,
/// checked against them on each use (they are replaced in many places), and
/// the last query's hits with their row heights.
#[derive(Default)]
pub(crate) struct SearchCache {
    docs: Vec<Folded>,
    /// Bumped whenever `docs` changes; older hits are stale.
    generation: u64,
    hits: Option<Hits>,
    /// The toggles in effect.
    pub(crate) options: SearchOptions,
    /// Advances of printable ASCII in the summary font (界面字体), for [`min_width`].
    ascii: Option<(&'static str, [f32; 128])>,
}

struct Hits {
    generation: u64,
    tags_generation: u64,
    q: String,
    options: SearchOptions,
    /// Indices into the entries: title hits, then body hits, each in list order.
    rows: Vec<usize>,
    /// What the list shows: each row's entry, then its further hits (#467)
    /// as body offsets ([`more_hits`]).
    items: Vec<(usize, Option<usize>)>,
    /// The entries left out as twins of others (`SharedStore::twins`).
    twins: Vec<bool>,
    /// Each item's height in the 界面字体 and dialog width it was measured in on first render.
    heights: Option<(&'static str, u32, Vec<f32>)>,
}

impl SearchCache {
    fn sync(&mut self, entries: &[Entry]) {
        if self.docs.len() == entries.len() && self.docs.iter().zip(entries).all(|(d, e)| d.holds(e)) {
            // Same text in a new allocation: keep the new one so the next check is a pointer compare.
            for (d, e) in self.docs.iter_mut().zip(entries) { d.body = e.body.clone(); }
            return;
        }
        let mut old: HashMap<String, Folded> = std::mem::take(&mut self.docs).into_iter().map(|d| (d.id.clone(), d)).collect();
        self.docs = entries
            .iter()
            .map(|e| match old.remove(&e.id) {
                Some(d) if d.holds(e) => Folded { body: e.body.clone(), ..d },
                _ => Folded::new(e),
            })
            .collect();
        self.generation += 1;
    }

    /// The hits for `q` (not empty; lowercase unless 区分大小写) among `entries`, but `twins`.
    fn rows(&mut self, entries: &[Entry], q: &str, twins: Vec<bool>, entries_generation: u64) -> &mut Hits {
        self.sync(entries);
        let (keywords, tags) = fdl_core::tags::split_query(q);
        let tags_generation = if tags.is_empty() { 0 } else { entries_generation };
        let o = self.options;
        if !matches!(&self.hits, Some(h) if h.generation == self.generation && h.tags_generation == tags_generation && h.q == q && h.options == o && h.twins == twins) {
            // No toggle on: a plain `contains` on the lowercased text.
            let plain = o == SearchOptions::default();
            let ts = terms(&keywords);
            let hit = |text: &str, lower: &str, t: &str| if plain { lower.contains(t) } else { find_opt(text, lower, t, o, 0).is_some() };
            let (mut rows, mut body) = (vec![], vec![]);
            let mut in_title = vec![false; ts.len()];
            for (i, d) in self.docs.iter().enumerate() {
                // A folder with a 正文 is found as that document (#357), not twice.
                if entries[i].note.is_some() || twins[i] || !tags.iter().all(|k| entries[i].tags.iter().any(|t| fdl_core::tags::matches(&t.key, k))) { continue; }
                // Every term, each in the title or the body (#467).
                // A Chinese title by its 拼音 too, where case doesn't count, from two letters on (one would find most titles) (#563).
                for (k, t) in ts.iter().enumerate() { in_title[k] = hit(&d.title, d.title_l(), t) || !o.case && t.len() > 1 && d.spelling.as_ref().is_some_and(|s| s.finds(t)) }
                if in_title.iter().all(|&b| b) {
                    rows.push(i)
                } else if !o.title_only && ts.iter().zip(&in_title).all(|(t, &b)| b || hit(&d.body, d.body_l(), t)) {
                    body.push(i)
                }
            }
            rows.extend(body);
            let mut items = Vec::with_capacity(rows.len());
            for &i in &rows {
                items.push((i, None));
                if !o.title_only && !keywords.is_empty() { let d = &self.docs[i]; items.extend(more_hits(&d.body, d.body_l(), &keywords, o).into_iter().map(|at| (i, Some(at)))) }
            }
            self.hits = Some(Hits { generation: self.generation, tags_generation, q: q.into(), options: o, rows, items, twins, heights: None });
        }
        self.hits.as_mut().unwrap()
    }
}

/// A lower bound for the summary width of `s`: ASCII at 90% of its advance
/// (cached in `ascii`), CJK ideographs, kana and Hangul at 80% of the em,
/// the rest 0.
fn min_width(ascii: &mut Option<(&'static str, [f32; 128])>, s: &str, style: &TextStyle, window: &Window) -> f32 {
    let family = theme::ui_family();
    if ascii.as_ref().is_none_or(|(f, _)| *f != family) {
        let ts = window.text_system();
        let font = ts.resolve_font(&style.font());
        *ascii = Some((family, std::array::from_fn(|c| match c as u8 {
            b' '..=b'~' => ts.advance(font, px(12.), c as u8 as char).map(|s| f32::from(s.width)).unwrap_or(0.),
            _ => 0.,
        })));
    }
    let adv = &ascii.as_ref().unwrap().1;
    s.chars()
        .map(|c| match c as u32 {
            c @ 0..128 => adv[c as usize] * 0.9,
            0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7a3 => 12. * 0.8,
            _ => 0.,
        })
        .sum()
}

/// `e` is a result for `q` through its body, not its title alone (see `SearchCache::rows`).
fn body_hit(e: &Entry, q: &str, o: SearchOptions) -> bool {
    !q.is_empty() && !o.title_only && !has_all(&e.title, &if o.case { String::new() } else { e.title.to_lowercase() }, q, o)
}

/// The glyph of a file titled by its name: Markdown, a 画板; else a page.
pub(crate) fn file_glyph(m: &crate::store::Meta) -> &'static str {
    match m.kind {
        crate::store::DocKind::Board => "board",
        crate::store::DocKind::Table => "doc-table",
        _ if m.markdown => "doc-md",
        _ => "doc",
    }
}

/// A result's icon: the page's emoji, or the page glyph.
pub(crate) fn entry_icon(e: &Entry) -> Div {
    match &e.icon {
        _ if e.meta.named_by_file() => doc_icon_named(file_glyph(&e.meta)),
        Some(em) => div().flex_none().size(px(24.)).mr(px(10.)).flex().items_center().justify_center().text_size(px(20.)).child(em.clone()),
        None => doc_icon(),
    }
}

/// A page without an emoji: the monochrome page glyph (the sidebar's), in
/// a 24 slot.
pub(crate) fn doc_icon() -> Div { doc_icon_named("doc") }

/// A page glyph by name (`doc`, `doc-md` for a Markdown file), in a 24 slot.
pub(crate) fn doc_icon_named(name: &str) -> Div {
    div()
        .flex_none()
        .size(px(24.))
        .mr(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name, 18., Theme::icon()))
}

/// A text-glyph toggle of the input row, as 文档内查找's `.*`: a small ghost
/// button, selected while on.
fn option_toggle(id: &'static str, glyph: &'static str, underline: bool, on: bool, tip: &'static str) -> Button {
    Button::ghost(id).sized(ButtonSize::Xs).selected(on).w(px(24.)).font_weight(FontWeight::SEMIBOLD)
        .when(underline, |d| d.underline()).label(glyph).tip_label(tip.into(), TipSide::Below)
}

/// One `·`-separated part of a row's extra line.
fn extra_segment(glyph: Option<&'static str>, text: String, hits: Vec<Range<usize>>) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .children(glyph.map(|g| icon(g, 12., Theme::icon_muted()).mr(px(4.))))
        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(ui_text(text).hits(hits, Theme::link())))
}

/// A result's extra line: its folder path (or owner fallback) and recent time.
fn extra_line(e: &Entry, path: Option<&str>, q: &str, o: SearchOptions) -> Div {
    let mut extra: Vec<(bool, Div)> = vec![];
    if let Some(p) = path.filter(|s| !s.is_empty()) {
        let hits = if q.is_empty() { vec![] } else { find_all(p, q, o) };
        extra.push((true, extra_segment(Some("folder"), p.to_string(), hits)));
    } else {
        extra.push((false, extra_segment(None, crate::settings::tr("所有者：我", "Owner: me").into(), vec![])));
    }
    if e.meta.modified > 0 {
        extra.push((false, extra_segment(Some("pen-line"), crate::localized_format!("我在 {}修改过", "Modified {}", format_visit(e.meta.modified)), vec![])));
    } else if e.meta.opened > 0 {
        extra.push((false, extra_segment(Some("eye"), crate::localized_format!("你在 {}打开过", "Opened {}", format_visit(e.meta.opened)), vec![])));
    }
    let extra = extra.into_iter().enumerate().flat_map(|(i, (shrink, seg))| {
        let seg = if shrink { seg.flex_shrink_1().min_w_0().overflow_hidden() } else { seg };
        [(i > 0).then(|| div().flex_none().child(" · ")), Some(seg)].into_iter().flatten()
    });
    div()
        .mt(px(2.))
        .h(px(20.))
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(12.))
        .line_height(px(20.))
        .text_color(Theme::text_caption())
        .children(extra)
}

/// A result's title (13pt semibold, hits in the link colour), summary and extra line.
pub(crate) fn result_info(e: &Entry, path: Option<&str>, q: &str, o: SearchOptions, summary: Option<(String, Vec<Range<usize>>)>, width: f32, window: &Window) -> Div {
    let title = display_title(&e.title);
    let title_hits = find_all(&title, q, o);
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Theme::text())
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(ui_text(title).hits(title_hits, Theme::link())),
        )
        .children(summary.map(|(text, hits)| div().text_size(px(12.)).line_height(px(20.)).child(summary_text(text, hits, width, window))))
        .child(extra_line(e, path, q, o))
}

impl Workspace {
    pub(crate) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.still_loading(cx) { return }
        if !self.search_open {
            self.search_return_focus = window.focused(cx);
        }
        self.search_open = true;
        self.search_sel = Some(0);
        self.row_menu = None;
        self.doc_menu = false;
        self.doc_sub = None;
        let search = self.search.clone();
        let phone = theme::compact(f32::from(window.viewport_size().width));
        search.update(cx, |s, cx| {
            // The dialog's query reads at body size, above the 13pt rows.
            s.size = 15.;
            s.line_height = 22.;
            // A phone's field, as iOS sets it.
            if phone { s.size = 16.; }
            s.set_text("", cx)
        });
        window.focus(&search.focus_handle(cx), cx);
        self.search_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub(crate) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_open {
            return;
        }
        self.search_open = false;
        if let Some(prev) = self.search_return_focus.take().filter(|f| f.is_rendered(window)) {
            window.focus(&prev, cx);
        } else if self.view == crate::app::View::Doc && let Some(ed) = &self.editor {
            let f = ed.read(cx).focus.clone();
            window.focus(&f, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Folder breadcrumb path for a search hit (e.g. `产品研发 / 桌面体验优化`).
    fn search_path(&self, e: &Entry) -> String {
        if e.meta.local()
            && let Some(p) = self.store.local_path(&e.id)
            && let Some(dir) = p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned())
        {
            return dir;
        }
        let mut parts: Vec<String> = self.ancestors(&e.id).into_iter()
            .filter(|a| crate::shared_store::top_of_row(&a.id).is_none())
            .map(|a| display_title(&a.title))
            .collect();
        let top = self.folder_name(&e.top);
        if (parts.is_empty() || self.store.top_folders().len() > 1) && !top.is_empty() {
            parts.insert(0, top);
        }
        parts.join(" / ")
    }

    fn search_tag_picks(&self, cx: &App) -> Option<(String, Vec<(String, usize)>)> {
        let raw = &self.search.read(cx).text;
        if raw.ends_with(char::is_whitespace) { return None }
        let start = raw.rfind(char::is_whitespace).map_or(0, |i| i + raw[i..].chars().next().unwrap().len_utf8());
        let q = raw[start..].strip_prefix(fdl_core::tags::HASHES)?;
        if !fdl_core::tags::query_valid(q) { return None }
        let index = self.tag_index();
        let key = fdl_core::tags::key(q);
        if index.nodes.contains_key(&key) { return None }
        let rows = index.suggestions(&key, 6).into_iter().map(|(_, n)| (n.shown.clone(), n.docs.len())).collect::<Vec<_>>();
        (!rows.is_empty()).then(|| (raw[..start].to_owned(), rows))
    }

    fn search_tag_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, rows) = self.search_tag_picks(cx)?;
        let mut menu = div().flex_none().flex().flex_col().px(px(crate::design::menu::PAD));
        for (i, (shown, count)) in rows.into_iter().enumerate() {
            menu = menu.child(crate::design::MenuItem::new(("search-tag-pick", i)).icon("ft-number")
                .label(format!("#{shown}")).shortcut(count.to_string()).selected(self.search_sel == Some(i))
                .on_click(cx.listener(move |w, _, window, cx| w.pick_search(i, window, cx))));
        }
        Some(menu.into_any_element())
    }

    /// First result is selected; an empty result list has no selection.
    pub(crate) fn default_search_sel(&self, cx: &App) -> Option<usize> {
        (self.search_tag_picks(cx).is_some() || !self.search_results(cx).is_empty()).then_some(0)
    }

    pub(crate) fn pick_search(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((prefix, tags)) = self.search_tag_picks(cx) {
            if let Some((shown, _)) = tags.get(row) {
                let query = format!("{prefix}#{shown} ");
                self.search.update(cx, |f, cx| f.set_text(&query, cx));
                self.search_sel = self.default_search_sel(cx);
                self.search_scroll.set_offset(Point::default());
                cx.notify();
                window.focus(&self.search.focus_handle(cx), cx);
            }
            return;
        }
        let (q, o) = (self.search_query(cx), self.search_options());
        let Some(&(i, at)) = self.search_items(&q).get(row) else { return };
        let e = &self.entries[i];
        let id = e.id.clone();
        // Found in the body: open at that hit, selected (#64) — a further hit's
        // own (#467), else the first. A title hit opens where the document was
        // left, as before.
        let (q, _) = fdl_core::tags::split_query(&q);
        let at = at.or_else(|| body_hit(e, &q, o).then_some(0));
        let anchor = at.and_then(|at| hit_anchor(&e.body, at, &q, o));
        self.close_search(window, cx);
        self.open(&id, window, cx);
        if let Some(ed) = &self.editor {
            if let Some((term, line, nth)) = anchor && self.current.as_deref() == Some(id.as_str()) {
                ed.update(cx, |e, cx| e.reveal_body_hit(&term, Some((&line, nth)), window, cx));
            }
            { let f = ed.read(cx).focus.clone(); window.focus(&f, cx); }
        }
    }

    pub(crate) fn move_search_sel(&mut self, delta: isize, cx: &mut Context<Self>) {
        let suggestions = self.search_tag_picks(cx);
        let n = suggestions.as_ref().map_or_else(|| self.search_items(&self.search_query(cx)).len(), |(_, r)| r.len());
        if n == 0 { self.search_sel = None; return; }
        let next = match self.search_sel {
            Some(i) => (i as isize + delta).rem_euclid(n as isize) as usize,
            None if delta > 0 => 0,
            None => n - 1,
        };
        self.search_sel = Some(next);
        let title = usize::from(self.search_query(cx).is_empty());
        if suggestions.is_none() { self.search_scroll.scroll_to_item(next + title); }
        cx.notify();
    }

    /// Title hits first, then body hits; with no query, 最近浏览.
    pub fn search_results(&self, cx: &App) -> Vec<&Entry> {
        self.search_rows(&self.search_query(cx)).into_iter().map(|i| &self.entries[i]).collect()
    }

    /// The query: trimmed, and lowercased unless 区分大小写.
    fn search_query(&self, cx: &App) -> String {
        if self.search_cache.borrow().options.case { self.search.read(cx).text.trim().to_string() } else { self.query(cx) }
    }

    fn search_options(&self) -> SearchOptions {
        self.search_cache.borrow().options
    }

    /// Flip one toggle; the list starts over at its first hit.
    fn toggle_search_option(&mut self, flip: fn(&mut SearchOptions), window: &mut Window, cx: &mut Context<Self>) {
        flip(&mut self.search_cache.borrow_mut().options);
        self.search_sel = self.default_search_sel(cx);
        self.search_scroll.set_offset(point(px(0.), px(0.)));
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }

    /// [`Self::search_results`] as indices into `entries`.
    fn search_rows(&self, q: &str) -> Vec<usize> {
        // A file in two nested top-level folders is one row: the active one's (workspaces.md 2.6).
        let twins = self.store.twins(&self.entries, &self.store.active_top().unwrap_or_default());
        if q.is_empty() {
            // An attachment opened in its own window belongs to its page, not to 最近浏览.
            let mut recent: Vec<usize> = (0..self.entries.len()).filter(|&i| self.entries[i].note.is_none() && !self.entries[i].meta.attachment() && !twins[i]).collect();
            recent.sort_by_key(|&i| std::cmp::Reverse(self.entries[i].meta.opened.max(self.entries[i].meta.modified)));
            recent.truncate(RECENT);
            return recent;
        }
        self.search_cache.borrow_mut().rows(&self.entries, q, twins, self.entries.generation()).rows.clone()
    }

    /// What the list shows for `q`, a row per item: each result's entry, and
    /// for a hit its further hits in the body (#467).
    fn search_items(&self, q: &str) -> Vec<(usize, Option<usize>)> {
        if q.is_empty() { return self.search_rows(q).into_iter().map(|i| (i, None)).collect() }
        let twins = self.store.twins(&self.entries, &self.store.active_top().unwrap_or_default());
        self.search_cache.borrow_mut().rows(&self.entries, q, twins, self.entries.generation()).items.clone()
    }

    /// Each hit row's height for `q` (not empty): the summary's line count
    /// decides it, so only rows near the view need building.
    fn search_heights(&self, q: &str, info_w: f32, window: &Window) -> Vec<f32> {
        let twins = self.store.twins(&self.entries, &self.store.active_top().unwrap_or_default());
        let width_key = info_w.round() as u32;
        let mut cache = self.search_cache.borrow_mut();
        let cache = &mut *cache;
        if let Some((font, w, h)) = &cache.rows(&self.entries, q, twins, self.entries.generation()).heights && *font == theme::ui_family() && *w == width_key {
            return h.clone();
        }
        let (keywords, _) = fdl_core::tags::split_query(q);
        let q = keywords.as_str();
        let SearchCache { docs, hits, ascii, options, .. } = cache;
        let o = *options;
        let hits = hits.as_mut().unwrap();
        let style = summary_style(window);
        let mut heights = Vec::with_capacity(hits.items.len());
        for &(i, at) in &hits.items {
            let d = &docs[i];
            if at.is_some() { heights.push(MORE_H); continue }
            if q.is_empty() { heights.push(ROW_H); continue }
            heights.push(match snippet_text(&d.body, d.body_l(), q, o) {
                None => ROW_H,
                // Clearly wider than a line: two lines, cut by `summary_text` if longer.
                Some(text) if min_width(ascii, &text, &style, window) > info_w + 12. => ROW_H + 40.,
                // Else shaped as `summary_text` and the row will.
                Some(text) if summary_lines(&text, &style, &[], info_w, window) > 2 => ROW_H + 40.,
                Some(text) => {
                    let hits = find_all(&text, q, o);
                    ROW_H + 20. * summary_lines(&text, &style, &hits, info_w, window) as f32
                }
            });
        }
        hits.heights = Some((theme::ui_family(), width_key, heights.clone()));
        heights
    }

    /// Result `ix`, the entry at `i`.
    fn search_row(&self, i: usize, ix: usize, q: &str, info_w: f32, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let e = &self.entries[i];
        let o = self.search_options();
        let (keywords, _) = fdl_core::tags::split_query(q);
        let q = keywords.as_str();
        let summary = match self.search_cache.borrow().docs.get(i) {
            Some(d) if d.holds(e) && !o.title_only => snippet_folded(&d.body, d.body_l(), q, o),
            _ => snippet(&e.body, q, o),
        };
        let path = self.search_path(e);
        // Result indices match keyboard selection.
        let row = ix;
        let selected = self.search_sel == Some(row);
        div()
            .id(("search-hit", ix))
            .relative()
            .flex_none()
            .pt(px(8.))
            .pr(px(ROW_PAD_R))
            .pb(px(8.))
            .pl(px(ROW_PAD_L))
            .flex()
            .items_center()
            .rounded(px(ROW_RADIUS))
            .cursor_default()
            .when(selected, |d| d.bg(crate::design::color::accent()))
            .when(selected, |d| d.child(div().absolute().left(px(3.)).top(px(8.)).bottom(px(8.)).w(px(2.5)).rounded_full().bg(crate::design::color::primary())))
            .on_hover(cx.listener(move |w, hovered: &bool, _, cx| {
                if *hovered && w.search_sel != Some(row) {
                    w.search_sel = Some(row);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |w, _, window, cx| w.pick_search(row, window, cx)))
            .child(entry_icon(e))
            .child(result_info(e, Some(path.as_str()), q, o, summary, info_w, window))
    }

    /// Item `ix`, a further hit of the entry at `i`, at `at` in its body (#467):
    /// its line, under the result's text column, opening the page at it.
    fn search_more_row(&self, i: usize, at: usize, ix: usize, q: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let (keywords, _) = fdl_core::tags::split_query(q);
        let q = keywords.as_str();
        let (text, hits) = hit_line(&self.entries[i].body, at, q, self.search_options());
        let selected = self.search_sel == Some(ix);
        div()
            .id(("search-more", ix))
            .relative()
            .flex_none()
            .h(px(MORE_H))
            .pr(px(ROW_PAD_R))
            // Under the summary: row padding 12 + icon 24 + 10.
            .pl(px(ROW_PAD_L + ICON_SLOT_W))
            .flex()
            .items_center()
            .rounded(px(ROW_RADIUS))
            .cursor_default()
            .when(selected, |d| d.bg(crate::design::color::accent()))
            .when(selected, |d| d.child(div().absolute().left(px(3.)).top(px(5.)).bottom(px(5.)).w(px(2.5)).rounded_full().bg(crate::design::color::primary())))
            .on_hover(cx.listener(move |w, hovered: &bool, _, cx| {
                if *hovered && w.search_sel != Some(ix) {
                    w.search_sel = Some(ix);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |w, _, window, cx| w.pick_search(ix, window, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(Theme::text_caption())
                    .child(ui_text(text).hits(hits, Theme::link())),
            )
    }

    pub(crate) fn render_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.search_open {
            return None;
        }
        if theme::compact(f32::from(window.viewport_size().width)) { return Some(self.render_search_page(window, cx)); }
        let q = self.search_query(cx);
        let o = self.search_options();
        let has_text = !self.search.read(cx).text.is_empty();
        let tag_menu = self.search_tag_menu(cx);
        let results = if tag_menu.is_some() { vec![] } else { self.search_items(&q) };
        let doc_count = results.iter().filter(|(_, at)| at.is_none()).count();
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let dialog_w = 540f32.min(vw - 32.).max(320.);
        let scroll_room = self.folder_page.search_scrollbar.room(LIST_PAD_X);
        let info_w = info_width(dialog_w, scroll_room);
        let dialog_h = 630f32.min(vh - 120.).max(240.);

        let input = div()
            .flex_none()
            .h(px(46.))
            .pl(px(12.))
            .pr(px(8.))
            .flex()
            .items_center()
            .child(
                // The glyph's ink fills 14.6 of the 16px box; Lucide's fills 20/24.
                div()
                    .relative()
                    .flex_none()
                    .size(px(16.))
                    .ml(px(4.))
                    .mr(px(10.))
                    .child(icon("search", 17.5, Theme::icon_muted()).absolute().top(px(-0.75)).left(px(-0.75))),
            )
            .child(div().flex_1().min_w_0().pl(px(2.)).flex().child(self.search.clone()))
            .when(has_text, |d| {
                d.child(Button::ghost("search-clear").icon("search-clear").sized(ButtonSize::Xs).ml(px(8.)).on_click(cx.listener(
                    |w, _, window, cx| {
                        w.search.update(cx, |s, cx| s.set_text("", cx));
                        window.focus(&w.search.focus_handle(cx), cx);
                        w.search_sel = w.default_search_sel(cx);
                        w.search_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    },
                )))
            })
            // Aa / ab / T: 区分大小写, 全词匹配, 只搜标题 — styled as 文档内查找's `.*`.
            .child(div().flex_none().ml(px(8.)).flex().items_center().gap(px(2.))
                .child(option_toggle("search-case", "Aa", false, o.case, crate::settings::tr("区分大小写", "Match case"))
                    .on_click(cx.listener(|w, _, window, cx| w.toggle_search_option(|o| o.case = !o.case, window, cx))))
                .child(option_toggle("search-word", "ab", true, o.word, crate::settings::tr("全词匹配", "Match whole word"))
                    .on_click(cx.listener(|w, _, window, cx| w.toggle_search_option(|o| o.word = !o.word, window, cx))))
                .child(option_toggle("search-title", "T", false, o.title_only, crate::settings::tr("只搜标题", "Titles only"))
                    .on_click(cx.listener(|w, _, window, cx| w.toggle_search_option(|o| o.title_only = !o.title_only, window, cx)))));

        let mut list = div()
            .id("search-results")
            .flex_1()
            .min_h_0()
            .pt(px(4.))
            .px(px(LIST_PAD_X))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.search_scroll);
        // the rows keep 6 from the side: while the list scrolls, the scrollbar's lane beside them
        list = self.folder_page.search_scrollbar.make_room(list, LIST_PAD_X);
        if q.is_empty() && !results.is_empty() {
            list = list.child(
                div()
                    .flex_none()
                    .h(px(36.))
                    .pt(px(2.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(Theme::text_caption())
                    .child(crate::settings::tr("最近浏览", "Recently viewed")),
            );
        }
        if tag_menu.is_none() && results.is_empty() {
            let has_filters = o.case || o.word || o.title_only;
            let empty_title: SharedString = if q.is_empty() {
                crate::settings::text("暂无文档").into()
            } else {
                crate::settings::tr("无匹配结果", "No matching results").into()
            };
            list = list.child(
                div()
                    .flex_1()
                    .min_h(px(180.))
                    .px(px(24.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(icon("search", 22., crate::design::color::muted_foreground()))
                    .child(div().text_size(px(14.)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).text_color(crate::design::color::foreground()).child(empty_title))
                    .when(!q.is_empty(), |d| d.child(
                        div().max_w(px(360.)).text_center().text_size(px(12.)).line_height(px(18.)).text_color(crate::design::color::muted_foreground())
                            .child(crate::settings::text("没有找到匹配的结果，尝试其他关键词进行搜索")),
                    ))
                    .when(!q.is_empty() && has_filters, |d| d.child(
                        Button::outline("search-reset-opts").sized(ButtonSize::Xs).mt(px(4.))
                            .label(crate::settings::tr("重置筛选条件", "Reset filters"))
                            .on_click(cx.listener(|w, _, window, cx| {
                                w.search_cache.borrow_mut().options = SearchOptions::default();
                                w.search_sel = w.default_search_sel(cx);
                                w.search_scroll.set_offset(point(px(0.), px(0.)));
                                window.focus(&w.search.focus_handle(cx), cx);
                                cx.notify();
                            })),
                    )),
            );
        }
        if q.is_empty() {
            for (ix, &(i, _)) in results.iter().enumerate() {
                list = list.child(self.search_row(i, ix, &q, info_w, window, cx).into_any_element());
            }
        } else if !results.is_empty() {
            // Hits can number thousands: rows away from the view and the
            // selection (which a keyboard move scrolls to this frame) are
            // spacers of the row's height, so the scrollbar and scroll
            // positions stay the same.
            let heights = self.search_heights(&q, info_w, window);
            let view = dialog_h - 46. - 1. - 36.;
            let top = -f32::from(self.search_scroll.offset().y);
            let (mut y, mut sel) = (4., None);
            if let Some(s) = self.search_sel.filter(|&s| s < heights.len()) {
                let (y0, y1) = (4. + heights[..s].iter().sum::<f32>(), 4. + heights[..=s].iter().sum::<f32>());
                // Off screen, it is scrolled to the top or bottom edge.
                if y0 < top || y1 > top + view { sel = Some((y0 - view, y1 + view)) }
            }
            for (ix, (&(i, at), &h)) in results.iter().zip(&heights).enumerate() {
                let near = |(a, b): (f32, f32)| y + h > a && y < b;
                list = if near((top - 100., top + view + 100.)) || sel.is_some_and(near) {
                    match at {
                        Some(at) => list.child(self.search_more_row(i, at, ix, &q, cx).into_any_element()),
                        None => list.child(self.search_row(i, ix, &q, info_w, window, cx).into_any_element()),
                    }
                } else {
                    list.child(div().flex_none().h(px(h)).into_any_element())
                };
                y += h;
            }
        }

        let has_nav = tag_menu.is_some() || !results.is_empty();
        let esc_hint = format!("Esc {}", crate::settings::tr("关闭", "Close"));
        let nav_hint = if has_nav {
            format!("{} · {esc_hint}", crate::settings::tr("支持 ↑↓ 键选择、Enter 键打开", "Use ↑↓ to select, Enter to open"))
        } else {
            esc_hint
        };
        let count_hint = (!q.is_empty() && tag_menu.is_none())
            .then(|| crate::localized_count!(doc_count, "{} 项", "{} item", "{} items", doc_count));
        let footer = div()
            .flex_none()
            .h(px(36.))
            .px(px(14.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            // GPUI clips children to the dialog's rect, not its rounded corners.
            .rounded_b(px(crate::design::geo().dialog_r))
            .border_t_1()
            .border_color(Theme::line_divider())
            .bg(Theme::bg_overlay())
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(Theme::text_caption())
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(ui_text(nav_hint)))
            .when_some(count_hint, |d, c| d.child(div().flex_none().whitespace_nowrap().child(c)));

        // The dialog's shell only: the input row, list and footer run edge to edge.
        let modal = Dialog::new("search-dialog")
            .w(px(dialog_w))
            .h(px(dialog_h))
            .p_0()
            .gap_0()
            .on_mouse_down(MouseButton::Left, cx.listener(|w, _, window, cx| {
                cx.stop_propagation();
                window.focus(&w.search.focus_handle(cx), cx);
            }))
            .child(input)
            .child(Separator::new())
            .children(tag_menu)
            // The thumb sits in the list's right padding (`make_room`), over no row.
            .child(div().flex_1().min_h_0().relative().flex().flex_col().child(list).child(self.folder_page.search_scrollbar.render(&self.search_scroll)))
            .child(footer);

        Some(
            deferred(
                scrim()
                    .id("search-mask")
                    .on_mouse_down(MouseButton::Left, cx.listener(|w, _, window, cx| w.close_search(window, cx)))
                    .child(modal),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

impl Workspace {
    /// A phone's search (`theme::compact`), as iOS searches: a page over the
    /// whole window, the field at the top with 取消 beside it, and the results
    /// below, each its title and one line (the hit in the text, or when it
    /// was modified). No keyboard hints, no selection: a row is tapped.
    fn render_search_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let size = window.viewport_size();
        let insets = window.insets();
        let (vw, vh) = (f32::from(size.width), f32::from(size.height));
        let (top, bottom, keyboard) = (f32::from(insets.safe_area.top), f32::from(insets.safe_area.bottom), f32::from(insets.ime.bottom));
        let (q, o) = (self.search_query(cx), self.search_options());
        let has_text = !self.search.read(cx).text.is_empty();
        // Thousands of hits read no better on a phone; the first ones are what is looked at.
        let tag_menu = self.search_tag_menu(cx);
        let results: Vec<usize> = if tag_menu.is_some() { vec![] } else { self.search_rows(&q).into_iter().take(PHONE_ROWS).collect() };
        let field = div()
            .flex_1().min_w_0().h(px(36.)).px(px(10.)).flex().items_center().gap(px(6.))
            .rounded(px(10.)).bg(crate::design::color::muted())
            .child(icon("search", 16., Theme::text_caption()).flex_none())
            .child(div().flex_1().min_w_0().flex().child(self.search.clone()))
            .when(has_text, |d| d.child(Button::ghost("search-clear").icon("search-clear").sized(ButtonSize::Xs).on_click(cx.listener(|w, _, window, cx| {
                w.search.update(cx, |s, cx| s.set_text("", cx));
                window.focus(&w.search.focus_handle(cx), cx);
                w.search_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }))));
        let cancel = div().id("search-cancel").flex_none().h(px(36.)).pl(px(12.)).flex().items_center().cursor_pointer()
            .text_size(px(16.)).text_color(crate::design::color::foreground()).child(crate::settings::text("取消"))
            .on_click(cx.listener(|w, _, window, cx| w.close_search(window, cx)));
        let mut list = div().id("search-results").flex_1().min_h_0().flex().flex_col().overflow_y_scroll().track_scroll(&self.search_scroll).pb(px(if keyboard > 0. { 8. } else { bottom }));
        if q.is_empty() && !results.is_empty() {
            list = list.child(div().flex_none().px(px(16.)).pt(px(12.)).pb(px(4.)).text_size(px(13.)).text_color(Theme::text_caption()).child(crate::settings::tr("最近浏览", "Recently viewed")));
        }
        if tag_menu.is_none() && results.is_empty() && !q.is_empty() {
            list = list.child(div().flex_none().px(px(16.)).pt(px(16.)).text_size(px(14.)).line_height(px(20.)).text_color(Theme::text_caption()).child(crate::settings::text("没有找到匹配的结果，尝试其他关键词进行搜索")));
        }
        let (keywords, _) = fdl_core::tags::split_query(&q);
        let q = keywords;
        for (ix, &i) in results.iter().enumerate() {
            let e = &self.entries[i];
            let title = display_title(&e.title);
            let title_hit = find_ci(&title, &q);
            let line = (!q.is_empty()).then(|| snippet(&e.body, &q, o)).flatten().map(|(t, _)| t)
                .unwrap_or_else(|| crate::localized_format!("我在 {}修改过", "Modified {}", format_visit(e.meta.modified)));
            list = list.child(div().id(("search-hit", ix)).flex_none().h(px(PHONE_ROW_H)).pl(px(16.)).flex().items_center().gap(px(12.)).cursor_pointer()
                .on_click(cx.listener(move |w, _, window, cx| w.pick_search(ix, window, cx)))
                .child(entry_icon(e))
                .child(div().flex_1().min_w_0().h_full().pr(px(16.)).flex().flex_col().justify_center().border_b_1().border_color(Theme::line_divider())
                    .child(div().text_size(px(16.)).line_height(px(22.)).text_color(Theme::text()).overflow_hidden().whitespace_nowrap().text_ellipsis()
                        .child(ui_text(title).hits(title_hit.into_iter().collect(), Theme::link())))
                    .child(div().text_size(px(13.)).line_height(px(18.)).text_color(Theme::text_caption()).overflow_hidden().whitespace_nowrap().text_ellipsis()
                        .child(ui_text(line)))));
        }
        // To the window's bottom edge, behind the keyboard too (its round corners show the page).
        let page = div().id("search-page").w(px(vw)).h(px(vh)).pt(px(top)).pb(px(keyboard)).flex().flex_col().bg(Theme::bg_body())
            .font_family(theme::ui_family())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().flex_none().px(px(16.)).py(px(8.)).flex().items_center().child(field).child(cancel))
            .children(tag_menu)
            .child(list);
        deferred(anchored().position(point(px(0.), px(0.))).child(page)).with_priority(3).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{ICON_SLOT_W, LIST_PAD_X, ROW_CHROME_W, ROW_PAD_L, ROW_PAD_R, SearchCache, SearchOptions, body_hit, find_all, hit_anchor, hit_line, info_width, more_hits, snippet};
    use crate::store::Entry;

    #[test]
    fn info_width_matches_row_chrome_and_scrollbar() {
        assert_eq!(ROW_CHROME_W, 2. * LIST_PAD_X + ROW_PAD_L + ICON_SLOT_W + ROW_PAD_R);
        assert_eq!(ROW_CHROME_W, 68.);
        assert_eq!(info_width(540., 0.), 472.);
        assert_eq!(info_width(540., 8.), 464.);
        assert_eq!(info_width(320., 8.), 244.);
    }

    fn entry(id: &str, title: &str, body: &str) -> Entry {
        Entry { id: id.into(), meta: Default::default(), title: title.into(), icon: None, body: body.into(), reminders: vec![], tasks: vec![], links: vec![], tags: vec![], note: None, top: String::new() }
    }

    /// The pre-#332 ranking: lowercase each title, then each body.
    fn reference(entries: &[Entry], q: &str) -> Vec<usize> {
        let mut hits: Vec<(u8, usize)> = entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                if e.title.to_lowercase().contains(q) { Some((0, i)) } else if e.body.to_lowercase().contains(q) { Some((1, i)) } else { None }
            })
            .collect();
        hits.sort_by_key(|(rank, _)| *rank);
        hits.into_iter().map(|(_, i)| i).collect()
    }

    #[test]
    fn chinese_titles_are_found_by_pinyin() {
        let entries = vec![entry("a", "读书笔记", ""), entry("b", "Notes", "dsbj"), entry("c", "笔记 2026", "")];
        let mut cache = SearchCache::default();
        let rows = |cache: &mut SearchCache, q: &str| cache.rows(&entries, q, vec![false; 3], 0).rows.clone();
        assert_eq!(rows(&mut cache, "dsbj"), [0, 1]);
        assert_eq!(rows(&mut cache, "biji"), [0, 2]);
        assert_eq!(rows(&mut cache, "bj 2026"), [2]);
        // one letter: as written only
        assert_eq!(rows(&mut cache, "d"), [1]);
    }

    #[test]
    fn hits_rank_titles_first_in_list_order() {
        let entries = vec![
            entry("a", "Notes", "the Apple pie"),
            entry("b", "APPLE harvest", ""),
            entry("c", "Ärger", "ÄPFEL und apple"),
            entry("d", "plain", "nothing"),
            entry("e", "Apple again", "apple"),
            entry("f", "苹果", "Apple 苹果"),
        ];
        let mut cache = SearchCache::default();
        for q in ["apple", "äp", "ä", "苹果", "e", "zzz"] {
            assert_eq!(cache.rows(&entries, q, vec![false; entries.len()], 0).rows, reference(&entries, q), "{q}");
        }
        assert_eq!(cache.rows(&entries, "apple", vec![false; entries.len()], 0).rows, [1, 4, 0, 2, 5]);
        // A twin through a nested top-level folder is left out, and found again once it is not one.
        let twins = vec![false, false, false, false, true, false];
        assert_eq!(cache.rows(&entries, "apple", twins, 0).rows, [1, 0, 2, 5]);
        assert_eq!(cache.rows(&entries, "apple", vec![false; entries.len()], 0).rows, [1, 4, 0, 2, 5]);
    }

    #[test]
    fn hits_follow_library_changes() {
        let mut entries = vec![entry("a", "One", "alpha"), entry("b", "Two", "beta")];
        let mut cache = SearchCache::default();
        assert_eq!(cache.rows(&entries, "beta", vec![false; entries.len()], 0).rows, [1]);
        cache.rows(&entries, "beta", vec![false; entries.len()], 0).heights = Some(("", 474, vec![58.]));
        let generation = cache.generation;
        // The same text in new allocations (a fresh `Store::list`) keeps the hits.
        let fresh: Vec<Entry> = entries.iter().map(|e| entry(&e.id, &e.title, e.body.as_ref())).collect();
        assert!(cache.rows(&fresh, "beta", vec![false; fresh.len()], 0).heights.is_some());
        assert_eq!(cache.generation, generation);
        // An edited body, a renamed title, an added and a removed document each drop them.
        entries[0].body = "alpha beta".into();
        assert_eq!(cache.rows(&entries, "beta", vec![false; entries.len()], 0).rows, [0, 1]);
        assert!(cache.rows(&entries, "beta", vec![false; entries.len()], 0).heights.is_none());
        entries[1].title = "Beta".into();
        assert_eq!(cache.rows(&entries, "beta", vec![false; entries.len()], 0).rows, [1, 0]);
        entries.insert(0, entry("c", "Gamma", "BETA"));
        assert_eq!(cache.rows(&entries, "beta", vec![false; entries.len()], 0).rows, [2, 0, 1]);
        entries.remove(2);
        assert_eq!(cache.rows(&entries, "beta", vec![false; entries.len()], 0).rows, [0, 1]);
        assert_eq!(cache.rows(&entries, "gamma", vec![false; entries.len()], 0).rows, [0]);
        // Reordered (sorted by modification) entries map to their new places.
        entries.reverse();
        assert_eq!(cache.rows(&entries, "gamma", vec![false; entries.len()], 0).rows, [1]);
        assert_eq!(cache.rows(&[], "gamma", vec![], 0).rows, Vec::<usize>::new());
    }

    #[test]
    fn body_hits_open_at_the_hit() {
        // `rows` puts a document whose title holds the query with the title hits.
        assert!(!body_hit(&entry("a", "APPLE harvest", "apple"), "apple", SearchOptions::default()));
        assert!(body_hit(&entry("b", "Notes", "the Apple pie"), "apple", SearchOptions::default()));
        assert!(!body_hit(&entry("c", "Notes", "x"), "", SearchOptions::default()));
    }

    #[test]
    fn snippet_context() {
        let d = SearchOptions::default();
        let (s, r) = snippet("first line\nsome long prefix text before the Needle here\nnext", "needle", d).unwrap();
        assert_eq!(&s[r[0].clone()], "Needle");
        assert!(s.starts_with('…'));
        assert!(s.ends_with("\u{a0}\u{a0}\u{a0}next"));
        let (s, r) = snippet("中文内容测试内容", "内容", d).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(&s[r[1].clone()], "内容");
        assert!(snippet("abc", "x", d).is_none());
    }

    const CASE: SearchOptions = SearchOptions { case: true, word: false, title_only: false };
    const WORD: SearchOptions = SearchOptions { case: false, word: true, title_only: false };
    const TITLE: SearchOptions = SearchOptions { case: false, word: false, title_only: true };

    #[test]
    fn match_case_and_whole_word() {
        let all = |hay: &str, q: &str, o| find_all(hay, q, o).into_iter().map(|r| hay[r].to_string()).collect::<Vec<_>>();
        assert_eq!(all("Apple apple APPLE", "apple", SearchOptions::default()), ["Apple", "apple", "APPLE"]);
        assert_eq!(all("Apple apple APPLE", "Apple", CASE), ["Apple"]);
        // Whole words: not inside pineapple / apples / apple_pie; punctuation and CJK end a word.
        assert_eq!(all("pineapple apples apple_pie (apple) 吃apple了 Apple.", "apple", WORD), ["apple", "apple", "Apple"]);
        let both = SearchOptions { case: true, word: true, title_only: false };
        assert_eq!(all("Apple apple Apples", "Apple", both), ["Apple"]);
        // A query ending in punctuation only needs the word side bounded.
        assert_eq!(all("a.b a.bc xa.b", "a.b", WORD), ["a.b"]);
        // CJK has no word breaks: a CJK query still matches inside CJK text.
        assert_eq!(all("中文内容测试内容", "内容", WORD), ["内容", "内容"]);
        // Folding that changes the byte length (İ) keeps offsets on `hay`.
        assert_eq!(all("İstanbul istanbul", "istanbul", WORD).len(), 1);
    }

    #[test]
    fn tag_filters_include_descendants_and_invalidate_property_only_changes() {
        let mut cache = SearchCache::default();
        let mut entries = vec![entry("one", "预算", "notes"), entry("two", "预算", "#工作")];
        entries[0].tags.push(fdl_core::tags::DocTag { key: "工作/q4".into(), shown: "工作/q4".into(), count: 1, excerpt: None });
        assert_eq!(cache.rows(&entries, "#工作 预算", vec![false; 2], 1).rows, [0]);
        entries[0].tags.clear();
        assert!(cache.rows(&entries, "#工作 预算", vec![false; 2], 2).rows.is_empty());
    }

    #[test]
    fn options_filter_and_rank_hits() {
        let entries = vec![
            entry("a", "Rust notes", "trust the borrow checker"),
            entry("b", "Plans", "learn rust this year"),
            entry("c", "rusty tools", "RUST"),
            entry("d", "Other", "Rust"),
        ];
        let mut cache = SearchCache::default();
        assert_eq!(cache.rows(&entries, "rust", vec![false; entries.len()], 0).rows, [0, 2, 1, 3]);
        cache.options = WORD;
        assert_eq!(cache.rows(&entries, "rust", vec![false; entries.len()], 0).rows, [0, 1, 2, 3]);
        cache.options = CASE;
        assert_eq!(cache.rows(&entries, "Rust", vec![false; entries.len()], 0).rows, [0, 3]);
        assert_eq!(cache.rows(&entries, "rust", vec![false; entries.len()], 0).rows, [2, 0, 1]);
        cache.options = TITLE;
        assert_eq!(cache.rows(&entries, "rust", vec![false; entries.len()], 0).rows, [0, 2]);
        assert!(snippet("learn rust", "rust", TITLE).is_none());
        cache.options = SearchOptions { case: true, word: true, title_only: true };
        assert_eq!(cache.rows(&entries, "Rust", vec![false; entries.len()], 0).rows, [0]);
        // Switching back gives the plain hits again, not a stale cache.
        cache.options = SearchOptions::default();
        assert_eq!(cache.rows(&entries, "rust", vec![false; entries.len()], 0).rows, [0, 2, 1, 3]);
    }

    /// Words set apart are each to be found, in the title or the body, not
    /// side by side; CJK written without spaces is still one term (#467).
    #[test]
    fn every_term_is_found_somewhere() {
        let entries = vec![
            entry("a", "Rust notes", "the borrow checker"),
            entry("b", "Plans", "learn rust, then write notes"),
            entry("c", "rust", "nothing else"),
            entry("d", "笔记", "搜索功能的说明"),
            entry("e", "Notes and Rust", ""),
        ];
        let mut cache = SearchCache::default();
        let rows = |cache: &mut SearchCache, q: &str| cache.rows(&entries, q, vec![false; entries.len()], 0).rows.clone();
        // Both in the title ranks first; one in the title and one in the body still counts.
        assert_eq!(rows(&mut cache, "rust notes"), [0, 4, 1]);
        assert_eq!(rows(&mut cache, "notes  rust notes"), [0, 4, 1]);
        assert_eq!(rows(&mut cache, "rust borrow"), [0]);
        assert_eq!(rows(&mut cache, "rust missing"), Vec::<usize>::new());
        assert_eq!(rows(&mut cache, "搜索功能"), [3]);
        assert_eq!(rows(&mut cache, "笔记 说明"), [3]);
        assert!(body_hit(&entries[0], "rust borrow", SearchOptions::default()));
        assert!(!body_hit(&entries[4], "rust notes", SearchOptions::default()));
        cache.options = TITLE;
        assert_eq!(rows(&mut cache, "rust notes"), [0, 4]);
        // Every term is lit in a summary, the first found leading it.
        let (s, r) = snippet("x\nlearn rust, then write notes", "notes rust", SearchOptions::default()).unwrap();
        assert_eq!(r.iter().map(|r| &s[r.clone()]).collect::<Vec<_>>(), ["rust", "notes"]);
    }

    /// A result lists the hits on later lines, up to three, each line once,
    /// and each opens at its own place (#467).
    #[test]
    fn further_hits_are_listed_and_found_again() {
        let d = SearchOptions::default();
        let body = "an apple here, apple there\nno fruit\nApple pie\npear\nbig apple\napple\napple again";
        let more = more_hits(body, &body.to_lowercase(), "apple", d);
        assert_eq!(more.iter().map(|&at| &body[at..at + 5]).collect::<Vec<_>>(), ["Apple", "apple", "apple"]);
        let (text, hits) = hit_line(body, more[1], "apple", d);
        assert_eq!((text.as_str(), hits.len(), hits[0].clone()), ("big apple", 1, 4..9));
        let long = format!("{}apple", "字".repeat(30));
        let (text, hits) = hit_line(&long, long.find("apple").unwrap(), "apple", d);
        assert!(text.starts_with('…') && text.chars().count() == 22 && hits.len() == 1);
        assert!(more_hits("apple apple", "apple apple", "apple", d).is_empty());
        // Two terms: the next line with either.
        assert_eq!(more_hits("rust\nnone\nnotes", "rust\nnone\nnotes", "notes rust", d), [10]);
        // A hit's place: its line, and the hits before it on lines reading the same.
        let body = "Apple pie\nan apple, apple\nAPPLE PIE\nan apple, apple";
        assert_eq!(hit_anchor(body, 0, "apple", d), Some(("apple".into(), "Apple pie".into(), 0)));
        assert_eq!(hit_anchor(body, 20, "apple", d), Some(("apple".into(), "an apple, apple".into(), 1)));
        assert_eq!(hit_anchor(body, 26, "pie", d), Some(("pie".into(), "APPLE PIE".into(), 0)));
        assert_eq!(hit_anchor(body, 46, "apple", d), Some(("apple".into(), "an apple, apple".into(), 3)));
    }
}

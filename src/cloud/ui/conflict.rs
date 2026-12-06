//! The conflict bar (cloud-sync.md §0.1, §6.5): where both computers changed the same blocks, the
//! page keeps this computer's and a bar sits over them — 这一段在 <设备> 上也改过 — with 保留这台
//! 设备的 / 用 <设备> 的 / 都保留, and a fold showing the other side. Nothing is lost by leaving it:
//! the bar stays until a pick. The pick goes to [`Cloud::resolve`], which applies it to the file
//! and drops the record; the page then reloads from the file like any outside change.
//! The other way round, where this computer's blocks were the ones replaced: 这里换成了 <设备> 的修改,
//! with 知道了 / 恢复我的 / 都保留 and a fold showing this computer's.

use super::*;
use crate::cloud::Keep;
use crate::design::{Button, ButtonSize, R, StatusDot, color, geo};
use fdl_core::merge_file::{self, Kind};
use fdl_core::model::{Block, BlockId, Document};
use fdl_core::remote::cloud::conflict::Conflict;
use gpui::prelude::FluentBuilder;

/// Where a bar goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// The whole file (not a document, or no common base): over the title.
    Whole,
    /// The title, icon or cover: over the title.
    Head,
    /// `len` blocks from `start` among the children of the block at `parent` (empty: the
    /// document's own), `ours` the DocxXML they had, to find them again after edits.
    Blocks { parent: Vec<usize>, start: usize, len: usize, ours: String },
}

/// One bar: the record it settles, the other computer, where it goes, and the other side's words.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub record: PathBuf,
    pub device: String,
    pub place: Place,
    /// Their version there, as plain text (the fold).
    pub theirs: String,
    /// How many places the record names (a pick settles them all).
    pub places: usize,
    /// The other way round (§6.5): the page already has the other computer's blocks, and the
    /// fold shows this computer's, which lost.
    pub reverse: bool,
}

fn blocks_text(blocks: &[Block]) -> String {
    blocks.iter().map(fdl_core::block_ref::text_of).filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n")
}

fn fragment(blocks: &[Block]) -> String { fdl_core::docxml::serialize(&Document { title: Default::default(), icon: None, cover: None, blocks: blocks.to_vec() }) }

/// A document's bars from its records (oldest first): one per region, one for a whole file.
pub fn bars(records: &[(PathBuf, Conflict)]) -> Vec<Bar> {
    let mut out = vec![];
    for (file, c) in records {
        let blocks: Vec<_> = c.regions.iter().filter(|r| !r.head).collect();
        let places = c.regions.len().max(1);
        let bar = |place, theirs| Bar { record: file.clone(), device: c.theirs_device.clone(), place, theirs, places, reverse: c.reverse };
        if c.regions.is_empty() {
            let theirs = merge_file::parse_doc(&c.theirs, Kind::of_name(&c.path)).map(|d| blocks_text(&d.blocks)).unwrap_or_else(|| String::from_utf8_lossy(&c.theirs).into_owned());
            out.push(bar(Place::Whole, theirs));
            continue;
        }
        if c.regions.iter().any(|r| r.head) {
            let title = merge_file::parse_doc(&c.theirs, Kind::of_name(&c.path)).map(|d| d.title.text).unwrap_or_default();
            out.push(bar(Place::Head, title));
        }
        for r in blocks {
            let theirs = if r.theirs.is_empty() { String::new() } else { fdl_core::docxml::parse(&r.theirs).map(|d| blocks_text(&d.blocks)).unwrap_or_default() };
            out.push(bar(Place::Blocks { parent: r.parent.clone(), start: r.start, len: r.len, ours: r.ours.clone() }, theirs));
        }
    }
    out
}

/// Where a bar sits in `doc` now: over block `id`, or (`after`) under it when the region is empty
/// and comes last; None: over the title. Ours is looked for where it was, then the nearest run
/// equal to it (edits above moved it), as `conflict::apply` does.
pub fn locate(doc: &Document, place: &Place) -> Option<(BlockId, bool)> {
    let Place::Blocks { parent, start, len, ours } = place else { return None };
    let mut list = &doc.blocks;
    for &i in parent { list = &list.get(i)?.children }
    let at = if list.get(*start..start + len).is_some_and(|bs| fragment(bs) == *ours) { Some(*start) }
        else if *len == 0 { Some((*start).min(list.len())) }
        else { (0..=list.len().saturating_sub(*len)).filter(|&i| fragment(&list[i..i + len]) == *ours).min_by_key(|&i| i.abs_diff(*start)) }
        .unwrap_or((*start).min(list.len()));
    match list.get(at) {
        Some(b) => Some((b.id, false)),
        None => list.last().map(|b| (b.id, true)),
    }
}

/// The bar. `open`: the other side's words are shown; `can_edit`: the picks that change the page
/// are offered (not in 阅读模式 of a file that can't be written).
pub fn bar_el(id: impl Into<SharedString>, bar: &Bar, open: bool, can_edit: bool, pick: impl Fn(Keep, &mut Window, &mut App) + 'static, fold: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
    let id: SharedString = id.into();
    let g = geo();
    let dev = bar.device.clone();
    let d = dev.as_str();
    let text = if bar.reverse { match &bar.place {
        Place::Whole => crate::localized_format!("这个文件换成了 {} 的版本", "This file was changed to {}’s version", d),
        Place::Head => crate::localized_format!("标题、图标或封面换成了 {} 的修改", "The title, icon or cover was changed to {}’s edit", d),
        Place::Blocks { len: 0, .. } => crate::localized_format!("这里的内容在 {} 上删掉了", "What was here was removed on {}", d),
        Place::Blocks { .. } => crate::localized_format!("这里换成了 {} 的修改", "This part was changed to {}’s edit", d),
    } } else { match &bar.place {
        Place::Whole => crate::localized_format!("这个文件在 {} 上也改过", "This file was also changed on {}", d),
        Place::Head => crate::localized_format!("标题、图标或封面在 {} 上也改过", "The title, icon or cover was also changed on {}", d),
        Place::Blocks { len: 0, .. } => crate::localized_format!("这里删掉的内容在 {} 上改过", "What was removed here was changed on {}", d),
        Place::Blocks { .. } => crate::localized_format!("这一段在 {} 上也改过", "This part was also changed on {}", d),
    } };
    let more = (bar.places > 1).then(|| crate::localized_count!(bar.places, "选择会用于这篇文档的全部 {} 处", "Your choice applies to all {} place in this document", "Your choice applies to all {} places in this document", bar.places));
    let pick = std::rc::Rc::new(pick);
    let button = |n: &str, label: String, keep: Keep, primary: bool| {
        let pick = pick.clone();
        let b = if primary { Button::primary(SharedString::from(format!("{id}-{n}"))) } else { Button::outline(SharedString::from(format!("{id}-{n}"))) };
        b.sized(ButtonSize::Sm).label(label).on_click(move |_, window, cx| pick(keep, window, cx))
    };
    let removed = matches!(bar.place, Place::Blocks { len: 0, .. });
    let has_theirs = !bar.theirs.trim().is_empty();
    div().id(id.clone()).w_full().my(px(6.)).px(px(14.)).py(px(10.)).rounded(px(R - 2.)).bg(color::warning_soft()).flex().flex_col().gap(px(8.))
        .font_family(crate::theme::ui_family()).text_size(px(g.text)).line_height(px(g.text * 1.5)).text_color(color::foreground())
        // a press on the bar is the bar's, not the page's caret
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(div().flex().items_center().gap(px(8.))
            .child(StatusDot::new())
            .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).child(crate::ui::ui_para(text)))
            .when(has_theirs, |d| d.child(Button::ghost(SharedString::from(format!("{id}-fold"))).sized(ButtonSize::Xs).icon_end(if open { "chevron-down" } else { "chevron-right" })
                .label(if bar.reverse { tr("我的版本", "My version").to_string() } else { crate::localized_format!("{} 的版本", "{}’s version", dev) })
                .on_click(move |_, window, cx| fold(window, cx)))))
        .when_some(more, |d, m| d.child(div().text_size(px(g.text_xs)).line_height(px(16.)).text_color(color::muted_foreground()).child(m)))
        .when(open && has_theirs, |d| d.child(div().px(px(12.)).py(px(8.)).rounded(px(R - 4.)).bg(color::card()).text_color(color::muted_foreground()).whitespace_normal()
            .child(crate::ui::ui_para(bar.theirs.chars().take(2000).collect::<String>()))))
        .when(bar.reverse, |d| d.child(div().flex().flex_wrap().gap(px(8.))
            // the file already has theirs: Mine leaves it, Theirs brings this computer's back
            .child(button("mine", tr("知道了", "Got it").to_string(), Keep::Mine, false))
            .when(can_edit, |d| d
                .child(button("theirs", tr("恢复我的", "Restore mine").to_string(), Keep::Theirs, false))
                .when(!removed, |d| d.child(button("both", tr("都保留", "Keep both").to_string(), Keep::Both, false))))))
        .when(!bar.reverse, |d| d.child(div().flex().flex_wrap().gap(px(8.))
            .child(button("mine", if removed { tr("保持删除", "Keep it removed").to_string() } else { tr("保留这台设备的", "Keep this device’s").to_string() }, Keep::Mine, false))
            .when(can_edit, |d| d
                .child(button("theirs", if removed { crate::localized_format!("恢复 {} 的", "Restore {}’s", dev) } else { crate::localized_format!("用 {} 的", "Use {}’s", dev) }, Keep::Theirs, false))
                .when(!removed, |d| d.child(button("both", tr("都保留", "Keep both").to_string(), Keep::Both, false))))))
}

impl Workspace {
    /// Bring the open document's conflict bars up to date: when another document opens, or the
    /// folder's count of records changes.
    pub(crate) fn sync_conflicts(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.clone() else { self.conflicts_for = None; return };
        let Some(id) = self.current.clone() else { return };
        let key = self.store.top_of(&id);
        let count = key.as_deref().and_then(|k| Cloud::folder(k, cx)).map_or(0, |f| f.conflicts);
        let now = Some((id.clone(), count));
        if self.conflicts_for == now { return }
        self.conflicts_for = now;
        let bars = match (key, self.store.file_path(&id)) {
            (Some(key), Some(file)) if count > 0 => {
                let dir = self.store.top_keys_dirs().into_iter().find(|(k, _)| *k == key).map(|(_, d)| d);
                let rel = dir.and_then(|d| file.strip_prefix(&d).ok().map(|r| r.to_string_lossy().replace('\\', "/")));
                rel.map(|rel| bars(&Cloud::conflicts(&key, &rel))).unwrap_or_default()
            }
            _ => vec![],
        };
        ed.update(cx, |e, cx| e.set_cloud_bars(bars, cx));
    }

    /// A pick on a bar: what is typed is written first, then the runtime applies the pick to the file.
    pub(crate) fn resolve_conflict(&mut self, record: PathBuf, keep: Keep, cx: &mut Context<Self>) {
        if !self.flush(cx) { self.confirm = Some(crate::app::Confirm::SaveFailed); cx.notify(); return }
        Cloud::resolve(&record, keep, cx);
        self.conflicts_for = None;
        cx.notify();
    }
}

use std::{cell::RefCell, ops::Range, rc::Rc, time::Duration};
use gpui::*;
use fdl_core::{spell, tags};
use crate::{design::{self, MenuItem, Popover}, model::{BlockId, RichText}, tags_index::TagIndex};
use super::{core::{Pos, Selection, TITLE}, view::{Editor, EditorEvent}};

pub(super) struct TagPick {
    block: BlockId,
    trigger: usize,
    start: usize,
    pub selected: usize,
    local: Vec<(String, String)>,
    rows: Vec<(String, Option<usize>)>,
}

impl TagPick {
    fn composing(&self, marked: Option<&(BlockId, Range<usize>)>) -> bool {
        marked.is_some_and(|(block, range)| *block == self.block && range.start >= self.start)
    }

    fn query<'a>(&self, text: &'a str, sel: Selection) -> Option<&'a str> {
        if !sel.is_collapsed() || sel.head.block != self.block { return None }
        if !matches!(text.get(self.trigger..self.start), Some("#" | "＃"))
            || !tags::leading(text[..self.trigger].chars().next_back()) { return None }
        text.get(self.start..sel.head.offset).filter(|q| tags::query_valid(q))
    }
}

type Ranges = Rc<[Range<usize>]>;
#[derive(Default)]
pub(super) struct TagRanges(RefCell<(u64, rustc_hash::FxHashMap<BlockId, Ranges>)>);

impl Editor {
    pub(crate) fn set_tag_index(&mut self, index: Rc<TagIndex>, current: String, own: &[(String, String)]) {
        self.tag_index = index;
        self.tag_current = current;
        self.doc_tags = own.to_vec();
        self.sync_tag();
    }

    pub(super) fn tags_for(&self, id: BlockId, text: &RichText) -> Ranges {
        if id == TITLE { return Rc::default() }
        let mut cache = self.tag_ranges.0.borrow_mut();
        if cache.0 != self.core.generation { *cache = (self.core.generation, Default::default()); }
        cache.1.entry(id).or_insert_with(|| if self.core.is_code(id) { Rc::default() } else { tags::scan(text).into() }).clone()
    }

    pub(super) fn tag_at(&self, p: Point<Pixels>) -> Option<String> {
        for (id, layout) in self.cache.borrow().iter() {
            if !layout.bounds.contains(&p) { continue }
            let Some(t) = self.core.text_of(*id) else { continue };
            for r in self.tags_for(*id, t).iter() {
                if layout.rects_for(r.clone()).iter().any(|b| b.contains(&p)) {
                    return Some(tags::key(t.text[r.clone()].trim_start_matches(tags::HASHES).trim_matches(['/', '-'])));
                }
            }
        }
        None
    }

    pub(super) fn maybe_open_tag(&mut self, len: usize) {
        let h = self.core.sel.head;
        if self.marked.is_some() || h.block == TITLE || self.core.is_code(h.block) || h.offset < len { return }
        let Some(t) = self.core.text_of(h.block) else { return };
        let trigger = h.offset - len;
        let Some(prefix) = t.text.get(..trigger) else { return };
        if !tags::leading(prefix.chars().next_back())
            || t.spans().any(|(r, m)| r.contains(&trigger) && (m.code || m.link.is_some())) { return }
        let mut local: Vec<_> = self.core.doc.tags().into_iter().map(|t| (t.key, t.shown)).collect();
        let parents: Vec<_> = local.iter().flat_map(|(key, shown)| tags::ancestors(key).zip(tags::ancestors(shown)))
            .map(|(k, s)| (k.to_owned(), s.to_owned())).collect();
        local.extend(parents);
        local.sort();
        local.dedup_by(|a, b| a.0 == b.0);
        self.slash = None;
        self.mention = None;
        self.tag_pick = Some(TagPick { block: h.block, trigger, start: h.offset, selected: 0, local, rows: vec![] });
        self.tag_scroll.set_offset(Point::default());
    }

    fn tag_query(&self) -> Option<&str> {
        let pick = self.tag_pick.as_ref()?;
        if self.core.in_block_mode() { return None }
        pick.query(&self.core.text_of(pick.block)?.text, self.core.sel)
    }

    pub(super) fn sync_tag(&mut self) {
        let Some(pick) = &self.tag_pick else { return };
        if pick.composing(self.marked.as_ref()) { return }
        if self.tag_query().is_none() { self.tag_pick = None; }
        else {
            let rows = self.tag_results();
            if let Some(p) = &mut self.tag_pick {
                p.selected = p.selected.min(rows.len().saturating_sub(1));
                p.rows = rows;
            }
        }
    }

    fn tag_results(&self) -> Vec<(String, Option<usize>)> {
        let Some(pick) = &self.tag_pick else { return vec![] };
        let Some(raw) = self.tag_query() else { return vec![] };
        let q = tags::key(raw);
        let mut rows = vec![];
        let mut seen = std::collections::HashSet::new();
        let (parent, leaf) = q.rsplit_once('/').map_or(("", q.as_str()), |(p, l)| (p, l));
        for (k, s) in &pick.local {
            let Some(part) = (if parent.is_empty() { Some(k.as_str()) } else { k.strip_prefix(parent).and_then(|r| r.strip_prefix('/')).filter(|r| !r.contains('/')) }) else { continue };
            if rows.len() == 30 { break }
            if part.contains(leaf) || spell::matches(part, leaf) {
                seen.insert(k.as_str());
                let count = self.tag_index.nodes.get(k).map_or(1, |n| n.docs.len() + usize::from(!n.docs.contains(&self.tag_current)));
                rows.push((s.clone(), Some(count)));
            }
        }
        for (k, node) in self.tag_index.suggestions(&q, 30) {
            if rows.len() == 30 { break }
            if seen.insert(k) { rows.push((node.shown.clone(), Some(node.docs.len()))); }
        }
        if !seen.contains(q.as_str()) && let Some(n) = self.tag_index.nodes.get(&q) {
            rows.insert(0, (n.shown.clone(), Some(n.docs.len())));
        } else if let Some(i) = rows.iter().position(|(s, _)| tags::key(s) == q) {
            rows.swap(0, i);
        }
        if !self.tag_index.nodes.contains_key(&q) && !pick.local.iter().any(|(k, _)| *k == q) && tags::valid(raw) { rows.push((raw.into(), None)); }
        rows
    }

    pub(super) fn step_tag(&mut self, up: bool, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.tag_pick && !p.rows.is_empty() {
            let n = p.rows.len();
            p.selected = (p.selected + if up { n - 1 } else { 1 }) % n;
            self.tag_scroll.scroll_to_item(p.selected);
        }
        cx.notify();
    }

    pub(super) fn accept_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.marked.is_some() { return false }
        let Some(p) = &self.tag_pick else { return false };
        let Some((shown, _)) = p.rows.get(p.selected).cloned() else { self.tag_pick = None; return false };
        self.pick_tag(&shown, window, cx)
    }

    fn pick_tag(&mut self, shown: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let valid = self.marked.is_none() && self.tag_query().is_some();
        let Some(p) = self.tag_pick.take() else { return false };
        if !valid { cx.notify(); return false }
        self.core.sel = Selection { anchor: Pos::new(p.block, p.trigger), head: self.core.sel.head };
        let inserted = format!("#{shown} ");
        self.core.insert_text(&inserted);
        self.vim.note_inserted_text(&inserted);
        self.changed(window, cx);
        true
    }

    pub(super) fn tag_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pick = self.tag_pick.as_ref()?;
        if self.marked.is_some() { return None }
        let (p, line) = self.point_of(Pos::new(pick.block, pick.trigger))?;
        let pad = design::menu::PAD;
        let height = px(design::menu::ROW_H * 8. + 2. * pad);
        let mut list = design::scroll::make_room(div().id("tag-picks").max_h(height).overflow_y_scroll()
            .track_scroll(&self.tag_scroll).py(px(pad)).flex().flex_col(), "tag-picks", pad)
            .child(design::scroll::bar("tag-picks", &self.tag_scroll, design::geo().menu_r));
        let results = &pick.rows;
        if results.is_empty() {
            list = list.child(MenuItem::new("tag-picks-empty").disabled(true).label(crate::settings::tr("输入标签名称", "Type a tag name")));
        }
        for (i, (s, count)) in results.iter().cloned().enumerate() {
            let shown = format!("#{s}");
            let mut item = MenuItem::new(("tag-pick", i)).icon("ft-number").selected(pick.selected == i);
            item = match count {
                Some(n) => item.label(shown).shortcut(n.to_string()),
                None => item.label(crate::localized_format!("新建标签 {}", "Create tag {}", shown)),
            };
            list = list.child(item.on_mouse_move(cx.listener(move |e, _, _, cx| {
                if let Some(p) = &mut e.tag_pick && p.selected != i { p.selected = i; cx.notify(); }
            })).on_mouse_down(MouseButton::Left, cx.listener(move |e, _, window, cx| {
                cx.stop_propagation();
                e.pick_tag(&s, window, cx);
            })));
        }
        let el = Popover::new("tag-pick-popover").w(px(design::menu_w::SM) + design::scroll::room("tag-picks", pad))
            .child(list).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let below = point(p.x, p.y + line);
        Some(if window.viewport_size().height - below.y < height {
            super::overlays::at(self.rel(p), Anchor::BottomLeft, el)
        } else { super::overlays::at(self.rel(below), Anchor::TopLeft, el) })
    }

    pub(super) fn doc_tag_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.info.hidden || self.doc_tags.is_empty() || self.preview { return None }
        let mut row = div().flex().flex_wrap().items_center().gap(px(5.)).mt(px(8.));
        for (key, shown) in &self.doc_tags {
            let k = key.clone();
            row = row.child(crate::tags_view::tag_chip((ElementId::from("doc-tag"), SharedString::from(k.clone())), shown, false)
                .on_click(cx.listener(move |ed, _, _, cx| ed.open_body_tag(k.clone(), cx))));
        }
        Some(row)
    }

    pub(super) fn update_tag_hover(&mut self, enabled: bool, p: Point<Pixels>, cx: &mut Context<Self>) {
        let over = enabled && self.tag_at(p).is_some();
        if self.tag_hover != over { self.tag_hover = over; cx.notify(); }
    }

    pub(super) fn open_body_tag(&self, tag: String, cx: &mut Context<Self>) { cx.emit(EditorEvent::OpenTag(tag)); }

    pub(super) fn finish_tag_click(&mut self, tag: String, window: &mut Window, cx: &mut Context<Self>) {
        // The first release of a double-click also reports a single click.
        let (sel, generation) = (self.core.sel, self.core.generation);
        self.tag_click_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(double_click_interval()).await;
            let _ = this.update_in(cx, |ed, window, cx| {
                ed.tag_click_task = None;
                if ed.core.sel == sel && ed.core.generation == generation && ed.focus.is_focused(window) {
                    ed.open_body_tag(tag, cx);
                }
            });
        }));
    }
}

fn double_click_interval() -> Duration {
    #[cfg(target_os = "windows")]
    { Duration::from_millis(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() }.into()) }
    #[cfg(target_os = "macos")]
    {
        use objc::{class, msg_send, sel, sel_impl};
        let seconds: f64 = unsafe { msg_send![class!(NSEvent), doubleClickInterval] };
        Duration::from_secs_f64(seconds)
    }
    // GPUI's X11 and Wayland event sources use 400 ms.
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    { Duration::from_millis(400) }
}

#[cfg(test)]
mod tests {
    use super::{BlockId, Pos, Selection, TagPick};

    fn pick() -> TagPick {
        TagPick { block: BlockId(1), trigger: 0, start: "＃".len(), selected: 0, local: vec![], rows: vec![] }
    }

    #[test]
    fn preedit_defers_query_validation_until_ime_finishes() {
        let pick = pick();
        let sel = |text: &str| Selection::caret(Pos::new(pick.block, text.len()));
        for preedit in ["＃gong'zuo", "＃gong zuo"] {
            let range = pick.start..preedit.len();
            assert!(pick.composing(Some(&(pick.block, range.clone()))));
            assert!(pick.query(preedit, sel(preedit)).is_none());
            assert!(!pick.composing(Some(&(BlockId(2), range))));
        }
        assert!(!pick.composing(Some(&(pick.block, 0..pick.start))));
        assert!(!pick.composing(None));
        assert_eq!(pick.query("＃工作", sel("＃工作")), Some("工作"));
        assert_eq!(pick.query("＃", sel("＃")), Some(""));
    }

    #[test]
    fn stale_tag_pick_rejects_moved_caret_or_invalid_utf8_boundaries() {
        let pick = pick();
        assert!(pick.query("＃工作", Selection::caret(Pos::new(BlockId(2), 9))).is_none());
        for offset in [0, 4, 10] {
            assert!(pick.query("＃工作", Selection::caret(Pos::new(pick.block, offset))).is_none());
        }
        assert!(pick.query("#工作", Selection::caret(Pos::new(pick.block, 7))).is_none());
    }
}

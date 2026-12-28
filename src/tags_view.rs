use std::collections::{BTreeMap, BTreeSet};
use gpui::*;
use crate::ui::TipExt;
use fdl_core::tags;
use crate::{app::{View, Workspace}, design::{self, Badge, Button, ButtonSize, Field, FieldSize, MenuItem, Popover, Segment, Segmented, color}, input::{TextField, TextFieldEvent}, settings::tr};

const PAGE: usize = 100;
const NEUTRAL: usize = 9;

pub(crate) struct TagsState {
    selected: BTreeSet<String>,
    folded: BTreeSet<String>,
    any: bool,
    by_count: bool,
    stickies: bool,
    todos: bool,
    keywords: Entity<TextField>,
    limit: usize,
    results: TagResults,
    _sub: Subscription,
}

impl TagsState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let keywords = cx.new(|cx| TextField::new("在结果中搜索", cx));
        let sub = cx.subscribe_in(&keywords, window, |w, _, event: &TextFieldEvent, _, cx| {
            if matches!(event, TextFieldEvent::Changed) { w.tags.limit = PAGE; cx.notify(); }
        });
        Self { selected: BTreeSet::new(), folded: BTreeSet::new(), any: false, by_count: false, stickies: false, todos: false,
            keywords, limit: PAGE, results: TagResults::default(), _sub: sub }
    }
}

#[derive(Default)]
struct TagResults {
    generation: u64,
    selected: BTreeSet<String>,
    flags: (bool, bool, bool),
    keyword: String,
    docs: Vec<usize>,
}

impl TagResults {
    fn matches(&self, generation: u64, selected: &BTreeSet<String>, flags: (bool, bool, bool), keyword: &str) -> bool {
        self.generation == generation && &self.selected == selected && self.flags == flags && self.keyword == keyword
    }
}

pub(crate) fn tag_chip(id: impl Into<ElementId>, shown: &str, close: bool) -> design::focus::Focusable {
    let chip = Badge::chip(format!("#{shown}"), NEUTRAL);
    design::focus::focusable(div().id(id).flex_none().cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(if close { chip.closable() } else { chip }), design::geo().badge_r)
}

#[derive(Clone, Copy)]
pub(crate) enum TagFilterPage { Stickies, Todos }

pub(crate) struct TagFilter {
    pub selected: Option<String>,
    pub(crate) open: bool,
    input: Entity<TextField>,
    scroll: ScrollHandle,
    _sub: Subscription,
}

impl TagFilter {
    pub fn new(page: TagFilterPage, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| TextField::new("查找标签", cx));
        let sub = cx.subscribe(&input, move |w, _, event: &TextFieldEvent, cx| {
            match event {
                TextFieldEvent::Cancel => page.get_mut(w).open = false,
                TextFieldEvent::Changed => {},
                _ => return,
            }
            cx.notify();
        });
        Self { selected: None, open: false, input, scroll: ScrollHandle::new(), _sub: sub }
    }
}

impl TagFilterPage {
    fn get(self, w: &Workspace) -> &TagFilter {
        match self { Self::Stickies => &w.stickies.tags, Self::Todos => &w.todos.tags }
    }
    fn get_mut(self, w: &mut Workspace) -> &mut TagFilter {
        match self { Self::Stickies => &mut w.stickies.tags, Self::Todos => &mut w.todos.tags }
    }
}

impl Workspace {
    pub(crate) fn close_tag_filters_except(&mut self, view: View) {
        if view != View::Stickies { self.stickies.tags.open = false; }
        if view != View::Todos { self.todos.tags.open = false; }
    }

    pub(crate) fn open_tag(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.flush(cx) { return }
        for k in tags::ancestors(&key) { self.tags.folded.remove(k); }
        self.tags.selected = BTreeSet::from([key]);
        self.tags.stickies = false;
        self.tags.todos = false;
        self.tags.limit = PAGE;
        self.tags.keywords.update(cx, |f, cx| f.set_text("", cx));
        self.show_view(View::Tags, cx);
    }

    pub(crate) fn tag_filter(&self, page: TagFilterPage, cx: &mut Context<Self>) -> AnyElement {
        let filter = page.get(self);
        let index = self.tag_index();
        let mut control = div().relative().flex_none().max_w_full();
        let mut bar = div().flex().flex_wrap().items_center().gap(px(6.));
        // The outside-press handler runs in capture; use the rendered state for the toggle.
        let open = filter.open;
        let toggle = move |w: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            let f = page.get_mut(w);
            f.open = !open;
            if f.open {
                f.input.update(cx, |field, cx| field.set_text("", cx));
                window.focus(&f.input.focus_handle(cx), cx);
            }
            cx.notify();
        };
        bar = bar.child(Button::outline("tag-filter-open").sized(ButtonSize::Sm).icon("ft-number")
            .label(tr("按标签筛选", "Filter by tag")).has_popup().selected(open)
            .on_mouse_down(MouseButton::Left, cx.listener(move |w, _, window, cx| {
                cx.stop_propagation();
                toggle(w, window, cx);
            }))
            .on_click(design::focus::keyboard_click(cx.listener(move |w, _, window, cx| toggle(w, window, cx)))));
        if let Some(k) = &filter.selected {
            let shown = index.nodes.get(k).map_or(k.as_str(), |n| &n.shown);
            bar = bar.child(tag_chip("tag-filter-clear", shown, true).on_click(cx.listener(move |w, _, _, cx| {
                page.get_mut(w).selected = None;
                cx.notify();
            })));
        }
        control = control.child(bar);
        if filter.open {
            let q = tags::key(filter.input.read(cx).text.trim());
            let mut results = div().id("tag-filter-options").max_h(px(design::menu::ROW_H * 6.)).overflow_y_scroll()
                .track_scroll(&filter.scroll).flex().flex_col();
            let choices = index.suggestions(&q, 30);
            if choices.is_empty() {
                results = results.child(MenuItem::new("tag-filter-none").disabled(true).label(tr("没有匹配的标签", "No matching tags")));
            }
            for (k, node) in choices {
                let key = k.to_owned();
                results = results.child(MenuItem::new((ElementId::from("tag-filter-option"), SharedString::from(key.clone())))
                    .label(format!("#{}", node.shown)).shortcut(node.docs.len().to_string()).checked(filter.selected.as_deref() == Some(k))
                    .on_click(cx.listener(move |w, _, _, cx| {
                        let f = page.get_mut(w);
                        f.selected = Some(key.clone());
                        f.open = false;
                        cx.notify();
                    })));
            }
            let popup = Popover::new("tag-filter-popover").w(px(design::menu_w::SM))
                .on_mouse_down_out(cx.listener(move |w, _, _, cx| { page.get_mut(w).open = false; cx.notify(); }))
                .on_key_down(cx.listener(move |w, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" { page.get_mut(w).open = false; cx.stop_propagation(); cx.notify(); }
                }))
                .child(div().p(px(design::menu::PAD)).child(Field::new("tag-filter-query").sized(FieldSize::Sm).child(filter.input.clone())))
                .child(design::scroll::make_room(results, "tag-filter-options", design::menu::PAD)
                    .child(design::scroll::bar("tag-filter-options", &filter.scroll, design::geo().menu_r)));
            control = control.child(div().absolute().top_full().left_0().mt(px(6.)).child(
                deferred(anchored().position_mode(AnchoredPositionMode::Local).snap_to_window_with_margin(px(8.)).child(popup)).with_priority(2)));
        }
        control.into_any_element()
    }

    pub(crate) fn render_tags_view(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let index = self.tag_index();
        let header = crate::trash::page_header_with(self, div().flex().items_center().gap(px(8.))
            .child(design::icon("ft-number", 18., color::foreground()))
            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(tr("标签", "Tags"))), 24., cx);
        let mut chips = div().flex().flex_wrap().items_center().gap(px(6.));
        for k in &self.tags.selected {
            let key = k.clone();
            let shown = index.nodes.get(k).map_or(k.as_str(), |n| &n.shown);
            chips = chips.child(tag_chip((ElementId::from("selected-tag"), SharedString::from(k.clone())), shown, true)
                .on_click(cx.listener(move |w, _, _, cx| { w.tags.selected.remove(&key); w.tags.limit = PAGE; cx.notify(); })));
        }
        let control = |id, label, on, flip: fn(&mut TagsState), cx: &mut Context<Self>| {
            Button::outline(id).sized(ButtonSize::Sm).label(label).selected(on)
                .on_click(cx.listener(move |w, _, _, cx| { flip(&mut w.tags); w.tags.limit = PAGE; cx.notify(); }))
        };
        let match_mode = Segmented::new().named("tag-match-mode")
            .child(Segment::new("tag-and", tr("匹配全部标签", "Match all tags")).flex_none()
                .selected(!self.tags.any)
                .on_click(cx.listener(|w, _, _, cx| { w.tags.any = false; w.tags.limit = PAGE; cx.notify(); })))
            .child(Segment::new("tag-or", tr("匹配任一标签", "Match any tag")).flex_none()
                .selected(self.tags.any)
                .on_click(cx.listener(|w, _, _, cx| { w.tags.any = true; w.tags.limit = PAGE; cx.notify(); })));
        let filters = div().px(px(24.)).pb(px(10.)).flex().flex_col().gap(px(8.))
            .child(div().flex().flex_wrap().items_center().gap(px(6.))
                .child(Field::new("tag-keywords").sized(FieldSize::Sm).w(px(220.)).focused(self.tags.keywords.read(cx).is_focused(window))
                    .child(self.tags.keywords.clone()))
                .child(match_mode)
                .child(control("tag-stickies", tr("只看便签", "Stickies only"), self.tags.stickies, |s| s.stickies = !s.stickies, cx))
                .child(control("tag-todos", tr("只看含待办", "With to-dos only"), self.tags.todos, |s| s.todos = !s.todos, cx)))
            .child(chips);

        let mut tree = div().id("tag-tree").w(px(220.)).min_w(px(132.)).max_w(relative(0.4)).flex_none().min_h_0()
            .overflow_y_scroll().flex().flex_col().gap(px(2.)).px(px(8.));
        tree = tree.child(control("tag-sort", if self.tags.by_count { tr("按数量排序", "Sort by count") } else { tr("按名称排序", "Sort by name") },
            self.tags.by_count, |s| s.by_count = !s.by_count, cx));
        let mut siblings: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for k in index.nodes.keys() { siblings.entry(k.rsplit_once('/').map_or("", |(p, _)| p)).or_default().push(k); }
        if self.tags.by_count {
            for keys in siblings.values_mut() {
                keys.sort_by(|a, b| index.nodes[*b].docs.len().cmp(&index.nodes[*a].docs.len()).then(a.cmp(b)));
            }
        }
        let mut stack: Vec<_> = siblings.get("").into_iter().flatten().rev().map(|k| (*k, 0)).collect();
        while let Some((key, depth)) = stack.pop() {
            let n = &index.nodes[key];
            let folded = self.tags.folded.contains(key);
            let select = key.to_owned();
            let fold = select.clone();
            let leaf = n.shown.rsplit('/').next().unwrap_or(&n.shown);
            let mut row = div().flex().items_center().pl(px((depth as f32 * 10.).min(40.)));
            if let Some(children) = siblings.get(key) {
                let label = if folded { tr("展开子标签", "Expand subtags") } else { tr("折叠子标签", "Collapse subtags") };
                row = row.child(Button::ghost((ElementId::from("tag-fold"), SharedString::from(fold.clone()))).sized(ButtonSize::Xs)
                    .icon(if folded { "chevron-right" } else { "chevron-down" }).tip(label, None)
                    .on_click(cx.listener(move |w, _, _, cx| { if !w.tags.folded.remove(&fold) { w.tags.folded.insert(fold.clone()); } cx.notify(); })));
                if !folded { stack.extend(children.iter().rev().map(|k| (*k, depth + 1))); }
            } else { row = row.child(div().w(px(24.)).flex_none()); }
            tree = tree.child(row.child(MenuItem::new((ElementId::from("tag-tree-row"), SharedString::from(select.clone()))).flex_1().min_w_0()
                .label(format!("#{leaf}")).shortcut(n.docs.len().to_string()).selected(self.tags.selected.contains(key))
                .on_click(cx.listener(move |w, _, _, cx| {
                    if !w.tags.selected.remove(&select) { w.tags.selected.insert(select.clone()); }
                    w.tags.limit = PAGE;
                    cx.notify();
                }))));
        }

        let selected = &self.tags.selected;
        let (any, stickies, todos) = (self.tags.any, self.tags.stickies, self.tags.todos);
        let flags = (any, stickies, todos);
        let generation = self.entries.generation();
        let keyword = self.tags.keywords.read(cx).text.trim();
        if !self.tags.results.matches(generation, selected, flags, keyword) {
            let docs = {
                let has = |id: &str| {
                    if selected.is_empty() { return true }
                    let hit = |k: &String| index.has(k, id);
                    if any { selected.iter().any(hit) } else { selected.iter().all(hit) }
                };
                let lower = keyword.to_lowercase();
                let sticky = stickies.then(|| self.sticky_index());
                let mut docs: Vec<_> = self.entries.iter().enumerate().filter(|(_, e)| !e.tags.is_empty() && has(&e.id)
                    && sticky.as_ref().is_none_or(|s| s.members.contains_key(&e.id))
                    && (!todos || e.tasks.iter().any(|t| t.is_todo))
                    && (lower.is_empty() || e.title.to_lowercase().contains(&lower) || e.body.to_lowercase().contains(&lower)))
                    .map(|(i, _)| i).collect();
                docs.sort_by(|&a, &b| {
                    let (a, b) = (&self.entries[a], &self.entries[b]);
                    b.meta.modified.cmp(&a.meta.modified).then(a.title.cmp(&b.title)).then(a.id.cmp(&b.id))
                });
                docs
            };
            self.tags.results = TagResults { generation, selected: selected.clone(), flags, keyword: keyword.into(), docs };
        }
        let docs = &self.tags.results.docs;
        let mut results = div().id("tag-documents").flex_1().min_w_0().min_h_0().overflow_y_scroll().px(px(16.)).pb(px(24.)).flex().flex_col().gap(px(4.));
        if docs.is_empty() {
            results = results.child(div().p(px(12.)).text_color(color::muted_foreground()).child(tr("没有匹配的文档", "No matching documents")));
        }
        for &i in docs.iter().take(self.tags.limit) {
            let e = &self.entries[i];
            let id = e.id.clone();
            let hit = e.tags.iter().filter(|t| selected.is_empty() || selected.iter().any(|k| tags::matches(&t.key, k)))
                .min_by_key(|t| t.excerpt.is_none());
            let line = hit.map(|t| t.excerpt.clone().unwrap_or_else(|| format!("#{}", t.shown)));
            let mut item = MenuItem::new((ElementId::from("tag-doc"), SharedString::from(id.clone()))).icon(crate::search::file_glyph(&e.meta))
                .label(fdl_core::model::display_title(&e.title));
            if let Some(line) = line { item = item.description(line); }
            results = results.child(item.on_click(cx.listener(move |w, _, window, cx| w.open(&id, window, cx))));
        }
        if docs.len() > self.tags.limit {
            results = results.child(Button::ghost("tag-docs-more").label(tr("显示更多文档", "Show more documents"))
                .on_click(cx.listener(|w, _, _, cx| { w.tags.limit += PAGE; cx.notify(); })));
        }
        div().size_full().min_w_0().flex().flex_col().bg(color::background()).text_color(color::foreground())
            .child(header).child(filters)
            .child(div().flex_1().min_h_0().flex().child(tree).child(div().w(px(1.)).bg(color::border())).child(results))
            .into_any_element()
    }
}

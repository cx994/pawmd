use crate::capsule_scheduler::{Event, Target};
use crate::design::{Button, ButtonSize, Checkbox, Field, FieldSize, Separator, chip, color, icon};
use crate::input::{TextField, TextFieldEvent};
use crate::reminder_service;
use crate::settings::tr;
use crate::sticky_store;
use crate::ui::TipExt;
use fdl_core::model::{Block, BlockId, BlockKind, Document, InlineKind, InlineReminder, RichText};
use fdl_core::model::TodoReminderItem;
use gpui::{prelude::FluentBuilder, *};
use rustc_hash::FxHashMap;
use std::{collections::HashMap, ops::Range, rc::Rc, sync::Arc, time::Duration};

#[derive(Clone, Debug, PartialEq)]
enum CardRowKind {
    Heading(u8),
    Paragraph,
    Bullet,
    Ordered(String),
    Todo { done: bool, reminder: Option<InlineReminder> },
    Quote,
    Code { lang: String },
    Divider,
    Placeholder { icon: &'static str, label: String },
}

#[derive(Clone, Debug)]
struct CardRow {
    pub depth: usize,
    pub pin: String,
    pub kind: CardRowKind,
    pub text: RichText,
}

/// Flatten a document's block tree into lightweight rows for a desktop sticky card.
/// Preserves list/todo nesting up to depth 3 and collapses heavy blocks into compact chips.
fn flatten_card_blocks(doc: &Document) -> Vec<CardRow> {
    let pins: FxHashMap<BlockId, String> = fdl_core::block_ref::items(doc)
        .into_iter()
        .map(|it| (it.block.id, fdl_core::block_ref::pin(&it)))
        .collect();
    let mut out = Vec::new();
    flatten_slice(&pins, &doc.blocks, 0, &mut out);
    out
}

fn flatten_slice(pins: &FxHashMap<BlockId, String>, blocks: &[Block], depth: usize, out: &mut Vec<CardRow>) {
    let mut ord_counter: u32 = 0;
    for b in blocks {
        if !matches!(b.kind, BlockKind::Ordered { .. }) {
            ord_counter = 0;
        }
        let pin = pins.get(&b.id).cloned().unwrap_or_default();
        match &b.kind {
            BlockKind::Text => {
                if !b.text.text.trim().is_empty() {
                    out.push(CardRow { depth, pin, kind: CardRowKind::Paragraph, text: b.text.clone() });
                }
                if depth < 16 && !b.children.is_empty() {
                    flatten_slice(pins, &b.children, depth + 1, out);
                }
            }
            BlockKind::Heading { level, .. } => {
                if !b.text.text.trim().is_empty() {
                    out.push(CardRow { depth, pin, kind: CardRowKind::Heading(*level), text: b.text.clone() });
                }
                if depth < 16 && !b.children.is_empty() {
                    flatten_slice(pins, &b.children, depth, out);
                }
            }
            BlockKind::Bullet => {
                if !b.text.text.trim().is_empty() || !b.children.is_empty() {
                    out.push(CardRow { depth, pin, kind: CardRowKind::Bullet, text: b.text.clone() });
                }
                if depth < 16 && !b.children.is_empty() {
                    flatten_slice(pins, &b.children, depth + 1, out);
                }
            }
            BlockKind::Ordered { seq } => {
                ord_counter = seq.unwrap_or(ord_counter + 1);
                let marker = format!("{ord_counter}.");
                if !b.text.text.trim().is_empty() || !b.children.is_empty() {
                    out.push(CardRow { depth, pin, kind: CardRowKind::Ordered(marker), text: b.text.clone() });
                }
                if depth < 16 && !b.children.is_empty() {
                    flatten_slice(pins, &b.children, depth + 1, out);
                }
            }
            BlockKind::Todo { done } => {
                let reminder = b.text.runs.iter().find_map(|r| {
                    r.marks.inline.as_ref().and_then(|i| i.reminder().copied())
                });
                if !b.text.text.trim().is_empty() || reminder.is_some() {
                    out.push(CardRow {
                        depth,
                        pin,
                        kind: CardRowKind::Todo { done: *done, reminder },
                        text: b.text.clone(),
                    });
                }
                if depth < 16 && !b.children.is_empty() {
                    flatten_slice(pins, &b.children, depth + 1, out);
                }
            }
            BlockKind::Quote => {
                for child in &b.children {
                    if !child.text.text.trim().is_empty() {
                        let cpin = pins.get(&child.id).cloned().unwrap_or_default();
                        out.push(CardRow { depth, pin: cpin, kind: CardRowKind::Quote, text: child.text.clone() });
                    }
                }
            }
            BlockKind::Callout { emoji, .. } => {
                let first_text = b.children.first().map(|c| c.text.text.replace('\u{fffc}', "")).unwrap_or_default();
                let preview = first_text.trim();
                let label = if preview.is_empty() {
                    format!("{emoji} {}", tr("高亮块", "Callout"))
                } else {
                    format!("{emoji} {preview}")
                };
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Quote,
                    text: RichText::plain(label),
                });
            }
            BlockKind::Code { lang, .. } => {
                let snippet: String = b.text.text.lines().take(4).collect::<Vec<_>>().join("\n");
                if !snippet.trim().is_empty() {
                    out.push(CardRow {
                        depth,
                        pin,
                        kind: CardRowKind::Code { lang: lang.clone() },
                        text: RichText::plain(snippet),
                    });
                }
            }
            BlockKind::Divider | BlockKind::SlideBreak => {
                out.push(CardRow { depth, pin, kind: CardRowKind::Divider, text: RichText::default() });
            }
            BlockKind::HtmlEmbed(h) => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "braces", label: h.display_label() },
                    text: RichText::default(),
                });
            }
            BlockKind::Image { caption, .. } => {
                let label = caption.as_deref().filter(|s| !s.trim().is_empty())
                    .map(|c| format!("{} · {c}", tr("图片", "Image")))
                    .unwrap_or_else(|| tr("图片 · 点击查看", "Image · click to view").to_string());
                out.push(CardRow { depth, pin, kind: CardRowKind::Placeholder { icon: "frame", label }, text: RichText::default() });
            }
            BlockKind::Table(_) => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "doc-table", label: tr("表格 · 点击编辑", "Table · click to edit").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::Board(_) => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "whiteboard", label: tr("画板 · 点击查看", "Whiteboard · click to view").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::DataTable(_) => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "doc-table", label: tr("数据表 · 点击查看", "Database · click to view").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::File(f) => {
                let label = if f.name.trim().is_empty() {
                    tr("附件 · 点击查看", "Attachment · click to view").to_string()
                } else {
                    f.name.clone()
                };
                out.push(CardRow { depth, pin, kind: CardRowKind::Placeholder { icon: "ft-attach", label }, text: RichText::default() });
            }
            BlockKind::Countdown(_) => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "ft-date", label: tr("倒计时 · 点击查看", "Countdown · click to view").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::Grid | BlockKind::Column { .. } => {
                if depth < 3 {
                    flatten_slice(pins, &b.children, depth, out);
                }
            }
            BlockKind::SubPageList => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "folder", label: tr("子页面列表", "Subpages").to_string() },
                    text: RichText::default(),
                });
            }
            BlockKind::Raw { tag, .. } => {
                out.push(CardRow {
                    depth,
                    pin,
                    kind: CardRowKind::Placeholder { icon: "doc-blocks", label: format!("<{tag}>") },
                    text: RichText::default(),
                });
            }
        }
    }
}

/// Convert `RichText` into plain text + GPUI `HighlightStyle` spans for light inline formatting
/// (bold, italic, underline, strikethrough, inline code, links), cleanly skipping inline objects.
fn build_light_highlights(rt: &RichText, muted_done: bool, dark: bool) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let mut text = String::new();
    let mut spans: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let code_bg: Hsla = rgb(if dark { 0x353535 } else { 0xeeeeec }).into();
    let link_fg: Hsla = rgb(if dark { 0x60a5fa } else { 0x2563eb }).into();

    for (range, marks) in rt.spans() {
        let raw = &rt.text[range];
        if let Some(inline) = &marks.inline {
            match &inline.kind {
                InlineKind::Reminder(_) => continue,
                InlineKind::DocLink(l) => {
                    let start = text.len();
                    let label = if l.title.trim().is_empty() { tr("文档", "Doc") } else { l.title.trim() };
                    text.push_str(label);
                    let end = text.len();
                    if end > start {
                        spans.push((start..end, HighlightStyle { color: Some(link_fg), ..Default::default() }));
                    }
                    continue;
                }
                InlineKind::Equation(_) => {
                    let start = text.len();
                    text.push_str("[fx]");
                    let end = text.len();
                    spans.push((start..end, HighlightStyle { background_color: Some(code_bg), ..Default::default() }));
                    continue;
                }
                InlineKind::Footnote(id) => {
                    text.push_str(&format!("[^{id}]"));
                    continue;
                }
                InlineKind::Button(btn) => {
                    if !btn.text.is_empty() {
                        text.push_str(&btn.text);
                    }
                    continue;
                }
                InlineKind::File(f) => {
                    if !f.name.is_empty() {
                        text.push_str(&f.name);
                    }
                    continue;
                }
                InlineKind::Other { .. } => continue,
            }
        }
        let clean = raw.replace('\u{fffc}', "");
        if clean.is_empty() { continue; }
        let start = text.len();
        text.push_str(&clean);
        let end = text.len();

        let has_style = marks.bold || marks.italic || marks.underline || marks.strike || marks.code || marks.link.is_some();
        if has_style {
            let mut hs = HighlightStyle::default();
            if marks.bold { hs.font_weight = Some(FontWeight::SEMIBOLD); }
            if marks.italic { hs.font_style = Some(FontStyle::Italic); }
            if marks.underline || marks.link.is_some() {
                hs.underline = Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false });
            }
            if marks.strike || muted_done {
                hs.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: None });
            }
            if marks.code {
                hs.background_color = Some(code_bg);
            }
            if marks.link.is_some() && !muted_done {
                hs.color = Some(link_fg);
            }
            spans.push((start..end, hs));
        }
    }

    let trimmed = text.trim();
    if trimmed.len() == text.len() {
        return (text, spans);
    }
    // Trim leading/trailing whitespace while keeping highlight byte offsets aligned.
    let lead = text.len() - text.trim_start().len();
    let trail_end = lead + trimmed.len();
    let adj = spans
        .into_iter()
        .filter_map(|(r, s)| {
            let a = r.start.max(lead).min(trail_end) - lead;
            let b = r.end.max(lead).min(trail_end) - lead;
            (a < b).then_some((a..b, s))
        })
        .collect();
    (trimmed.to_string(), adj)
}


type Spans = (String, Vec<(Range<usize>, HighlightStyle)>);

#[derive(Default)]
pub struct CachedCard {
    pub title: String,
    source: Option<String>,
    can_append: bool,
    rows: Vec<(CardRow, [Spans; 2])>,
    pub pending: usize,
    pub deadline: Option<InlineReminder>,
    pub snippet: String,
    pub error: Option<String>,
    revision: u64,
}

impl CachedCard {
    fn unavailable() -> Self {
        let title = tr("文档暂不可用", "Document unavailable").to_string();
        Self { error: Some(title.clone()), title, ..Self::default() }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Host { Desktop, Preview, PreviewDefault }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CategorySummary {
    pub pending: usize,
    pub completed: usize,
    pub overdue: usize,
    pub today: usize,
    pub earliest: Option<InlineReminder>,
}

#[derive(Default)]
pub struct MasterSnapshot {
    pub pending: Vec<TodoReminderItem>,
    pub completed: Vec<TodoReminderItem>,
}

#[derive(Default)]
pub struct StickyContentCache {
    cards: HashMap<String, Rc<CachedCard>>,
    drafts: HashMap<(Target, Host), String>,
    master: Rc<MasterSnapshot>,
    forest: Rc<fdl_core::tasks::TaskForest>,
    catalog: Rc<(Vec<fdl_core::tasks::CategoryStat>, usize)>,
    forest_rev: u64,
    tasks: HashMap<String, Vec<TodoReminderItem>>,
    revision: u64,
}
impl Global for StickyContentCache {}

impl StickyContentCache {
    fn insert(&mut self, id: &str, mut card: CachedCard) -> Rc<CachedCard> {
        self.revision = self.revision.wrapping_add(1);
        card.revision = self.revision;
        let card = Rc::new(card);
        self.cards.insert(id.into(), card.clone());
        card
    }
    fn summarize(&mut self) {
        use crate::todos_view::{TodoFilter, filter_items};
        let all = self.tasks.values().flatten().cloned().collect::<Vec<_>>();
        let now = crate::time::now_ms() as i64;
        let built_forest = fdl_core::tasks::build_forest(&all);
        let built_catalog = fdl_core::tasks::category_catalog(&built_forest, now);
        self.forest = Rc::new(built_forest);
        self.catalog = Rc::new(built_catalog);
        self.forest_rev = self.forest_rev.wrapping_add(1);
        self.master = Rc::new(MasterSnapshot {
            pending: filter_items(&all, TodoFilter::All, now),
            completed: filter_items(&all, TodoFilter::Done, now),
        });
    }
}

pub fn init(cx: &mut App) {
    if !cx.has_global::<StickyContentCache>() { cx.set_global(StickyContentCache::default()); }
}

pub fn card(id: &str, cx: &App) -> Option<Rc<CachedCard>> {
    cx.try_global::<StickyContentCache>()?.cards.get(id).cloned()
}

pub fn ensure(id: &str, cx: &mut App) -> Rc<CachedCard> {
    init(cx);
    if let Some(card) = card(id, cx) { return card; }
    let content = load_card_content(id, cx);
    cx.global_mut::<StickyContentCache>().insert(id, content)
}

pub fn evict(id: &str, cx: &mut App) {
    init(cx);
    cx.global_mut::<StickyContentCache>().cards.remove(id);
}

pub fn master(cx: &App) -> Rc<MasterSnapshot> {
    cx.try_global::<StickyContentCache>().map(|c| c.master.clone()).unwrap_or_default()
}

pub fn forest(cx: &App) -> (Rc<fdl_core::tasks::TaskForest>, u64) {
    cx.try_global::<StickyContentCache>()
        .map(|c| (c.forest.clone(), c.forest_rev))
        .unwrap_or_else(|| (Rc::default(), 0))
}

pub fn category_catalog(cx: &App) -> Rc<(Vec<fdl_core::tasks::CategoryStat>, usize)> {
    cx.try_global::<StickyContentCache>().map(|c| c.catalog.clone()).unwrap_or_default()
}

/// Fast summary for one `CategoryScope` computed directly over the cached `TaskForest` (zero disk I/O).
pub fn category_summary(scope: &sticky_store::CategoryScope, now_ms: i64, cx: &App) -> CategorySummary {
    let (f, _) = forest(cx);
    let today = fdl_core::tasks::local_day(now_ms);
    let mut sum = CategorySummary::default();
    for node in &f.nodes {
        if !node.is_todo { continue; }
        if scope.filter_top.as_deref().is_some_and(|top| node.key.top != top) { continue; }
        if !scope.category.matches_tags(&node.effective_tags) { continue; }
        if node.done {
            sum.completed += 1;
            continue;
        }
        sum.pending += 1;
        if node.reminders.iter().any(|r| r.expire < now_ms) { sum.overdue += 1; }
        if node.reminders.iter().any(|r| fdl_core::tasks::local_day(r.expire) <= today) { sum.today += 1; }
        if let Some(r) = node.earliest_reminder
            && sum.earliest.is_none_or(|cur| r.expire < cur.expire)
        {
            sum.earliest = Some(r);
        }
    }
    sum
}

pub fn prewarm(ids: Vec<String>, cx: &mut App) {
    init(cx);
    let missing: Vec<String> = ids.into_iter().filter(|id| card(id, cx).is_none()).collect();
    if missing.is_empty() { return; }
    cx.spawn(async move |cx| {
        for id in missing {
            cx.background_executor().timer(Duration::from_millis(8)).await;
            let loaded = cx.update(|cx| {
                if card(&id, cx).is_none() {
                    let content = load_card_content(&id, cx);
                    cx.global_mut::<StickyContentCache>().insert(&id, content);
                    true
                } else {
                    false
                }
            });
            if loaded {
                cx.update(|cx| crate::sticky_note::refresh_pill_for_doc(&id, cx));
            }
        }
    }).detach();
}

pub fn listing_changed(cx: &mut App) {
    init(cx);
    let ids = cx.global::<StickyContentCache>().cards.keys().cloned().collect::<Vec<_>>();
    let items = reminder_service::all_items(cx);
    let cache = cx.global_mut::<StickyContentCache>();
    cache.tasks.clear();
    for item in items { cache.tasks.entry(item.doc_id.clone()).or_default().push(item); }
    cache.summarize();
    if !ids.is_empty() {
        cx.spawn(async move |cx| {
            for id in ids {
                cx.background_executor().timer(Duration::from_millis(8)).await;
                cx.update(|cx| {
                    if card(&id, cx).is_some() {
                        let content = load_card_content(&id, cx);
                        cx.global_mut::<StickyContentCache>().insert(&id, content);
                        crate::sticky_note::refresh_pill_for_doc(&id, cx);
                    }
                });
            }
            cx.update(crate::sticky_note::invalidate_preview);
        }).detach();
    }
}

pub fn refresh_doc(id: &str, cx: &mut App) {
    init(cx);
    if card(id, cx).is_some() {
        let content = load_card_content(id, cx);
        cx.global_mut::<StickyContentCache>().insert(id, content);
    }
    let tasks = cx.try_global::<crate::shared_store::SharedStore>().map_or_else(Vec::new, |s| {
        s.listed(|groups| groups.iter().flat_map(|(_, rows)| rows).find(|e| e.id == id).map_or_else(Vec::new, |e| e.todo_items()))
    });
    let cache = cx.global_mut::<StickyContentCache>();
    if tasks.is_empty() {
        if cache.tasks.remove(id).is_none() { return; }
    } else {
        cache.tasks.insert(id.into(), tasks);
    }
    cache.summarize();
}

fn load_card_content(id: &str, cx: &App) -> CachedCard {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>() else { return CachedCard::unavailable() };
    let sticky_folder = sticky_store::with_state(cx, |s| s.folder_id.clone());
    let Some((title, source, kind)) = store.listed(|groups| {
        let entries = || groups.iter().flat_map(|(_, rows)| rows);
        let entry = entries().find(|e| e.id == id && e.meta.folder.is_none())?;
        let source = if entry.meta.parent.as_deref() == Some(sticky_folder.as_str()) { None } else {
            let mut parts = vec![];
            let mut parent = entry.meta.parent.as_deref();
            while let Some(p) = parent && parts.len() < 8 {
                let Some(e) = entries().find(|e| e.id == p) else { break };
                parts.push(fdl_core::model::display_title(&e.title));
                parent = e.meta.parent.as_deref();
            }
            parts.reverse();
            Some(if parts.is_empty() { tr("根目录", "Root").into() } else { parts.join(" / ") })
        };
        Some((fdl_core::model::display_title(&entry.title), source, entry.meta.kind))
    }) else { return CachedCard::unavailable() };
    let mut card = CachedCard { title, source, ..Default::default() };
    let rows = if kind.is_doc() {
        match store.load(id) {
            Ok(doc) => { card.can_append = true; flatten_card_blocks(&doc) }
            Err(e) => { card.error = Some(crate::settings::diagnostic(&e.to_string())); vec![] }
        }
    } else {
        let label = match kind {
            crate::store::DocKind::Board => tr("画板文件 · 点击查看", "Whiteboard · click to view"),
            crate::store::DocKind::Table => tr("数据表文件 · 点击查看", "Database · click to view"),
            crate::store::DocKind::Doc => "",
        };
        vec![CardRow { depth: 0, pin: String::new(), kind: CardRowKind::Placeholder { icon: "doc", label: label.into() },
            text: RichText::default() }]
    };
    card.rows = rows.into_iter().map(|row| {
        if let CardRowKind::Todo { done: false, reminder } = row.kind {
            card.pending += 1;
            if let Some(r) = reminder && card.deadline.is_none_or(|d| r.expire < d.expire) { card.deadline = Some(r); }
        }
        if card.snippet.is_empty() { card.snippet = row.text.text.chars().take(90).collect(); }
        let done = matches!(row.kind, CardRowKind::Todo { done: true, .. });
        let spans = [false, true].map(|dark| build_light_highlights(&row.text, done, dark));
        (row, spans)
    }).collect();
    card
}

pub struct StickyInput {
    pub field: Entity<TextField>,
    target: Target,
    host: Host,
    parent_focus: FocusHandle,
    _subs: Vec<Subscription>,
}

pub struct Submit;
impl EventEmitter<Submit> for StickyInput {}

impl StickyInput {
    pub fn new(target: Target, host: Host, parent_focus: FocusHandle, placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        init(cx);
        let draft = cx.global::<StickyContentCache>().drafts.get(&(target.clone(), host)).cloned().unwrap_or_default();
        let field = cx.new(|cx| {
            let mut f = TextField::new(placeholder, cx);
            f.size = 12.5;
            f.line_height = 19.;
            f.set_text(&draft, cx);
            f
        });
        let focus = field.read(cx).focus_handle(cx);
        let mut subs = vec![cx.subscribe_in(&field, window, |input, f, ev: &TextFieldEvent, window, cx| {
            match ev {
                TextFieldEvent::Changed => {
                    let text = f.read(cx).query().into_owned();
                    let key = (input.target.clone(), input.host);
                    let drafts = &mut cx.global_mut::<StickyContentCache>().drafts;
                    if text.is_empty() { drafts.remove(&key); } else { drafts.insert(key, text); }
                }
                TextFieldEvent::Submit => cx.emit(Submit),
                TextFieldEvent::Cancel if !f.update(cx, |f, cx| f.cancel_composition(cx)) => window.focus(&input.parent_focus, cx),
                _ => {}
            }
            cx.notify();
        })];
        if host != Host::Desktop {
            let instance = window.window_handle().window_id();
            subs.push(cx.on_focus_in(&focus, window, move |_, _, cx| cx.defer(move |cx| {
                crate::sticky_note::preview_event(instance, Event::EditingChanged(true), cx);
            })));
            subs.push(cx.on_blur(&focus, window, move |_, _, cx| cx.defer(move |cx| {
                crate::sticky_note::preview_event(instance, Event::EditingChanged(false), cx);
            })));
        }
        Self { field, target, host, parent_focus, _subs: subs }
    }

    pub fn succeeded(&mut self, submitted: &str, cx: &mut Context<Self>) {
        if self.field.read(cx).text == submitted {
            self.field.update(cx, |f, cx| f.set_text("", cx));
            cx.global_mut::<StickyContentCache>().drafts.remove(&(self.target.clone(), self.host));
            cx.notify();
        }
    }
}

enum UndoAction {
    Toggle { block_ref: String, done: bool, prev_rem: Option<InlineReminder>, advanced: bool },
    Restore(fdl_core::tasks::DeletedBlock),
}
struct BoundUndo { doc_id: String, action: UndoAction, label: &'static str }

impl BoundUndo {
    fn run(self, cx: &mut App) -> anyhow::Result<()> {
        match self.action {
            UndoAction::Toggle { block_ref, done, prev_rem, advanced } => {
                if advanced {
                    reminder_service::set_item_reminder(&self.doc_id, &block_ref, prev_rem, cx).map(|_| ())
                } else {
                    reminder_service::toggle_todo(&self.doc_id, &block_ref, done, cx).map(|_| ())
                }
            }
            UndoAction::Restore(deleted) => reminder_service::restore_deleted_todo(&self.doc_id, deleted, cx).map(|_| ()),
        }
    }
}

pub struct StickyNoteBody {
    doc_id: String,
    input: Entity<StickyInput>,
    scroll: ListState,
    seen: u64,
    todo_mode: bool,
    /// When set to `(parent_pin, parent_label)`, submitting appends a child subtask under `parent_pin`.
    subtask_parent: Option<(String, String)>,
    undo: Option<BoundUndo>,
    undo_timer: Option<Task<()>>,
    error: Option<String>,
}

impl StickyNoteBody {
    pub fn new(doc_id: String, parent_focus: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::for_host(doc_id, Host::Desktop, parent_focus, window, cx)
    }

    pub fn for_host(doc_id: String, host: Host, parent_focus: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| StickyInput::new(Target::Note(Arc::from(doc_id.as_str())), host, parent_focus,
            tr("记一行内容，回车追加…", "Jot a line, press Enter…"), window, cx));
        cx.subscribe(&input, |v, _, _: &Submit, cx| v.submit(cx)).detach();
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        Self { doc_id, input, scroll: ListState::new(0, ListAlignment::Top, px(96.)), seen: 0,
            todo_mode: false, subtask_parent: None, undo: None, undo_timer: None, error: None }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).field.read(cx).text.clone();
        if raw.trim().is_empty() { return; }
        let id = self.doc_id.clone();
        let sub_parent = self.subtask_parent.as_ref().map(|(pin, _)| pin.clone());
        let todo = self.todo_mode && !raw.trim_start().starts_with("- [") && !raw.trim_start().starts_with("* [");
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let result = if let Some(parent_pin) = sub_parent {
                reminder_service::append_subtask(&id, &parent_pin, raw.trim(), cx).map(|_| ())
            } else if todo {
                reminder_service::append_todo_to_doc(&id, raw.trim(), cx).map(|_| ())
            } else {
                sticky_store::append_line_to_doc(&id, &raw, cx)
            };
            if let Some(this) = this.upgrade() {
                this.update(cx, |v, cx| {
                    v.error = result.err().map(|e| crate::settings::diagnostic(&e.to_string()));
                    if v.error.is_none() {
                        let was_sub = v.subtask_parent.is_some();
                        v.input.update(cx, |input, cx| input.succeeded(&raw, cx));
                        if !was_sub { v.scroll.scroll_to_end(); }
                    }
                    cx.notify();
                });
            }
        });
    }

    fn mutate_row(&mut self, previous: Option<(bool, Option<InlineReminder>)>, doc_id: String, block_ref: String, cx: &mut Context<Self>) {
        if block_ref.is_empty() { return; }
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let result = match previous {
                Some((done, prev_rem)) => reminder_service::toggle_todo(&doc_id, &block_ref, !done, cx).map(|r| {
                    let advanced = r.advanced_reminder.is_some();
                    let label = if advanced {
                        tr("已推进下期", "Advanced")
                    } else if r.done {
                        tr("已勾完", "Done")
                    } else {
                        tr("已取消", "Unchecked")
                    };
                    (label, UndoAction::Toggle { block_ref: r.new_ref, done, prev_rem, advanced })
                }),
                None => reminder_service::delete_todo_with_origin(&doc_id, &block_ref, cx)
                    .map(|b| (tr("已删除", "Deleted"), UndoAction::Restore(b))),
            };
            if let Some(this) = this.upgrade() {
                this.update(cx, |v, cx| {
                    match result {
                        Ok((label, action)) => {
                            v.error = None;
                            v.undo = Some(BoundUndo { doc_id, action, label });
                            v.undo_timer = Some(cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(Duration::from_secs(6)).await;
                                let _ = this.update(cx, |v, cx| { v.undo = None; cx.notify(); });
                            }));
                        }
                        Err(e) => v.error = Some(crate::settings::diagnostic(&e.to_string())),
                    }
                    cx.notify();
                });
            }
        });
    }

    fn run_undo(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.undo.take() else { return };
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let result = undo.run(cx);
            if let Some(this) = this.upgrade() {
                this.update(cx, |v, cx| { v.error = result.err().map(|e| crate::settings::diagnostic(&e.to_string())); cx.notify(); });
            }
        });
        cx.notify();
    }

    fn row(&self, ix: usize, cached: &CachedCard, cx: &mut Context<Self>) -> AnyElement {
        let (row, spans) = &cached.rows[ix];
        let dark = crate::theme::dark();
        let can_append = cached.can_append;
        let now_ms = crate::time::now_ms() as i64;
        let (rose_bg, rose_fg) = chip::colors(4);
        let indent = (row.depth.min(3) as f32) * 14.;
        let group_name = SharedString::from(format!("sc-r-{ix}"));
        let pin_del = row.pin.clone();
        let doc_id_row = self.doc_id.clone();

        let del_btn = (!pin_del.is_empty() && can_append).then(|| {
            let d_id = doc_id_row.clone();
            let p_ref = pin_del.clone();
            Button::ghost(("sc-del", ix))
                .sized(ButtonSize::Xs)
                .icon("x")
                .opacity(0.)
                .group_hover(group_name.clone(), |s| s.opacity(1.))
                .tip(tr("删除此行", "Delete line"), None)
                .on_click(cx.listener(move |v, _, _, cx| v.mutate_row(None, d_id.clone(), p_ref.clone(), cx)))
        });

        let d_dbl = doc_id_row.clone();
        let p_dbl = row.pin.clone();
        let on_dbl_jump = cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
            if ev.click_count >= 2 {
                let d = d_dbl.clone();
                let p = p_dbl.clone();
                cx.defer(move |cx| reminder_service::jump_to_item(d, p, cx));
            }
        });

        match &row.kind {
            CardRowKind::Divider => div().py(px(4.)).child(Separator::new()).into_any_element(),
            CardRowKind::Placeholder { icon: ic, label } => {
                let d_jump = doc_id_row.clone();
                let p_jump = row.pin.clone();
                div()
                    .id(("sc-ph", ix))
                    .ml(px(indent))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(7.))
                    .bg(color::muted())
                    .hover(|s| s.bg(color::accent_hover()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(color::muted_foreground())
                    .child(icon(ic, 13., color::muted_foreground()))
                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let d = d_jump.clone();
                        let p = p_jump.clone();
                        cx.defer(move |cx| reminder_service::jump_to_item(d, p, cx));
                    }))
                    .into_any_element()
            }
            CardRowKind::Code { lang } => {
                let code_bg = color::muted();
                div()
                    .id(("sc-code", ix))
                    .ml(px(indent))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(7.))
                    .bg(code_bg)
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .on_mouse_down(MouseButton::Left, on_dbl_jump)
                    .when(!lang.is_empty(), |d| {
                        d.child(div().text_size(px(10.5)).text_color(color::muted_foreground()).child(lang.clone()))
                    })
                    .child(
                        div()
                            .font_family(crate::theme::MONO_FONT)
                            .text_size(px(11.5))
                            .line_height(px(16.5))
                            .text_color(color::foreground())
                            .child(row.text.text.clone()),
                    )
                    .into_any_element()
            }
            CardRowKind::Todo { done, reminder } => {
                let done = *done;
                let reminder = *reminder;
                let (txt, hl) = spans[usize::from(dark)].clone();
                let d_chk = doc_id_row.clone();
                let p_chk = row.pin.clone();
                let p_sub = row.pin.clone();
                let sub_label: String = txt.chars().take(18).collect();
                let add_sub_btn = (!p_sub.is_empty() && can_append).then(|| {
                    Button::ghost(("sc-add-sub", ix))
                        .sized(ButtonSize::Xs)
                        .icon("plus")
                        .opacity(0.)
                        .group_hover(group_name.clone(), |s| s.opacity(1.))
                        .tip(tr("添加子任务", "Add subtask"), None)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |v, _, window, cx| {
                            v.subtask_parent = Some((p_sub.clone(), sub_label.clone()));
                            let fh = v.input.read(cx).field.read(cx).focus_handle(cx);
                            window.focus(&fh, cx);
                            cx.notify();
                        }))
                });
                let time_chip = (!done).then_some(reminder).flatten().map(|r| {
                    let (lbl, overdue) = crate::sticky_note::compact_time_label(r.expire, r.whole_day, now_ms);
                    if overdue {
                        div()
                            .flex_none()
                            .h(px(18.))
                            .px(px(6.))
                            .rounded_full()
                            .bg(rose_bg)
                            .flex()
                            .items_center()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rose_fg)
                            .child(lbl)
                    } else {
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(color::muted_foreground())
                            .child(lbl)
                    }
                });
                div()
                    .id(("sc-row", ix))
                    .group(group_name.clone())
                    .ml(px(indent))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .hover(|s| s.bg(color::accent_hover()))
                    .flex()
                    .items_start()
                    .gap(px(7.))
                    .on_mouse_down(MouseButton::Left, on_dbl_jump)
                    .child(
                        div()
                            .id(("sc-chk", ix))
                            .pt(px(2.))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.mutate_row(Some((done, reminder)), d_chk.clone(), p_chk.clone(), cx);
                    }))
                            .child(Checkbox::new(done)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .line_height(px(19.5))
                            .text_color(if done { color::muted_foreground() } else { color::foreground() })
                            .when(done, |d| d.line_through())
                            .child(StyledText::new(if txt.is_empty() { tr("（空）", "(Empty)").to_string() } else { txt }).with_highlights(hl)),
                    )
                    .children(time_chip)
                    .children(add_sub_btn)
                    .children(del_btn)
                    .into_any_element()
            }
            CardRowKind::Bullet => {
                let (txt, hl) = spans[usize::from(dark)].clone();
                let bullet = if row.depth % 2 == 0 { "•" } else { "◦" };
                div()
                    .id(("sc-row", ix))
                    .group(group_name.clone())
                    .ml(px(indent))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(7.))
                    .hover(|s| s.bg(color::accent_hover()))
                    .flex()
                    .items_start()
                    .gap(px(7.))
                    .on_mouse_down(MouseButton::Left, on_dbl_jump)
                    .child(div().w(px(12.)).flex_none().text_center().text_size(px(13.)).line_height(px(19.5)).text_color(color::muted_foreground()).child(bullet))
                    .child(div().flex_1().min_w_0().text_size(px(13.)).line_height(px(19.5)).text_color(color::foreground()).child(StyledText::new(txt).with_highlights(hl)))
                    .children(del_btn)
                    .into_any_element()
            }
            CardRowKind::Ordered(marker) => {
                let (txt, hl) = spans[usize::from(dark)].clone();
                div()
                    .id(("sc-row", ix))
                    .group(group_name.clone())
                    .ml(px(indent))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(7.))
                    .hover(|s| s.bg(color::accent_hover()))
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .on_mouse_down(MouseButton::Left, on_dbl_jump)
                    .child(div().min_w(px(16.)).flex_none().text_size(px(12.)).line_height(px(19.5)).text_color(color::muted_foreground()).child(marker.clone()))
                    .child(div().flex_1().min_w_0().text_size(px(13.)).line_height(px(19.5)).text_color(color::foreground()).child(StyledText::new(txt).with_highlights(hl)))
                    .children(del_btn)
                    .into_any_element()
            }
            CardRowKind::Heading(level) => {
                let (txt, hl) = spans[usize::from(dark)].clone();
                let sz = match level { 1 => 15., 2 => 14., _ => 13.5 };
                div()
                    .id(("sc-row", ix))
                    .group(group_name.clone())
                    .pt(px(if ix == 0 { 2. } else { 6. }))
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(7.))
                    .hover(|s| s.bg(color::accent_hover()))
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .on_mouse_down(MouseButton::Left, on_dbl_jump)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(sz))
                            .line_height(px(sz + 6.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color::foreground())
                            .child(StyledText::new(txt).with_highlights(hl)),
                    )
                    .children(del_btn)
                    .into_any_element()
            }
            CardRowKind::Quote => {
                let (txt, hl) = spans[usize::from(dark)].clone();
                div()
                    .id(("sc-row", ix))
                    .group(group_name.clone())
                    .ml(px(indent))
                    .pl(px(9.))
                    .pr(px(6.))
                    .py(px(3.))
                    .border_l_2()
                    .border_color(color::border())
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .on_mouse_down(MouseButton::Left, on_dbl_jump)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .line_height(px(18.5))
                            .text_color(color::muted_foreground())
                            .child(StyledText::new(txt).with_highlights(hl)),
                    )
                    .children(del_btn)
                    .into_any_element()
            }
            CardRowKind::Paragraph => {
                let (txt, hl) = spans[usize::from(dark)].clone();
                div()
                    .id(("sc-row", ix))
                    .group(group_name.clone())
                    .ml(px(indent))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(7.))
                    .hover(|s| s.bg(color::accent_hover()))
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .on_mouse_down(MouseButton::Left, on_dbl_jump)
                    .child(div().flex_1().min_w_0().text_size(px(13.)).line_height(px(19.5)).text_color(color::foreground()).child(StyledText::new(txt).with_highlights(hl)))
                    .children(del_btn)
                    .into_any_element()
            }
        }

    }
}

impl Render for StickyNoteBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = card(&self.doc_id, cx).unwrap_or_else(|| Rc::new(CachedCard::unavailable()));
        if self.seen != data.revision {
            let top = self.scroll.logical_scroll_top();
            self.scroll.reset(data.rows.len());
            if top.item_ix < data.rows.len() { self.scroll.scroll_to(top); }
            self.seen = data.revision;
        }
        let body = if data.rows.is_empty() {
            div().flex_1().p(px(14.)).text_size(px(12.)).text_color(color::muted_foreground()).child(
                data.error.clone().unwrap_or_else(|| tr("在下方快速记一行，支持 - 列表与待办", "Jot a line below — supports - lists and to-dos").into())
            ).into_any_element()
        } else {
            let data = data.clone();
            list(self.scroll.clone(), cx.processor(move |v, ix, _, cx| v.row(ix, &data, cx)))
                .flex_1().min_h_0().px(px(8.)).into_any_element()
        };
        let field = self.input.read(cx).field.clone();
        let focus = field.read(cx).is_focused(window);
        div().flex().flex_col().flex_1().min_h_0().overflow_hidden()
            .children(data.source.as_ref().map(|s|
                div().px(px(12.)).text_size(px(11.)).text_color(color::muted_foreground()).truncate().child(s.clone())))
            .child(body)
            .children(self.error.as_ref().map(|e| div().px(px(10.)).text_size(px(11.)).text_color(color::destructive()).child(e.clone())))
            .children(self.undo.as_ref().map(|u| div().px(px(10.)).flex().items_center().gap(px(5.)).text_size(px(12.))
                .child(u.label).child(Button::secondary("body-undo").sized(ButtonSize::Xs).label(tr("撤销", "Undo"))
                    .on_click(cx.listener(|v, _, _, cx| v.run_undo(cx))))))
            .children(self.subtask_parent.as_ref().map(|(_, lbl)| {
                div().px(px(10.)).pt(px(4.)).flex().items_center().justify_between().gap(px(6.))
                    .text_size(px(11.)).text_color(color::primary())
                    .child(div().truncate().child(format!("↳ {}：{lbl}", tr("子任务", "Subtask"))))
                    .child(Button::ghost("sticky-sub-cancel").sized(ButtonSize::Xs).icon("x")
                        .tip(tr("取消子任务模式", "Cancel subtask mode"), None)
                        .on_click(cx.listener(|v, _, _, cx| { v.subtask_parent = None; cx.notify(); })))
            }))
            .when(data.can_append, |d| d.child(div().p(px(8.)).flex_none().child(
                Field::new("sticky-body-input").sized(FieldSize::Sm).focused(focus)
                    .child(Button::ghost("sticky-body-todo-mode").sized(ButtonSize::Xs).selected(self.todo_mode || self.subtask_parent.is_some()).icon("check")
                        .tip(tr("记待办", "Add a to-do"), None)
                        .on_click(cx.listener(|v, _, _, cx| {
                            if v.subtask_parent.is_some() { v.subtask_parent = None; }
                            else { v.todo_mode = !v.todo_mode; }
                            cx.notify();
                        })))
                    .child(div().flex_1().min_w_0().child(field))
                    .child(Button::ghost("sticky-body-submit").sized(ButtonSize::Xs).label("↵")
                        .on_click(cx.listener(|v, _, _, cx| v.submit(cx))))
            )))
    }
}
#[cfg(test)]
mod tests {
    use super::{CardRowKind, build_light_highlights, flatten_card_blocks};
    use fdl_core::model::{Block, BlockKind, Document, Marks, RichText, Table};

    #[test]
    fn targeted_refresh_keeps_other_cached_revision_and_shared_reads() {
        use super::{CachedCard, StickyContentCache};
        use std::rc::Rc;
        let mut c = StickyContentCache::default();
        let old = c.insert("a", CachedCard { title: "original".into(), ..Default::default() });
        let b = c.insert("b", CachedCard::default());
        let preview = c.cards["a"].clone();
        let desktop = c.cards["a"].clone();
        assert!(Rc::ptr_eq(&preview, &desktop));
        let new = c.insert("a", CachedCard { title: "updated".into(), ..Default::default() });
        assert!(new.revision > old.revision);
        assert_eq!(preview.title, "original");
        assert_eq!(c.cards["a"].title, "updated");
        assert!(Rc::ptr_eq(&b, &c.cards["b"]));
        c.cards.remove("a");
        assert!(!c.cards.contains_key("a"));
        assert_eq!(preview.title, "original");
    }

    #[test]
    fn drafts_are_keyed_by_target_and_host() {
        use super::{Host, StickyContentCache, Target};
        use std::sync::Arc;
        let mut c = StickyContentCache::default();
        let a = Target::Note(Arc::from("a"));
        let b = Target::Note(Arc::from("b"));
        c.drafts.insert((a.clone(), Host::Desktop), "desktop".into());
        c.drafts.insert((a.clone(), Host::Preview), "preview a".into());
        c.drafts.insert((b.clone(), Host::Preview), "preview b".into());
        c.drafts.remove(&(b, Host::Preview));
        assert_eq!(c.drafts[&(a.clone(), Host::Desktop)], "desktop");
        assert_eq!(c.drafts[&(a, Host::Preview)], "preview a");
    }

    #[test]
    fn flatten_card_blocks_handles_lists_todos_and_heavy_placeholders() {
        let mut bullet = Block::new(BlockKind::Bullet, RichText::plain("父项"));
        bullet.children.push(Block::new(BlockKind::Todo { done: true }, RichText::plain("子待办")));
        let doc = Document {
            title: RichText::plain("测试便签"),
            blocks: vec![
                Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("今日重点")),
                bullet,
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("第一步")),
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("第二步")),
                Block::new(BlockKind::Table(Table { col_widths: vec![100.], header_rows: 1, header_col: false, caption: None, rows: vec![] }), RichText::default()),
            ],
            ..Default::default()
        };

        let rows = flatten_card_blocks(&doc);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].kind, CardRowKind::Heading(2));
        assert_eq!(rows[1].kind, CardRowKind::Bullet);
        assert_eq!(rows[1].depth, 0);
        assert!(matches!(rows[2].kind, CardRowKind::Todo { done: true, .. }));
        assert_eq!(rows[2].depth, 1);
        assert_eq!(rows[3].kind, CardRowKind::Ordered("1.".into()));
        assert_eq!(rows[4].kind, CardRowKind::Ordered("2.".into()));
        assert!(matches!(rows[5].kind, CardRowKind::Placeholder { icon: "doc-table", .. }));
        assert!(rows.iter().all(|r| !r.pin.is_empty()));
    }

    #[test]
    fn light_highlights_preserve_bold_and_code_offsets() {
        let mut rt = RichText::default();
        rt.push("  ", Marks::default());
        rt.push("重要", Marks { bold: true, ..Default::default() });
        rt.push(" ", Marks::default());
        rt.push("code()", Marks { code: true, ..Default::default() });
        let (txt, spans) = build_light_highlights(&rt, false, false);
        assert_eq!(txt, "重要 code()");
        assert_eq!(spans.len(), 2);
        assert_eq!(&txt[spans[0].0.clone()], "重要");
        assert!(spans[0].1.font_weight.is_some());
        assert_eq!(&txt[spans[1].0.clone()], "code()");
        assert!(spans[1].1.background_color.is_some());
    }
}

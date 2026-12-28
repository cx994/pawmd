//! Cross-document to-do & reminder indexing, natural date/duration parsing,
//! and atomic write-back primitives (toggle, repeat advancement, set/snooze reminder,
//! quick append) through `editor::Core`.

use anyhow::{Result, bail};
use std::collections::{BTreeMap, HashMap, HashSet};
use crate::block_ref;
use crate::editor::core::{Core, DropPlace, EditKind, Pos};
use crate::model::{Block, BlockId, BlockKind, Document, Inline, InlineKind, InlineReminder, RepeatRule, RichText, TodoReminderItem};
use crate::store::{Entry, Store};
use crate::tags;

pub const MINUTE_MS: i64 = 60_000;
pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 86_400_000;
pub const WEEK_MS: i64 = 7 * DAY_MS;

/// Task classification selector derived from `#tag` text (zero format lock-in).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum TaskCategory {
    #[default]
    Untagged,
    /// Canonical lowercase NFC tag key without leading `#` (e.g. `"工作"` or `"工作/产品"`).
    Tag(String),
}

impl TaskCategory {
    pub fn from_raw(raw: &str) -> Self {
        let k = tags::key(raw.trim().trim_matches(['/', '-']));
        if k.is_empty() { Self::Untagged } else { Self::Tag(k) }
    }

    pub fn tag_key(&self) -> Option<&str> {
        match self {
            Self::Untagged => None,
            Self::Tag(k) => Some(k.as_str()),
        }
    }

    pub fn stable_key(&self) -> String {
        match self {
            Self::Untagged => "untagged".into(),
            Self::Tag(k) => format!("tag:{k}"),
        }
    }

    pub fn matches_tags(&self, effective_tags: &[String]) -> bool {
        match self {
            Self::Untagged => effective_tags.is_empty(),
            Self::Tag(filter) => effective_tags.iter().any(|t| tags::matches(t, filter)),
        }
    }
}

/// Snapshot-scoped identity of a single task block across documents.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct TaskKey {
    pub top: String,
    pub doc_id: String,
    pub block_ref: String,
}

/// One deduplicated task or reminder block inside a `TaskForest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskNode {
    pub key: TaskKey,
    pub doc_title: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub text: String,
    pub is_todo: bool,
    pub done: bool,
    pub own_tags: Vec<String>,
    pub effective_tags: Vec<String>,
    pub reminders: Vec<InlineReminder>,
    pub earliest_reminder: Option<InlineReminder>,
}

/// Cross-document forest reconstructed from flat `TodoReminderItem` records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskForest {
    pub nodes: Vec<TaskNode>,
    pub roots: Vec<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TaskStatus {
    #[default]
    Pending,
    Done,
    Today,
    Upcoming,
    Overdue,
    All,
}

#[derive(Clone, Copy, Debug)]
pub struct TaskQuery<'a> {
    pub category: Option<&'a TaskCategory>,
    pub status: TaskStatus,
    pub now_ms: i64,
    /// GUI "Today" includes overdue items; CLI separates `today` and `overdue`.
    pub include_overdue_today: bool,
    /// When true, exclude non-todo paragraph reminders (used by category views/capsules).
    pub todos_only: bool,
}

/// One flattened row produced by `project_tasks` for virtualized list rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRow {
    pub node: usize,
    pub depth: usize,
    pub context_only: bool,
    pub done_children: usize,
    pub total_children: usize,
    pub hidden_matched_descendants: usize,
}

/// Aggregated statistics for one canonical category key across a `TaskForest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryStat {
    pub key: String,
    pub pending: usize,
    pub overdue: usize,
    pub today: usize,
    pub earliest: Option<InlineReminder>,
}

/// Removed block plus its original structural coordinates for lossless Undo.
#[derive(Clone, Debug, PartialEq)]
pub struct DeletedBlock {
    pub block: Block,
    pub parent_pin: Option<String>,
    pub index: usize,
    /// Pinned refs (captured right after hoisting) of direct children promoted into the
    /// parent sibling list when this block was deleted, so Undo can re-nest them.
    pub promoted_pins: Vec<String>,
}

/// Read-only snapshot of a single block inspected during multi-task batch preflight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchBlockInfo {
    pub id: BlockId,
    pub is_todo: bool,
    pub done: bool,
    pub is_code: bool,
    pub first_reminder: Option<InlineReminder>,
}

/// Build a deduplicated task forest from cross-document items, merging multiple
/// reminders on the same block into a single `TaskNode` and linking parent/child indices.
pub fn build_forest(items: &[TodoReminderItem]) -> TaskForest {
    let mut nodes: Vec<TaskNode> = Vec::new();
    let mut index_by_key: HashMap<TaskKey, usize> = HashMap::new();
    let mut parent_refs: Vec<Option<String>> = Vec::new();

    for it in items {
        let key = TaskKey { top: it.top.clone(), doc_id: it.doc_id.clone(), block_ref: it.block_ref.clone() };
        if let Some(&ix) = index_by_key.get(&key) {
            let node = &mut nodes[ix];
            if let Some(r) = it.reminder {
                if !node.reminders.contains(&r) {
                    node.reminders.push(r);
                }
                if node.earliest_reminder.is_none_or(|cur| r.expire < cur.expire) {
                    node.earliest_reminder = Some(r);
                }
            }
            continue;
        }
        let ix = nodes.len();
        index_by_key.insert(key.clone(), ix);
        parent_refs.push(it.context.parent_ref.clone());
        let reminders = it.reminder.into_iter().collect();
        nodes.push(TaskNode {
            key,
            doc_title: it.doc_title.clone(),
            parent: None,
            children: Vec::new(),
            text: it.text.clone(),
            is_todo: it.is_todo,
            done: it.done,
            own_tags: it.context.own_tags.clone(),
            effective_tags: it.context.effective_tags.clone(),
            reminders,
            earliest_reminder: it.reminder,
        });
    }

    let mut roots = Vec::new();
    for ix in 0..nodes.len() {
        let parent_ix = parent_refs[ix].as_ref().and_then(|pref| {
            let pkey = TaskKey {
                top: nodes[ix].key.top.clone(),
                doc_id: nodes[ix].key.doc_id.clone(),
                block_ref: pref.clone(),
            };
            index_by_key.get(&pkey).copied().filter(|&p| p != ix)
        });
        if let Some(p) = parent_ix {
            nodes[ix].parent = Some(p);
            nodes[p].children.push(ix);
        } else {
            roots.push(ix);
        }
    }
    TaskForest { nodes, roots }
}

fn node_matches_query(node: &TaskNode, q: &TaskQuery<'_>, today: i64) -> bool {
    if q.todos_only && !node.is_todo {
        return false;
    }
    if let Some(cat) = q.category && !cat.matches_tags(&node.effective_tags) {
        return false;
    }
    match q.status {
        TaskStatus::All => true,
        TaskStatus::Pending => !node.done,
        TaskStatus::Done => node.is_todo && node.done,
        TaskStatus::Overdue => !node.done && node.reminders.iter().any(|r| r.expire < q.now_ms),
        TaskStatus::Today => {
            !node.done && node.reminders.iter().any(|r| {
                let d = local_day(r.expire);
                if q.include_overdue_today { d <= today } else { d == today }
            })
        }
        TaskStatus::Upcoming => !node.done && node.reminders.iter().any(|r| local_day(r.expire) > today),
    }
}

/// Project a `TaskForest` into visible flattened rows matching `query`.
/// Returns `(rows, matched_count)` where `context_only` ancestors are excluded from `matched_count`.
pub fn project_tasks(
    forest: &TaskForest,
    query: &TaskQuery<'_>,
    collapsed: &HashSet<TaskKey>,
) -> (Vec<TaskRow>, usize) {
    let n = forest.nodes.len();
    if n == 0 {
        return (Vec::new(), 0);
    }
    let today = local_day(query.now_ms);
    let mut matched = vec![false; n];
    let mut include = vec![false; n];
    let mut matched_count = 0usize;

    for (ix, node) in forest.nodes.iter().enumerate() {
        if node_matches_query(node, query, today) {
            matched[ix] = true;
            matched_count += 1;
            let mut cur = Some(ix);
            while let Some(c) = cur {
                if include[c] {
                    break;
                }
                include[c] = true;
                cur = forest.nodes[c].parent;
            }
        }
    }

    // Earliest matched reminder inside each included subtree (for root ordering).
    fn subtree_earliest(
        ix: usize,
        forest: &TaskForest,
        matched: &[bool],
        include: &[bool],
        q: &TaskQuery<'_>,
        today: i64,
    ) -> i64 {
        let mut best = i64::MAX;
        if matched[ix] {
            for r in &forest.nodes[ix].reminders {
                let ok = match q.status {
                    TaskStatus::Today => {
                        let d = local_day(r.expire);
                        if q.include_overdue_today { d <= today } else { d == today }
                    }
                    TaskStatus::Overdue => r.expire < q.now_ms,
                    TaskStatus::Upcoming => local_day(r.expire) > today,
                    _ => true,
                };
                if ok {
                    best = best.min(r.expire);
                }
            }
        }
        for &ch in &forest.nodes[ix].children {
            if include[ch] {
                best = best.min(subtree_earliest(ch, forest, matched, include, q, today));
            }
        }
        best
    }

    fn count_matched_descendants(ix: usize, forest: &TaskForest, matched: &[bool], include: &[bool]) -> usize {
        let mut c = 0;
        for &ch in &forest.nodes[ix].children {
            if !include[ch] { continue; }
            if matched[ch] { c += 1; }
            c += count_matched_descendants(ch, forest, matched, include);
        }
        c
    }

    let mut roots: Vec<(i64, usize)> = forest.roots.iter()
        .copied()
        .filter(|&r| include[r])
        .map(|r| (subtree_earliest(r, forest, &matched, &include, query, today), r))
        .collect();
    roots.sort_by(|&(ea, a), &(eb, b)| {
        ea.cmp(&eb)
            .then_with(|| forest.nodes[a].doc_title.cmp(&forest.nodes[b].doc_title))
            .then_with(|| block_ref_order(&forest.nodes[a].key.block_ref).cmp(&block_ref_order(&forest.nodes[b].key.block_ref)))
    });

    fn emit(
        ix: usize,
        depth: usize,
        forest: &TaskForest,
        matched: &[bool],
        include: &[bool],
        collapsed: &HashSet<TaskKey>,
        out: &mut Vec<TaskRow>,
    ) {
        let node = &forest.nodes[ix];
        let mut done_children = 0usize;
        let mut total_children = 0usize;
        for &ch in &node.children {
            if forest.nodes[ch].is_todo {
                total_children += 1;
                if forest.nodes[ch].done {
                    done_children += 1;
                }
            }
        }
        let is_collapsed = collapsed.contains(&node.key);
        let hidden_matched_descendants = if is_collapsed {
            count_matched_descendants(ix, forest, matched, include)
        } else {
            0
        };
        out.push(TaskRow {
            node: ix,
            depth,
            context_only: !matched[ix],
            done_children,
            total_children,
            hidden_matched_descendants,
        });
        if !is_collapsed {
            for &ch in &node.children {
                if include[ch] {
                    emit(ch, depth + 1, forest, matched, include, collapsed, out);
                }
            }
        }
    }

    let mut rows = Vec::new();
    for (_, r) in roots {
        emit(r, 0, forest, &matched, &include, collapsed, &mut rows);
    }
    (rows, matched_count)
}

/// Summarize pending tasks per canonical category (rolling up descendants into parent
/// categories without double-counting multi-tagged tasks) plus the untagged pending count.
pub fn category_catalog(forest: &TaskForest, now_ms: i64) -> (Vec<CategoryStat>, usize) {
    let today = local_day(now_ms);
    let mut map: BTreeMap<String, CategoryStat> = BTreeMap::new();
    let mut untagged_pending = 0usize;

    for node in &forest.nodes {
        if !node.is_todo || node.done {
            continue;
        }
        let is_overdue = node.reminders.iter().any(|r| r.expire < now_ms);
        let is_today = node.reminders.iter().any(|r| local_day(r.expire) <= today);
        if node.effective_tags.is_empty() {
            untagged_pending += 1;
            continue;
        }
        // Deduplicate ancestors per task so `#work/a #work/b` counts once under `work`.
        let mut seen_for_node: HashSet<&str> = HashSet::new();
        for t in &node.effective_tags {
            for k in tags::ancestors(t).chain([t.as_str()]) {
                if !seen_for_node.insert(k) { continue; }
                let stat = map.entry(k.to_string()).or_insert_with(|| CategoryStat {
                    key: k.to_string(),
                    pending: 0,
                    overdue: 0,
                    today: 0,
                    earliest: None,
                });
                stat.pending += 1;
                if is_overdue { stat.overdue += 1; }
                if is_today { stat.today += 1; }
                if let Some(r) = node.earliest_reminder
                    && stat.earliest.is_none_or(|cur| r.expire < cur.expire)
                {
                    stat.earliest = Some(r);
                }
            }
        }
    }

    let mut list: Vec<CategoryStat> = map.into_values().collect();
    list.sort_by(|a, b| b.pending.cmp(&a.pending).then_with(|| a.key.cmp(&b.key)));
    (list, untagged_pending)
}

/// Append `#<tag>` to `text` when `category` is `TaskCategory::Tag` and `text` does not
/// already carry that tag (or a more specific descendant tag). Call AFTER `extract_natural_reminder`.
pub fn ensure_category_tag(text: &str, category: &TaskCategory) -> String {
    let trimmed = text.trim();
    let Some(target) = category.tag_key() else {
        return trimmed.to_string();
    };
    let rt = RichText::plain(trimmed);
    let already_covered = tags::scan(&rt).into_iter().any(|r| {
        let shown = rt.text[r].trim_start_matches(tags::HASHES).trim_matches(['/', '-']);
        tags::matches(&tags::key(shown), target)
    });
    if already_covered {
        trimmed.to_string()
    } else if trimmed.is_empty() {
        format!("#{target}")
    } else {
        format!("{trimmed} #{target}")
    }
}

/// Remove redundant `#active_tag` tokens from a display summary string without mutating source text.
pub fn strip_redundant_category_tag(text: &str, active_tag: Option<&str>) -> String {
    let Some(active) = active_tag else {
        return text.to_string();
    };
    let rt = RichText::plain(text);
    let ranges = tags::scan(&rt);
    if ranges.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for r in ranges {
        let shown = text[r.clone()].trim_start_matches(tags::HASHES).trim_matches(['/', '-']);
        if tags::key(shown) == active {
            out.push_str(&text[cursor..r.start]);
            cursor = r.end;
        }
    }
    out.push_str(&text[cursor..]);
    let cleaned = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() { text.to_string() } else { cleaned }
}

/// Collect all cross-document to-dos and reminders from listed library entries.
pub fn collect(entries: &[Entry]) -> Vec<TodoReminderItem> {
    let mut out = Vec::new();
    for e in entries {
        if e.meta.folder.is_some() { continue; }
        out.extend(e.todo_items());
    }
    out
}

/// Local day number of `ms` (unix ms).
pub fn local_day(ms: i64) -> i64 {
    (ms + crate::time::local_offset() * 1000).div_euclid(DAY_MS)
}

/// Local midnight (unix ms) of the day containing `ms`.
pub fn local_day_start(ms: i64) -> i64 {
    local_day(ms) * DAY_MS - crate::time::local_offset() * 1000
}

/// Parse a compact duration like `30s`, `5m`, `15m`, `15m后`, `30分钟后`, `1h`, `2d`, `1w` (optional leading `+`).
pub fn parse_duration_ms(s: &str) -> Option<i64> {
    let s = s.trim().trim_start_matches('+').trim_end_matches('后').to_ascii_lowercase();
    let (digits, unit) = if let Some(n) = s.strip_suffix("ms") { (n, 1i64) }
    else if let Some(n) = s.strip_suffix("分钟") { (n, MINUTE_MS) }
    else if let Some(n) = s.strip_suffix("小时") { (n, HOUR_MS) }
    else if let Some(n) = s.strip_suffix("min") { (n, MINUTE_MS) }
    else if let Some(n) = s.strip_suffix('m') { (n, MINUTE_MS) }
    else if let Some(n) = s.strip_suffix("hr") { (n, HOUR_MS) }
    else if let Some(n) = s.strip_suffix('h') { (n, HOUR_MS) }
    else if let Some(n) = s.strip_suffix('d') { (n, DAY_MS) }
    else if let Some(n) = s.strip_suffix('w') { (n, WEEK_MS) }
    else { (s.strip_suffix('s')?, 1000) };
    let n: i64 = digits.trim().parse().ok()?;
    (n > 0).then(|| n.checked_mul(unit)).flatten()
}

/// Parse `HH:mm` or `HH:mm:ss` (supporting full-width colon `：`), returning `(hour, min, sec)`.
fn parse_hms(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().replace('：', ":");
    let mut it = s.split(':');
    let h: u32 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let sec: u32 = match it.next() {
        Some(x) => x.parse().ok()?,
        None => 0,
    };
    if it.next().is_some() || h > 23 || m > 59 || sec > 59 { return None; }
    Some((h, m, sec))
}

/// Parse a date/time input for CLI, MCP or sticky-note quick entry:
/// - `2026-12-06 15:00` / `2026-12-06T15:00` / `2026/12/06 15:00:30` -> timed
/// - `2026-12-06` -> whole-day (23:59:59 local)
/// - `15:00` -> today at 15:00 local
/// - `今天 15:00` / `today 15:00` / `明天 9:00` / `tomorrow 09:00` / `后天 10:00`
/// - `今天` / `today` / `明天` / `tomorrow` / `后天` -> whole-day
/// - `+15m` / `15m` / `in 15m` / `+2h` / `+1d` -> relative to `now_ms`
///
/// Returns `(expire_ms, whole_day)`.
pub fn parse_datetime_input(s: &str, now_ms: i64) -> Option<(i64, bool)> {
    let raw = s.trim();
    if raw.is_empty() { return None; }
    let low = raw.to_ascii_lowercase();
    if let Some(rest) = low.strip_prefix("in ") && let Some(delta) = parse_duration_ms(rest) {
        return Some((now_ms + delta, false));
    }
    if (raw.starts_with('+') || raw.chars().next().is_some_and(|c| c.is_ascii_digit()))
        && !raw.contains(['-', '/', ':'])
        && let Some(delta) = parse_duration_ms(raw)
    {
        return Some((now_ms + delta, false));
    }
    if let Some((h, m, sec)) = parse_hms(raw) {
        let base = local_day_start(now_ms);
        return Some((base + (i64::from(h) * 3600 + i64::from(m) * 60 + i64::from(sec)) * 1000, false));
    }
    let rel_day = |word: &str| -> Option<(i64, bool)> {
        match word {
            "今天" | "today" => Some((0, false)),
            "今晚" | "tonight" => Some((0, true)),
            "明天" | "tomorrow" => Some((1, false)),
            "后天" => Some((2, false)),
            _ => None,
        }
    };
    let parts: Vec<&str> = raw.split_whitespace().collect();
    if let Some(&first) = parts.first() && let Some((offset_days, evening)) = rel_day(&first.to_ascii_lowercase()) {
        let day_ms = local_day_start(now_ms) + offset_days * DAY_MS;
        return match parts.get(1) {
            None => if evening {
                Some((day_ms + 20 * HOUR_MS, false))
            } else {
                Some((day_ms + DAY_MS - 1000, true))
            },
            Some(time_s) if parts.len() == 2 => {
                let (mut h, m, sec) = parse_hms(time_s)?;
                if evening && h < 12 { h += 12; }
                Some((day_ms + (i64::from(h) * 3600 + i64::from(m) * 60 + i64::from(sec)) * 1000, false))
            }
            _ => None,
        };
    }
    let has_time = raw.contains(':');
    let secs = crate::time::parse_date(raw)? as i64;
    if has_time {
        Some((secs * 1000, false))
    } else {
        Some(((secs + 86_399) * 1000, true))
    }
}

/// Build an `InlineReminder` from `(expire, whole_day)` plus optional `notify_before_ms` and `repeat`.
pub fn make_reminder(expire: i64, whole_day: bool, notify_before_ms: Option<i64>, repeat: Option<RepeatRule>) -> InlineReminder {
    let base = InlineReminder::default_notify(expire, whole_day);
    let notify = base - notify_before_ms.unwrap_or(0);
    InlineReminder { expire, notify, should_notify: true, whole_day, repeat }
}

/// Extract a leading or trailing natural time token from quick-add text, e.g.
/// `"18:30 发会议纪要"` / `"开会 15:00"` -> `("开会", Some(...))`,
/// `"明天 9:00 交周报"` / `"交周报 明天 9:00"` -> `("交周报", Some(...))`.
/// Leaves explicit `(@...)` intact so `md_inline` parses it.
pub fn extract_natural_reminder(text: &str, now_ms: i64) -> (String, Option<InlineReminder>) {
    let trimmed = text.trim();
    if trimmed.contains("(@") {
        return (trimmed.to_string(), None);
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    let looks_single_time = |tok: &str| -> bool {
        tok.contains(':')
            || tok.contains('：')
            || tok.ends_with('后')
            || tok.starts_with('+')
            || matches!(tok.to_ascii_lowercase().as_str(), "今天" | "today" | "今晚" | "tonight" | "明天" | "tomorrow" | "后天")
    };
    if words.len() >= 3 {
        let head2 = format!("{} {}", words[0], words[1]);
        if let Some((expire, whole_day)) = parse_datetime_input(&head2, now_ms) {
            let rest = words[2..].join(" ");
            if !rest.is_empty() {
                return (rest, Some(make_reminder(expire, whole_day, None, None)));
            }
        }
    }
    if words.len() >= 2 && looks_single_time(words[0])
        && let Some((expire, whole_day)) = parse_datetime_input(words[0], now_ms)
    {
        let rest = words[1..].join(" ");
        if !rest.is_empty() {
            return (rest, Some(make_reminder(expire, whole_day, None, None)));
        }
    }
    if words.len() >= 3 {
        let tail2 = format!("{} {}", words[words.len() - 2], words[words.len() - 1]);
        if let Some((expire, whole_day)) = parse_datetime_input(&tail2, now_ms) {
            let head = words[..words.len() - 2].join(" ");
            if !head.is_empty() {
                return (head, Some(make_reminder(expire, whole_day, None, None)));
            }
        }
    }
    if words.len() >= 2 {
        let last = words[words.len() - 1];
        if looks_single_time(last)
            && let Some((expire, whole_day)) = parse_datetime_input(last, now_ms)
        {
            let head = words[..words.len() - 1].join(" ");
            if !head.is_empty() {
                return (head, Some(make_reminder(expire, whole_day, None, None)));
            }
        }
    }
    (trimmed.to_string(), None)
}

/// Outcome of toggling a to-do block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoMutateResult {
    pub new_ref: String,
    pub done: bool,
    pub advanced_reminder: Option<InlineReminder>,
}

/// Find the byte offset of the first `InlineKind::Reminder` inside `block`.
fn first_reminder_offset(block: &Block) -> Option<(usize, InlineReminder)> {
    reminder_offset_matching(block, None)
}

fn reminder_offset_matching(block: &Block, target_expire: Option<i64>) -> Option<(usize, InlineReminder)> {
    let mut first = None;
    for (range, marks) in block.text.spans() {
        if let Some(r) = marks.inline.as_ref().and_then(Inline::reminder) {
            if first.is_none() { first = Some((range.start, *r)); }
            if target_expire.is_none_or(|t| r.expire == t) {
                return Some((range.start, *r));
            }
        }
    }
    first
}

/// Inspect a block by pinned ref without mutating `doc` (used for cross-document batch preflight).
pub fn inspect_batch_block(doc: &Document, pin: &str) -> Result<BatchBlockInfo> {
    let Some(id) = block_ref::locate(doc, pin) else {
        bail!("找不到块 {pin}：文档可能已被修改");
    };
    fn find(blocks: &[Block], id: BlockId) -> Option<&Block> {
        for b in blocks {
            if b.id == id { return Some(b); }
            if let Some(found) = find(&b.children, id) { return Some(found); }
        }
        None
    }
    let Some(b) = find(&doc.blocks, id) else { bail!("找不到块 {pin}") };
    let (is_todo, done) = match b.kind {
        BlockKind::Todo { done } => (true, done),
        _ => (false, false),
    };
    Ok(BatchBlockInfo {
        id,
        is_todo,
        done,
        is_code: matches!(b.kind, BlockKind::Code { .. }),
        first_reminder: first_reminder_offset(b).map(|(_, r)| r),
    })
}

/// Apply an inline reminder update (set, replace, or remove) directly to `t` without checkpointing.
fn apply_reminder_to_text(t: &mut RichText, existing_off: Option<usize>, reminder: Option<InlineReminder>) {
    match (existing_off, reminder) {
        (Some(off), Some(r)) => {
            let obj = crate::docxml::to_inline(InlineKind::Reminder(r));
            t.update_marks(off..off + crate::editor::core::EQUATION.len(), |m| m.inline = Some(obj.clone()));
        }
        (Some(off), None) => {
            let end = (off + '\u{fffc}'.len_utf8()).min(t.len());
            let start = if end == t.len() && off > 0 && t.text.as_bytes()[off - 1] == b' ' { off - 1 } else { off };
            t.replace(start..end, &RichText::default());
        }
        (None, Some(r)) => {
            if !t.text.is_empty() && !t.text.ends_with(' ') {
                t.push(" ", crate::model::Marks::default());
            }
            let mut marks = t.marks_at(t.len());
            marks.inline = Some(crate::docxml::to_inline(InlineKind::Reminder(r)));
            t.push(crate::editor::core::EQUATION, marks);
        }
        (None, None) => {}
    }
}

/// Atomically toggle multiple to-do blocks in-place on a live `Core` under a single undo step.
/// Resolves and validates ALL pins up front; fails closed with zero mutations if any pin is stale
/// or points to a non-todo block.
pub fn set_todos_done_in_core(core: &mut Core, pins: &[String], done: bool) -> Result<Vec<TodoMutateResult>> {
    if pins.is_empty() {
        return Ok(Vec::new());
    }
    struct Plan {
        pin: String,
        id: BlockId,
        advanced: Option<(usize, InlineReminder)>,
        final_done: bool,
        need_toggle: bool,
    }
    let mut plan = Vec::with_capacity(pins.len());
    for pin in pins {
        let Some(id) = block_ref::locate(&core.doc, pin) else {
            bail!("找不到块 {pin}：文档可能已被修改");
        };
        let Some(b) = core.block(id) else { bail!("找不到块 {pin}") };
        let BlockKind::Todo { done: cur } = b.kind else {
            bail!("块 {pin} 不是待办任务");
        };
        let advanced = if done
            && let Some((off, rem)) = first_reminder_offset(b)
            && let Some(next) = rem.advance()
        {
            Some((off, next))
        } else {
            None
        };
        let final_done = if advanced.is_some() { false } else { done };
        let need_toggle = cur != final_done;
        plan.push(Plan { pin: pin.clone(), id, advanced, final_done, need_toggle });
    }
    if plan.iter().any(|p| p.advanced.is_some() || p.need_toggle) {
        core.checkpoint(EditKind::Other);
        core.break_coalescing();
        let mut applied = HashSet::new();
        for p in &plan {
            if !applied.insert(p.id) { continue; }
            if let Some((off, next)) = p.advanced {
                let obj = crate::docxml::to_inline(InlineKind::Reminder(next));
                if let Some(t) = core.text_mut(p.id) {
                    t.update_marks(off..off + crate::editor::core::EQUATION.len(), |m| m.inline = Some(obj.clone()));
                }
            }
            if p.need_toggle && let Some(blk) = core.block_mut(p.id) {
                blk.kind = BlockKind::Todo { done: p.final_done };
            }
        }
        core.fix_selection();
    }
    Ok(plan
        .into_iter()
        .map(|p| TodoMutateResult {
            new_ref: block_ref::pin_of(&core.doc, p.id).unwrap_or(p.pin),
            done: p.final_done,
            advanced_reminder: p.advanced.map(|(_, r)| r),
        })
        .collect())
}

/// Atomically toggle multiple to-do blocks in `doc`, resolving all pins up front.
pub fn set_todos_done(doc: &mut Document, pins: &[String], done: bool) -> Result<Vec<TodoMutateResult>> {
    let mut core = Core::new(doc.clone());
    let res = set_todos_done_in_core(&mut core, pins, done)?;
    *doc = core.doc;
    Ok(res)
}

/// Load `doc_id` from `store`, atomically toggle multiple to-dos, and save.
pub fn store_set_todos_done(store: &mut Store, doc_id: &str, pins: &[String], done: bool) -> Result<Vec<TodoMutateResult>> {
    let mut doc = store.load(doc_id)?;
    let res = set_todos_done(&mut doc, pins, done)?;
    store.save(doc_id, &doc)?;
    Ok(res)
}

/// Atomically restore `(pin, done, reminder)` states for multiple to-dos under a single undo step.
/// Used by cross-document batch toggle Undo to restore exact prior `done` & repeating-reminder values.
pub fn restore_todos_state_in_core(core: &mut Core, states: &[(String, bool, Option<InlineReminder>)]) -> Result<Vec<String>> {
    if states.is_empty() {
        return Ok(Vec::new());
    }
    let mut plan = Vec::with_capacity(states.len());
    for (pin, done, rem) in states {
        let Some(id) = block_ref::locate(&core.doc, pin) else {
            bail!("找不到块 {pin}：文档可能已被修改");
        };
        let Some(b) = core.block(id) else { bail!("找不到块 {pin}") };
        if !matches!(b.kind, BlockKind::Todo { .. }) {
            bail!("块 {pin} 不是待办任务");
        }
        let existing_off = first_reminder_offset(b).map(|(off, _)| off);
        plan.push((pin.clone(), id, *done, existing_off, *rem));
    }
    core.checkpoint(EditKind::Other);
    core.break_coalescing();
    let mut applied = HashSet::new();
    for (_, id, done, existing_off, rem) in &plan {
        if !applied.insert(*id) { continue; }
        if let Some(t) = core.text_mut(*id) {
            apply_reminder_to_text(t, *existing_off, *rem);
        }
        if let Some(blk) = core.block_mut(*id) {
            blk.kind = BlockKind::Todo { done: *done };
        }
    }
    core.fix_selection();
    Ok(plan.into_iter().map(|(pin, id, ..)| block_ref::pin_of(&core.doc, id).unwrap_or(pin)).collect())
}

/// Atomically restore `(pin, done, reminder)` states for multiple to-dos in `doc`.
pub fn restore_todos_state(doc: &mut Document, states: &[(String, bool, Option<InlineReminder>)]) -> Result<Vec<String>> {
    let mut core = Core::new(doc.clone());
    let res = restore_todos_state_in_core(&mut core, states)?;
    *doc = core.doc;
    Ok(res)
}

/// Load `doc_id` from `store`, atomically restore multiple to-dos' `(done, reminder)` states, and save.
pub fn store_restore_todos_state(store: &mut Store, doc_id: &str, states: &[(String, bool, Option<InlineReminder>)]) -> Result<Vec<String>> {
    let mut doc = store.load(doc_id)?;
    let res = restore_todos_state(&mut doc, states)?;
    store.save(doc_id, &doc)?;
    Ok(res)
}

/// Toggle a to-do block in-place on a live `Core`, preserving undo history and `BlockId`s.
/// When `done == true` and the block carries a repeating reminder, the reminder
/// advances to its next occurrence and the to-do remains unchecked (`done: false`).
pub fn set_todo_done_in_core(core: &mut Core, pin: &str, done: bool) -> Result<TodoMutateResult> {
    let mut res = set_todos_done_in_core(core, &[pin.to_string()], done)?;
    Ok(res.pop().expect("single todo result"))
}

/// Toggle a to-do block by pinned ref (`#3.1~k7f2`).
/// When `done == true` and the block carries a repeating reminder, the reminder
/// advances to its next occurrence and the to-do remains unchecked (`done: false`).
pub fn set_todo_done(doc: &mut Document, pin: &str, done: bool) -> Result<TodoMutateResult> {
    let mut core = Core::new(doc.clone());
    let res = set_todo_done_in_core(&mut core, pin, done)?;
    *doc = core.doc;
    Ok(res)
}

/// Set, replace, or remove (`None`) the inline reminder on `pin` in-place on a live `Core`.
pub fn set_block_reminder_in_core(core: &mut Core, pin: &str, reminder: Option<InlineReminder>) -> Result<String> {
    let Some(id) = block_ref::locate(&core.doc, pin) else {
        bail!("找不到块 {pin}：文档可能已被修改");
    };
    let Some(b) = core.block(id).cloned() else { bail!("找不到块 {pin}") };
    if matches!(b.kind, BlockKind::Code { .. }) {
        bail!("代码块不支持日期提醒");
    }
    match (first_reminder_offset(&b), reminder) {
        (Some((off, _)), Some(r)) => {
            core.set_reminder(Pos::new(id, off), &r);
        }
        (Some((off, _)), None) => {
            core.checkpoint(EditKind::Other);
            core.break_coalescing();
            if let Some(t) = core.text_mut(id) {
                let end = (off + '\u{fffc}'.len_utf8()).min(t.len());
                t.replace(off..end, &RichText::default());
            }
            core.fix_selection();
        }
        (None, Some(r)) => {
            core.checkpoint(EditKind::Other);
            core.break_coalescing();
            if let Some(t) = core.text_mut(id) {
                if !t.text.is_empty() && !t.text.ends_with(' ') {
                    t.push(" ", crate::model::Marks::default());
                }
                let mut marks = t.marks_at(t.len());
                marks.inline = Some(crate::docxml::to_inline(InlineKind::Reminder(r)));
                t.push(crate::editor::core::EQUATION, marks);
            }
            core.fix_selection();
        }
        (None, None) => {}
    }
    Ok(block_ref::pin_of(&core.doc, id).unwrap_or_else(|| pin.to_string()))
}

/// Set, replace, or remove (`None`) the inline reminder on the block located by `pin`.
pub fn set_block_reminder(doc: &mut Document, pin: &str, reminder: Option<InlineReminder>) -> Result<String> {
    let mut core = Core::new(doc.clone());
    let new_ref = set_block_reminder_in_core(&mut core, pin, reminder)?;
    *doc = core.doc;
    Ok(new_ref)
}

/// Snooze the inline reminder on `pin` in-place on a live `Core` to `new_notify_ms` (unix ms).
pub fn snooze_block_reminder_in_core(core: &mut Core, pin: &str, new_notify_ms: i64) -> Result<(String, InlineReminder)> {
    let Some(id) = block_ref::locate(&core.doc, pin) else {
        bail!("找不到块 {pin}：文档可能已被修改");
    };
    let Some(b) = core.block(id).cloned() else { bail!("找不到块 {pin}") };
    let Some((off, mut rem)) = first_reminder_offset(&b) else {
        bail!("块 {pin} 没有日期提醒");
    };
    rem.notify = new_notify_ms;
    rem.should_notify = true;
    core.set_reminder(Pos::new(id, off), &rem);
    let new_ref = block_ref::pin_of(&core.doc, id).unwrap_or_else(|| pin.to_string());
    Ok((new_ref, rem))
}

/// Snooze (or set/reschedule when `use_set_reminder == true`, including untimed to-dos)
/// inline reminders on multiple blocks in-place on a live `Core` under a single undo step.
/// Resolves and validates ALL pins up front; fails closed with zero mutations on any error.
pub fn snooze_blocks_reminder_in_core(
    core: &mut Core,
    pins: &[String],
    target_ms: i64,
    use_set_reminder: bool,
) -> Result<Vec<String>> {
    if pins.is_empty() {
        return Ok(Vec::new());
    }
    let mut plan = Vec::with_capacity(pins.len());
    for pin in pins {
        let Some(id) = block_ref::locate(&core.doc, pin) else {
            bail!("找不到块 {pin}：文档可能已被修改");
        };
        let Some(b) = core.block(id) else { bail!("找不到块 {pin}") };
        if matches!(b.kind, BlockKind::Code { .. }) {
            bail!("代码块不支持日期提醒");
        }
        let existing = first_reminder_offset(b);
        let (existing_off, next_rem) = if use_set_reminder {
            let (off, prev) = match existing {
                Some((off, r)) => (Some(off), Some(r)),
                None => (None, None),
            };
            let rem = make_reminder(
                target_ms,
                false,
                prev.map(|r| (r.expire - r.notify).max(0)),
                prev.and_then(|r| r.repeat),
            );
            (off, rem)
        } else {
            let Some((off, mut rem)) = existing else {
                bail!("块 {pin} 没有日期提醒");
            };
            rem.notify = target_ms;
            rem.should_notify = true;
            (Some(off), rem)
        };
        plan.push((pin.clone(), id, existing_off, next_rem));
    }
    core.checkpoint(EditKind::Other);
    core.break_coalescing();
    let mut applied = HashSet::new();
    for (_, id, existing_off, next_rem) in &plan {
        if !applied.insert(*id) { continue; }
        if let Some(t) = core.text_mut(*id) {
            apply_reminder_to_text(t, *existing_off, Some(*next_rem));
        }
    }
    core.fix_selection();
    Ok(plan.into_iter().map(|(pin, id, ..)| block_ref::pin_of(&core.doc, id).unwrap_or(pin)).collect())
}

/// Snooze (or set/reschedule when `use_set_reminder == true`) reminders on multiple blocks in `doc`.
pub fn snooze_blocks_reminder(
    doc: &mut Document,
    pins: &[String],
    target_ms: i64,
    use_set_reminder: bool,
) -> Result<Vec<String>> {
    let mut core = Core::new(doc.clone());
    let refs = snooze_blocks_reminder_in_core(&mut core, pins, target_ms, use_set_reminder)?;
    *doc = core.doc;
    Ok(refs)
}

/// Load `doc_id` from `store`, atomically snooze/reschedule reminders on multiple blocks, and save.
pub fn store_snooze_blocks_reminder(
    store: &mut Store,
    doc_id: &str,
    pins: &[String],
    target_ms: i64,
    use_set_reminder: bool,
) -> Result<Vec<String>> {
    let mut doc = store.load(doc_id)?;
    let refs = snooze_blocks_reminder(&mut doc, pins, target_ms, use_set_reminder)?;
    store.save(doc_id, &doc)?;
    Ok(refs)
}

/// Atomically set, replace, or remove (`None`) inline reminders on multiple blocks under a single undo step.
pub fn set_blocks_reminder_in_core(core: &mut Core, updates: &[(String, Option<InlineReminder>)]) -> Result<Vec<String>> {
    if updates.is_empty() {
        return Ok(Vec::new());
    }
    let mut plan = Vec::with_capacity(updates.len());
    for (pin, reminder) in updates {
        let Some(id) = block_ref::locate(&core.doc, pin) else {
            bail!("找不到块 {pin}：文档可能已被修改");
        };
        let Some(b) = core.block(id) else { bail!("找不到块 {pin}") };
        if matches!(b.kind, BlockKind::Code { .. }) {
            bail!("代码块不支持日期提醒");
        }
        let existing_off = first_reminder_offset(b).map(|(off, _)| off);
        plan.push((pin.clone(), id, existing_off, *reminder));
    }
    if plan.iter().any(|(_, _, off, rem)| off.is_some() || rem.is_some()) {
        core.checkpoint(EditKind::Other);
        core.break_coalescing();
        let mut applied = HashSet::new();
        for (_, id, existing_off, rem) in &plan {
            if !applied.insert(*id) { continue; }
            if let Some(t) = core.text_mut(*id) {
                apply_reminder_to_text(t, *existing_off, *rem);
            }
        }
        core.fix_selection();
    }
    Ok(plan.into_iter().map(|(pin, id, ..)| block_ref::pin_of(&core.doc, id).unwrap_or(pin)).collect())
}

/// Atomically set, replace, or remove reminders on multiple blocks in `doc`.
pub fn set_blocks_reminder(doc: &mut Document, updates: &[(String, Option<InlineReminder>)]) -> Result<Vec<String>> {
    let mut core = Core::new(doc.clone());
    let refs = set_blocks_reminder_in_core(&mut core, updates)?;
    *doc = core.doc;
    Ok(refs)
}

/// Load `doc_id` from `store`, atomically update reminders on multiple blocks, and save.
pub fn store_set_blocks_reminder(store: &mut Store, doc_id: &str, updates: &[(String, Option<InlineReminder>)]) -> Result<Vec<String>> {
    let mut doc = store.load(doc_id)?;
    let refs = set_blocks_reminder(&mut doc, updates)?;
    store.save(doc_id, &doc)?;
    Ok(refs)
}

/// Snooze the inline reminder on the block located by `pin` to `new_notify_ms` (unix ms).
pub fn snooze_block_reminder(doc: &mut Document, pin: &str, new_notify_ms: i64) -> Result<(String, InlineReminder)> {
    let mut core = Core::new(doc.clone());
    let res = snooze_block_reminder_in_core(&mut core, pin, new_notify_ms)?;
    *doc = core.doc;
    Ok(res)
}

fn build_todo_block(text: &str, reminder: Option<InlineReminder>) -> Block {
    let mut rt = crate::paste::md_inline(text.trim());
    let has_inline_rem = rt.runs.iter().any(|r| r.marks.inline.as_ref().and_then(Inline::reminder).is_some());
    if let Some(rem) = reminder && !has_inline_rem {
        if !rt.text.is_empty() && !rt.text.ends_with(' ') {
            rt.push(" ", crate::model::Marks::default());
        }
        rt.push(crate::editor::core::EQUATION, crate::model::Marks {
            inline: Some(crate::docxml::to_inline(InlineKind::Reminder(rem))),
            ..Default::default()
        });
    }
    Block::new(BlockKind::Todo { done: false }, rt)
}

/// Append a new unchecked to-do block in-place on a live `Core`.
pub fn append_todo_in_core(core: &mut Core, text: &str, reminder: Option<InlineReminder>) -> String {
    let block = build_todo_block(text, reminder);
    let new_id = block.id;
    core.checkpoint(EditKind::Other);
    core.break_coalescing();
    // Replace a single trailing empty paragraph if the whole document is blank.
    if matches!(core.doc.blocks.as_slice(), [only] if only.kind == BlockKind::Text && only.text.is_empty() && only.children.is_empty()) {
        core.doc.blocks[0] = block;
    } else {
        core.doc.blocks.push(block);
    }
    core.fix_selection();
    block_ref::pin_of(&core.doc, new_id).unwrap_or_else(|| format!("#{}", core.doc.blocks.len()))
}

/// Append a new unchecked to-do block with `text` (inline Markdown parsed) and optional `reminder`.
/// Returns the new block's pinned ref.
pub fn append_todo(doc: &mut Document, text: &str, reminder: Option<InlineReminder>) -> String {
    let mut core = Core::new(doc.clone());
    let new_ref = append_todo_in_core(&mut core, text, reminder);
    *doc = core.doc;
    new_ref
}

/// Append a new unchecked child to-do block under `parent_pin` in-place on a live `Core`.
pub fn append_subtask_in_core(core: &mut Core, parent_pin: &str, text: &str, reminder: Option<InlineReminder>) -> Result<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        bail!("请输入子任务内容");
    }
    let Some(parent_id) = block_ref::locate(&core.doc, parent_pin) else {
        bail!("找不到父任务 {parent_pin}：文档可能已被修改");
    };
    let Some(parent) = core.block(parent_id).cloned() else {
        bail!("找不到父任务 {parent_pin}");
    };
    if !matches!(parent.kind, BlockKind::Todo { .. }) {
        bail!("块 {parent_pin} 不是待办任务");
    }
    let child = build_todo_block(trimmed, reminder);
    let new_id = child.id;
    if let Some(last_child) = parent.children.last() {
        core.insert_blocks_at(vec![child], last_child.id, DropPlace::After);
    } else {
        core.insert_blocks_at(vec![child], parent_id, DropPlace::FirstChild);
    }
    core.break_coalescing();
    core.fix_selection();
    Ok(block_ref::pin_of(&core.doc, new_id).unwrap_or_else(|| parent_pin.to_string()))
}

/// Append a new unchecked child to-do block under `parent_pin` through `editor::Core`.
pub fn append_subtask(doc: &mut Document, parent_pin: &str, text: &str, reminder: Option<InlineReminder>) -> Result<String> {
    let mut core = Core::new(doc.clone());
    let new_ref = append_subtask_in_core(&mut core, parent_pin, text, reminder)?;
    *doc = core.doc;
    Ok(new_ref)
}

/// Add and/or remove inline `#tag` tokens on a to-do block in-place on a live `Core`.
pub fn set_todo_tags_in_core(core: &mut Core, pin: &str, add: &[String], remove: &[String]) -> Result<String> {
    let Some(id) = block_ref::locate(&core.doc, pin) else {
        bail!("找不到块 {pin}：文档可能已被修改");
    };
    let Some(b) = core.block(id).cloned() else { bail!("找不到块 {pin}") };
    if !matches!(b.kind, BlockKind::Todo { .. }) {
        bail!("块 {pin} 不是待办任务");
    }
    let rm_keys: HashSet<String> = remove.iter().map(|s| tags::key(s.trim())).filter(|k| !k.is_empty()).collect();
    let add_keys: Vec<String> = add.iter().map(|s| tags::key(s.trim())).filter(|k| !k.is_empty() && !rm_keys.contains(k)).collect();

    let mut rm_ranges: Vec<std::ops::Range<usize>> = if rm_keys.is_empty() {
        Vec::new()
    } else {
        tags::scan(&b.text)
            .into_iter()
            .filter(|r| {
                let shown = b.text.text[r.clone()].trim_start_matches(tags::HASHES).trim_matches(['/', '-']);
                rm_keys.contains(&tags::key(shown))
            })
            .collect()
    };
    let remaining_keys: HashSet<String> = tags::scan(&b.text)
        .into_iter()
        .map(|r| tags::key(b.text.text[r].trim_start_matches(tags::HASHES).trim_matches(['/', '-'])))
        .filter(|k| !rm_keys.contains(k))
        .collect();
    let to_insert: Vec<&String> = add_keys.iter().filter(|k| !remaining_keys.contains(*k)).collect();

    if !rm_ranges.is_empty() || !to_insert.is_empty() {
        core.checkpoint(EditKind::Other);
        core.break_coalescing();
        if let Some(t) = core.text_mut(id) {
            if !rm_ranges.is_empty() {
                rm_ranges.sort_by_key(|a| std::cmp::Reverse(a.start));
                for r in rm_ranges {
                    let start = if r.start > 0 && t.text.as_bytes()[r.start - 1] == b' ' { r.start - 1 } else { r.start };
                    let end = if start == r.start && r.end < t.text.len() && t.text.as_bytes()[r.end] == b' ' { r.end + 1 } else { r.end };
                    t.replace(start..end, &RichText::default());
                }
            }
            if !to_insert.is_empty() {
                // Insert before trailing inline reminder(s) if any, so reminders stay at the end.
                let insert_at = first_reminder_offset_rt(t).unwrap_or(t.len());
                let mut snippet = String::new();
                let need_lead = insert_at > 0 && !t.text[..insert_at].ends_with(' ');
                if need_lead { snippet.push(' '); }
                for (i, k) in to_insert.iter().enumerate() {
                    if i > 0 { snippet.push(' '); }
                    snippet.push('#');
                    snippet.push_str(k);
                }
                if insert_at < t.len() && !t.text[insert_at..].starts_with(' ') {
                    snippet.push(' ');
                }
                t.replace(insert_at..insert_at, &RichText::plain(snippet));
            }
        }
        core.fix_selection();
    }
    Ok(block_ref::pin_of(&core.doc, id).unwrap_or_else(|| pin.to_string()))
}

/// Add and/or remove inline `#tag` tokens on a to-do block while preserving
/// rich formatting, inline links, formulas, reminders and nested children.
pub fn set_todo_tags(doc: &mut Document, pin: &str, add: &[String], remove: &[String]) -> Result<String> {
    let mut core = Core::new(doc.clone());
    let new_ref = set_todo_tags_in_core(&mut core, pin, add, remove)?;
    *doc = core.doc;
    Ok(new_ref)
}

fn first_reminder_offset_rt(rt: &RichText) -> Option<usize> {
    rt.spans().find_map(|(r, m)| m.inline.as_ref().and_then(Inline::reminder).map(|_| r.start))
}

/// Load `doc_id` from `store`, toggle to-do `block_ref`, and save atomically.
pub fn store_set_todo_done(store: &mut Store, doc_id: &str, block_ref: &str, done: bool) -> Result<TodoMutateResult> {
    let mut doc = store.load(doc_id)?;
    let res = set_todo_done(&mut doc, block_ref, done)?;
    store.save(doc_id, &doc)?;
    Ok(res)
}

/// Load `doc_id` from `store`, set/remove reminder on `block_ref`, and save atomically.
pub fn store_set_reminder(store: &mut Store, doc_id: &str, block_ref: &str, reminder: Option<InlineReminder>) -> Result<String> {
    let mut doc = store.load(doc_id)?;
    let new_ref = set_block_reminder(&mut doc, block_ref, reminder)?;
    store.save(doc_id, &doc)?;
    Ok(new_ref)
}

/// Remove a specific inline reminder (matched by `target_expire`, or the first one if `None`)
/// in-place on a live `Core`.
pub fn clear_block_reminder_in_core(core: &mut Core, pin: &str, target_expire: Option<i64>) -> Result<String> {
    let Some(id) = block_ref::locate(&core.doc, pin) else {
        bail!("找不到块 {pin}：文档可能已被修改");
    };
    let Some(b) = core.block(id).cloned() else { bail!("找不到块 {pin}") };
    if let Some((off, _)) = reminder_offset_matching(&b, target_expire) {
        core.checkpoint(EditKind::Other);
        core.break_coalescing();
        if let Some(t) = core.text_mut(id) {
            let end = (off + '\u{fffc}'.len_utf8()).min(t.len());
            let start = if end == t.len() && off > 0 && t.text.as_bytes()[off - 1] == b' ' { off - 1 } else { off };
            t.replace(start..end, &RichText::default());
        }
        core.fix_selection();
    }
    Ok(block_ref::pin_of(&core.doc, id).unwrap_or_else(|| pin.to_string()))
}

/// Remove a specific inline reminder (matched by `target_expire`, or the first one if `None`)
/// from the block located by `pin`.
pub fn clear_block_reminder(doc: &mut Document, pin: &str, target_expire: Option<i64>) -> Result<String> {
    let mut core = Core::new(doc.clone());
    let new_ref = clear_block_reminder_in_core(&mut core, pin, target_expire)?;
    *doc = core.doc;
    Ok(new_ref)
}

/// Load `doc_id` from `store`, remove one reminder on `block_ref`, and save atomically.
pub fn store_clear_reminder(store: &mut Store, doc_id: &str, block_ref: &str, target_expire: Option<i64>) -> Result<String> {
    let mut doc = store.load(doc_id)?;
    let new_ref = clear_block_reminder(&mut doc, block_ref, target_expire)?;
    store.save(doc_id, &doc)?;
    Ok(new_ref)
}

/// Load `doc_id` from `store`, snooze reminder on `block_ref`, and save atomically.
pub fn store_snooze_reminder(store: &mut Store, doc_id: &str, block_ref: &str, new_notify_ms: i64) -> Result<(String, InlineReminder)> {
    let mut doc = store.load(doc_id)?;
    let res = snooze_block_reminder(&mut doc, block_ref, new_notify_ms)?;
    store.save(doc_id, &doc)?;
    Ok(res)
}

/// Remove a block by pinned ref (`#3~k7f2`) in-place on a live `Core`, returning the removed block.
pub fn delete_block_in_core(core: &mut Core, pin: &str) -> Result<Block> {
    Ok(delete_block_with_origin_in_core(core, pin)?.block)
}

/// Remove a block by pinned ref (`#3~k7f2`), returning the removed block for optional undo.
pub fn delete_block(doc: &mut Document, pin: &str) -> Result<Block> {
    let mut core = Core::new(doc.clone());
    let removed = delete_block_in_core(&mut core, pin)?;
    *doc = core.doc;
    Ok(removed)
}

/// Append a previously removed `Block` back into a live `Core`.
pub fn restore_block_in_core(core: &mut Core, block: Block) -> String {
    let new_id = block.id;
    core.checkpoint(EditKind::Other);
    core.break_coalescing();
    if matches!(core.doc.blocks.as_slice(), [only] if only.kind == BlockKind::Text && only.text.is_empty() && only.children.is_empty()) {
        core.doc.blocks[0] = block;
    } else {
        core.doc.blocks.push(block);
    }
    core.fix_selection();
    block_ref::pin_of(&core.doc, new_id).unwrap_or_else(|| format!("#{}", core.doc.blocks.len()))
}

/// Append a previously removed `Block` back into `doc` (used for in-card Undo).
pub fn restore_block(doc: &mut Document, block: Block) -> String {
    let mut core = Core::new(doc.clone());
    let new_ref = restore_block_in_core(&mut core, block);
    *doc = core.doc;
    new_ref
}

/// Load `doc_id` from `store`, append a to-do block, and save atomically.
pub fn store_append_todo(store: &mut Store, doc_id: &str, text: &str, reminder: Option<InlineReminder>) -> Result<String> {
    let mut doc = store.load(doc_id)?;
    let new_ref = append_todo(&mut doc, text, reminder);
    store.save(doc_id, &doc)?;
    Ok(new_ref)
}

/// Load `doc_id` from `store`, remove `block_ref`, and save atomically.
pub fn store_delete_block(store: &mut Store, doc_id: &str, block_ref: &str) -> Result<Block> {
    let mut doc = store.load(doc_id)?;
    let removed = delete_block(&mut doc, block_ref)?;
    store.save(doc_id, &doc)?;
    Ok(removed)
}

/// Load `doc_id` from `store`, restore a removed `Block`, and save atomically.
pub fn store_restore_block(store: &mut Store, doc_id: &str, block: Block) -> Result<String> {
    let mut doc = store.load(doc_id)?;
    let new_ref = restore_block(&mut doc, block);
    store.save(doc_id, &doc)?;
    Ok(new_ref)
}

fn is_single_empty_text(blocks: &[Block]) -> bool {
    matches!(blocks, [only] if only.kind == BlockKind::Text && only.text.is_empty() && only.children.is_empty())
}

fn find_block_mut(blocks: &mut [Block], id: BlockId) -> Option<&mut Block> {
    for b in blocks {
        if b.id == id {
            return Some(b);
        }
        if let Some(found) = find_block_mut(&mut b.children, id) {
            return Some(found);
        }
    }
    None
}

fn collect_promoted_children(siblings: &mut Vec<Block>, at: usize, promoted_pins: &[String]) -> Vec<Block> {
    if promoted_pins.is_empty() {
        return Vec::new();
    }
    let mut collected = Vec::with_capacity(promoted_pins.len());
    let mut cursor = at.min(siblings.len());
    let mut extracted = 0usize;
    for (k, pin) in promoted_pins.iter().enumerate() {
        let Some((_, Some(expected_fp))) = block_ref::parse(pin) else {
            continue;
        };
        if cursor >= siblings.len() {
            break;
        }
        let max_idx = (at + k - extracted).min(siblings.len().saturating_sub(1));
        if cursor <= max_idx
            && let Some(rel) = siblings[cursor..=max_idx].iter().position(|b| block_ref::fingerprint(b) == expected_fp)
        {
            let idx = cursor + rel;
            collected.push(siblings.remove(idx));
            cursor = idx;
            extracted += 1;
        }
    }
    collected
}

fn remove_selected_in_list(
    blocks: &mut Vec<Block>,
    parent_path: &mut Vec<usize>,
    parent_pin: Option<&str>,
    selected: &HashSet<BlockId>,
    out: &mut Vec<DeletedBlock>,
) {
    let mut i = 0;
    while i < blocks.len() {
        parent_path.push(i);
        let cur_pin = format!("{}~{}", block_ref::ref_of(parent_path), block_ref::fingerprint(&blocks[i]));
        if !blocks[i].children.is_empty() {
            remove_selected_in_list(&mut blocks[i].children, parent_path, Some(&cur_pin), selected, out);
            if matches!(blocks[i].kind, BlockKind::Column { .. }) && blocks[i].children.is_empty() {
                blocks[i].children.push(Block::text(""));
            }
        }
        parent_path.pop();

        if selected.contains(&blocks[i].id) {
            let mut removed = blocks.remove(i);
            let can_hoist = !matches!(removed.kind, BlockKind::Grid | BlockKind::Column { .. });
            let promoted = if can_hoist { std::mem::take(&mut removed.children) } else { Vec::new() };
            let promoted_len = promoted.len();
            let mut promoted_pins = Vec::with_capacity(promoted_len);
            for (offset, child) in promoted.iter().enumerate() {
                parent_path.push(i + offset);
                promoted_pins.push(format!("{}~{}", block_ref::ref_of(parent_path), block_ref::fingerprint(child)));
                parent_path.pop();
            }
            if promoted_len > 0 {
                blocks.splice(i..i, promoted);
            }
            out.push(DeletedBlock {
                block: removed,
                parent_pin: parent_pin.map(str::to_string),
                index: i,
                promoted_pins,
            });
            i += promoted_len;
        } else {
            i += 1;
        }
    }
}

fn restore_deleted_block_in_doc(doc: &mut Document, mut deleted: DeletedBlock) -> Result<String> {
    let new_id = deleted.block.id;
    if let Some(parent_pin) = deleted.parent_pin.as_deref() {
        let Some(parent_id) = block_ref::locate(doc, parent_pin) else {
            bail!("原父任务 {parent_pin} 已不存在，无法原位恢复");
        };
        let Some(parent) = find_block_mut(&mut doc.blocks, parent_id) else {
            bail!("原父任务 {parent_pin} 已不存在，无法原位恢复");
        };
        let is_column = matches!(parent.kind, BlockKind::Column { .. });
        let siblings = &mut parent.children;
        if is_column && deleted.index == 0 && deleted.promoted_pins.is_empty() && is_single_empty_text(siblings) {
            siblings[0] = deleted.block;
        } else {
            let at = deleted.index.min(siblings.len());
            let promoted = collect_promoted_children(siblings, at, &deleted.promoted_pins);
            if !promoted.is_empty() {
                deleted.block.children = promoted;
            }
            let at = deleted.index.min(siblings.len());
            siblings.insert(at, deleted.block);
        }
    } else {
        let siblings = &mut doc.blocks;
        if deleted.index == 0 && deleted.promoted_pins.is_empty() && is_single_empty_text(siblings) {
            siblings[0] = deleted.block;
        } else {
            let at = deleted.index.min(siblings.len());
            let promoted = collect_promoted_children(siblings, at, &deleted.promoted_pins);
            if !promoted.is_empty() {
                deleted.block.children = promoted;
            }
            let at = deleted.index.min(siblings.len());
            siblings.insert(at, deleted.block);
        }
    }
    Ok(block_ref::pin_of(doc, new_id).unwrap_or_else(|| format!("#{}", doc.blocks.len())))
}

/// Atomically remove multiple blocks by pinned refs in-place on a live `Core` under a single
/// undo step, hoisting any unselected direct children into their parent's slot ("删父保子").
/// Resolves ALL pins up front; fails closed with zero mutations if any pin is stale.
pub fn delete_blocks_with_origin_in_core(core: &mut Core, pins: &[String]) -> Result<Vec<DeletedBlock>> {
    if pins.is_empty() {
        return Ok(Vec::new());
    }
    let mut selected = HashSet::with_capacity(pins.len());
    for pin in pins {
        let Some(id) = block_ref::locate(&core.doc, pin) else {
            bail!("找不到块 {pin}：文档可能已被修改");
        };
        if core.block(id).is_none() {
            bail!("找不到块 {pin}");
        }
        selected.insert(id);
    }
    core.checkpoint(EditKind::Other);
    core.break_coalescing();
    let mut deleted = Vec::with_capacity(selected.len());
    let mut path = Vec::new();
    remove_selected_in_list(&mut core.doc.blocks, &mut path, None, &selected, &mut deleted);
    if core.doc.blocks.is_empty() {
        core.doc.blocks.push(Block::text(""));
    }
    if let Some(bs) = core.block_sel && (core.block(bs.anchor).is_none() || core.block(bs.head).is_none()) {
        core.block_sel = None;
    }
    if let Some(cs) = core.cell_sel && core.block(cs.table).is_none() {
        core.cell_sel = None;
    }
    core.fix_selection();
    Ok(deleted)
}

/// Atomically remove multiple blocks in `doc`, preserving unselected child subtasks.
pub fn delete_blocks_with_origin(doc: &mut Document, pins: &[String]) -> Result<Vec<DeletedBlock>> {
    let mut core = Core::new(doc.clone());
    let removed = delete_blocks_with_origin_in_core(&mut core, pins)?;
    *doc = core.doc;
    Ok(removed)
}

/// Load `doc_id` from `store`, atomically remove multiple blocks preserving unselected children, and save.
pub fn store_delete_blocks_with_origin(store: &mut Store, doc_id: &str, pins: &[String]) -> Result<Vec<DeletedBlock>> {
    let mut doc = store.load(doc_id)?;
    let removed = delete_blocks_with_origin(&mut doc, pins)?;
    store.save(doc_id, &doc)?;
    Ok(removed)
}

/// Remove a block by pinned ref (`#3.1~k7f2`) in-place on a live `Core`, hoisting its children
/// in place ("删父保子") and recording its structural origin so Undo re-nests them cleanly.
pub fn delete_block_with_origin_in_core(core: &mut Core, pin: &str) -> Result<DeletedBlock> {
    let mut removed = delete_blocks_with_origin_in_core(core, &[pin.to_string()])?;
    removed.pop().ok_or_else(|| anyhow::anyhow!("找不到块 {pin}"))
}

/// Remove a block by pinned ref (`#3.1~k7f2`), hoisting its children in place and recording its
/// structural origin so Undo restores it and re-nests its promoted children.
pub fn delete_block_with_origin(doc: &mut Document, pin: &str) -> Result<DeletedBlock> {
    let mut core = Core::new(doc.clone());
    let removed = delete_block_with_origin_in_core(&mut core, pin)?;
    *doc = core.doc;
    Ok(removed)
}

/// Restore a previously deleted `DeletedBlock` back to its original parent and sibling slot in
/// a live `Core`, re-nesting any hoisted children that still match at that slot.
pub fn restore_deleted_block_in_core(core: &mut Core, deleted: DeletedBlock) -> Result<String> {
    let mut trial = core.doc.clone();
    let new_ref = restore_deleted_block_in_doc(&mut trial, deleted)?;
    core.checkpoint(EditKind::Other);
    core.break_coalescing();
    core.doc = trial;
    core.fix_selection();
    Ok(new_ref)
}

/// Restore a previously deleted `DeletedBlock` back to its original parent and sibling slot.
pub fn restore_deleted_block(doc: &mut Document, deleted: DeletedBlock) -> Result<String> {
    let mut core = Core::new(doc.clone());
    let new_ref = restore_deleted_block_in_core(&mut core, deleted)?;
    *doc = core.doc;
    Ok(new_ref)
}

/// Atomically restore a batch of `DeletedBlock`s in reverse order under a single undo step,
/// re-nesting hoisted subtasks back under their restored parents.
pub fn restore_deleted_blocks_in_core(core: &mut Core, deleted: Vec<DeletedBlock>) -> Result<()> {
    if deleted.is_empty() {
        return Ok(());
    }
    let mut trial = core.doc.clone();
    for item in deleted.into_iter().rev() {
        restore_deleted_block_in_doc(&mut trial, item)?;
    }
    core.checkpoint(EditKind::Other);
    core.break_coalescing();
    core.doc = trial;
    core.fix_selection();
    Ok(())
}

/// Atomically restore a batch of `DeletedBlock`s in reverse order in `doc`.
pub fn restore_deleted_blocks(doc: &mut Document, deleted: Vec<DeletedBlock>) -> Result<()> {
    let mut core = Core::new(doc.clone());
    restore_deleted_blocks_in_core(&mut core, deleted)?;
    *doc = core.doc;
    Ok(())
}

/// Load `doc_id` from `store`, atomically restore a batch of `DeletedBlock`s, and save.
pub fn store_restore_deleted_blocks(store: &mut Store, doc_id: &str, deleted: Vec<DeletedBlock>) -> Result<()> {
    let mut doc = store.load(doc_id)?;
    restore_deleted_blocks(&mut doc, deleted)?;
    store.save(doc_id, &doc)?;
    Ok(())
}

/// Load `doc_id` from `store`, append a child to-do under `parent_pin`, and save atomically.
pub fn store_append_subtask(store: &mut Store, doc_id: &str, parent_pin: &str, text: &str, reminder: Option<InlineReminder>) -> Result<String> {
    let mut doc = store.load(doc_id)?;
    let new_ref = append_subtask(&mut doc, parent_pin, text, reminder)?;
    store.save(doc_id, &doc)?;
    Ok(new_ref)
}

/// Load `doc_id` from `store`, update inline `#tag`s on `block_ref`, and save atomically.
pub fn store_set_todo_tags(store: &mut Store, doc_id: &str, block_ref: &str, add: &[String], remove: &[String]) -> Result<String> {
    let mut doc = store.load(doc_id)?;
    let new_ref = set_todo_tags(&mut doc, block_ref, add, remove)?;
    store.save(doc_id, &doc)?;
    Ok(new_ref)
}

/// Load `doc_id` from `store`, delete `block_ref` with structural origin, and save atomically.
pub fn store_delete_block_with_origin(store: &mut Store, doc_id: &str, block_ref: &str) -> Result<DeletedBlock> {
    let mut doc = store.load(doc_id)?;
    let removed = delete_block_with_origin(&mut doc, block_ref)?;
    store.save(doc_id, &doc)?;
    Ok(removed)
}

/// Load `doc_id` from `store`, restore a `DeletedBlock` to its original parent/slot, and save atomically.
pub fn store_restore_deleted_block(store: &mut Store, doc_id: &str, deleted: DeletedBlock) -> Result<String> {
    let mut doc = store.load(doc_id)?;
    let new_ref = restore_deleted_block(&mut doc, deleted)?;
    store.save(doc_id, &doc)?;
    Ok(new_ref)
}

/// Sort key for a pinned `block_ref` (`#3.1~k7f2`) so `#3` precedes `#3.1` and `#2` precedes `#10`.
pub fn block_ref_order(pin: &str) -> Vec<usize> {
    block_ref::parse(pin).map(|(path, _)| path).unwrap_or_default()
}

/// Find the block id for a pinned ref in a document (re-exported convenience wrapper).
pub fn locate(doc: &Document, pin: &str) -> Option<BlockId> {
    block_ref::locate(doc, pin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::local_to_unix;

    fn ts(y: i64, m: u32, d: u32, h: u32, mi: u32) -> i64 {
        local_to_unix(y, m, d, h, mi) * 1000
    }

    #[test]
    fn markdown_reminder_round_trips_all_variants() {
        let cases = [
            // Timed default notify
            InlineReminder { expire: ts(2026, 12, 6, 15, 0), notify: ts(2026, 12, 6, 15, 0), should_notify: true, whole_day: false, repeat: None },
            // Timed with early notify + repeat
            InlineReminder { expire: ts(2026, 12, 6, 15, 30), notify: ts(2026, 12, 6, 15, 15), should_notify: true, whole_day: false, repeat: Some(RepeatRule::Weekday) },
            // Timed snoozed past expire
            InlineReminder { expire: ts(2026, 12, 6, 15, 0), notify: ts(2026, 12, 6, 15, 10), should_notify: true, whole_day: false, repeat: None },
            // Timed silent + daily
            InlineReminder { expire: ts(2026, 12, 6, 9, 0), notify: ts(2026, 12, 6, 9, 0), should_notify: false, whole_day: false, repeat: Some(RepeatRule::Daily) },
            // Whole-day default (09:00)
            InlineReminder { expire: ts(2026, 12, 6, 23, 59) + 59_000, notify: ts(2026, 12, 6, 9, 0), should_notify: true, whole_day: true, repeat: None },
            // Whole-day 1 day before + weekly
            InlineReminder { expire: ts(2026, 12, 6, 23, 59) + 59_000, notify: ts(2026, 12, 5, 9, 0), should_notify: true, whole_day: true, repeat: Some(RepeatRule::Weekly) },
            // Whole-day evening (18:00) + every 3 days
            InlineReminder { expire: ts(2026, 12, 6, 23, 59) + 59_000, notify: ts(2026, 12, 6, 18, 0), should_notify: true, whole_day: true, repeat: Some(RepeatRule::Days(3)) },
        ];
        for r in cases {
            let md = r.to_markdown();
            let (back, used) = InlineReminder::parse_markdown(&md).unwrap_or_else(|| panic!("failed to parse {md}"));
            assert_eq!(used, md.len(), "{md}");
            assert_eq!(back, r, "{md}");
            // Full Markdown file round-trip inside a todo item
            let line = format!("- [ ] 写周报 {md}\n");
            let doc = crate::markdown::parse_file(&line, "任务", None);
            assert_eq!(doc.reminders(), vec![r], "{md}");
            let written = crate::markdown::write_file(&doc, "", None);
            assert_eq!(written, line, "{md}");
            let doc2 = crate::markdown::parse_file(&written, "任务", None);
            assert_eq!(doc2.reminders(), vec![r], "{md}");
            assert!(crate::markdown::losses(&doc).is_empty(), "{md}");
        }
        // Literal plain text that looks like a reminder stays plain text after round-trip.
        let plain = Document { blocks: vec![Block::text("说明 (@2026-12-06 15:00) 示例")], ..Default::default() };
        let written = crate::markdown::write_file(&plain, "", None);
        assert!(written.contains("\\(@2026-12-06 15:00)"), "{written}");
        let back = crate::markdown::parse_file(&written, "t", None);
        assert!(back.reminders().is_empty());
        assert_eq!(back.blocks[0].text.text, "说明 (@2026-12-06 15:00) 示例");
    }

    #[test]
    fn docxml_reminder_repeat_round_trips() {
        let r = InlineReminder {
            expire: ts(2026, 12, 6, 14, 0),
            notify: ts(2026, 12, 6, 13, 45),
            should_notify: true,
            whole_day: false,
            repeat: Some(RepeatRule::Monthly),
        };
        let inline = crate::docxml::to_inline(InlineKind::Reminder(r));
        assert!(inline.xml.contains("repeat=\"1m\""), "{}", inline.xml);
        let mut rt = RichText::plain("报销 ");
        rt.push("\u{fffc}", crate::model::Marks { inline: Some(inline), ..Default::default() });
        let doc = Document { title: RichText::plain("财务"), blocks: vec![Block::new(BlockKind::Todo { done: false }, rt)], ..Default::default() };
        let xml = crate::docxml::serialize(&doc);
        let parsed = crate::docxml::parse(&xml).unwrap();
        assert_eq!(parsed.reminders(), vec![r]);
        assert_eq!(crate::docxml::serialize(&parsed), xml);
    }

    #[test]
    fn repeat_advances_dates_and_toggles_correctly() {
        // Friday 2026-12-04 09:00 -> weekday advances to Monday 2026-12-07 09:00
        let fri = ts(2026, 12, 4, 9, 0);
        let mon = ts(2026, 12, 7, 9, 0);
        assert_eq!(RepeatRule::Weekday.next_expire(fri), mon);
        // Jan 31 -> Feb 28 (non-leap 2026) and Feb 29 (leap 2028)
        assert_eq!(RepeatRule::Monthly.next_expire(ts(2026, 1, 31, 10, 0)), ts(2026, 2, 28, 10, 0));
        assert_eq!(RepeatRule::Monthly.next_expire(ts(2028, 1, 31, 10, 0)), ts(2028, 2, 29, 10, 0));

        let mut doc = crate::markdown::parse_file("- [ ] 晨会 (@2026-12-04 09:00 -10m every weekday)\n- [ ] 一次性任务\n", "工作", None);
        let tasks = doc.tasks_and_reminders();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].text, "晨会");
        assert!(tasks[0].is_todo && !tasks[0].done);
        // Completing repeating task advances reminder to Monday and keeps done=false.
        let r1 = set_todo_done(&mut doc, &tasks[0].block_ref, true).unwrap();
        assert!(!r1.done);
        let adv = r1.advanced_reminder.unwrap();
        assert_eq!(adv.expire, mon);
        assert_eq!(adv.notify, mon - 10 * MINUTE_MS);
        // Completing non-repeating task marks done=true.
        let r2 = set_todo_done(&mut doc, &tasks[1].block_ref, true).unwrap();
        assert!(r2.done && r2.advanced_reminder.is_none());
    }

    #[test]
    fn store_scans_caches_and_writes_back_md_and_xml() {
        let dir = crate::vfs::temp_dir().join(format!("quiet-tasks-{}", uuid::Uuid::new_v4()));
        crate::vfs::create_dir_all(&dir).unwrap();
        let mut store = Store::open_at(dir.clone()).unwrap();

        // Create a .md doc with a todo + reminder, and a .xml doc with a todo.
        let md_doc = crate::markdown::parse_file("- [ ] 评审 PR (@2026-12-06 15:00 every 1d)\n", "每日清单", None);
        let md_id = store.create_markdown(&md_doc, "").unwrap();
        let mut xml_doc = Document { title: RichText::plain("项目"), ..Default::default() };
        append_todo(&mut xml_doc, "发布版本", Some(make_reminder(ts(2026, 12, 6, 18, 0), false, Some(15 * MINUTE_MS), None)));
        let xml_id = store.create_from(&xml_doc).unwrap();

        let entries = store.list();
        let items = collect(&entries);
        assert_eq!(items.len(), 2, "{items:?}");
        let md_item = items.iter().find(|i| i.doc_id == md_id).unwrap();
        let xml_item = items.iter().find(|i| i.doc_id == xml_id).unwrap();
        assert_eq!(md_item.text, "评审 PR");
        assert_eq!(xml_item.text, "发布版本");
        assert_eq!(md_item.reminder.unwrap().repeat, Some(RepeatRule::Daily));
        assert_eq!(xml_item.reminder.unwrap().notify, ts(2026, 12, 6, 17, 45));

        // Snooze XML reminder by 10 minutes
        let (_, snoozed) = store_snooze_reminder(&mut store, &xml_id, &xml_item.block_ref, ts(2026, 12, 6, 18, 10)).unwrap();
        assert_eq!(snoozed.notify, ts(2026, 12, 6, 18, 10));

        // Append a new todo to MD doc
        let added_ref = store_append_todo(&mut store, &md_id, "买咖啡", None).unwrap();
        assert!(added_ref.starts_with("#2~"), "{added_ref}");

        // Reopen store from disk (tests ParsedCache persistence & invalidation)
        drop(store);
        let mut store2 = Store::open_at(dir.clone()).unwrap();
        let items2 = collect(&store2.list());
        assert_eq!(items2.len(), 3, "{items2:?}");
        assert!(items2.iter().any(|i| i.doc_id == md_id && i.text == "买咖啡"));
        let xml_after = items2.iter().find(|i| i.doc_id == xml_id).unwrap();
        assert_eq!(xml_after.reminder.unwrap().notify, ts(2026, 12, 6, 18, 10));

        // Toggle repeating MD todo -> advances to next day
        let md_after = items2.iter().find(|i| i.doc_id == md_id && i.text == "评审 PR").unwrap();
        let res = store_set_todo_done(&mut store2, &md_id, &md_after.block_ref, true).unwrap();
        assert!(!res.done);
        assert_eq!(res.advanced_reminder.unwrap().expire, ts(2026, 12, 7, 15, 0));

        let _ = crate::vfs::remove_dir_all(dir);
    }

    #[test]
    fn natural_datetime_and_duration_parsing() {
        let now = ts(2026, 12, 6, 10, 0);
        assert_eq!(parse_duration_ms("15m"), Some(15 * MINUTE_MS));
        assert_eq!(parse_duration_ms("2h"), Some(2 * HOUR_MS));
        assert_eq!(parse_datetime_input("+15m", now), Some((now + 15 * MINUTE_MS, false)));
        assert_eq!(parse_datetime_input("15:30", now), Some((ts(2026, 12, 6, 15, 30), false)));
        assert_eq!(parse_datetime_input("明天 9:00", now), Some((ts(2026, 12, 7, 9, 0), false)));
        assert_eq!(parse_datetime_input("2026-12-08", now), Some((ts(2026, 12, 8, 23, 59) + 59_000, true)));
        let (clean, rem) = extract_natural_reminder("找产品对需求 明天 9:30", now);
        assert_eq!(clean, "找产品对需求");
        assert_eq!(rem.unwrap().expire, ts(2026, 12, 7, 9, 30));
        // Leading time tokens & tonight / relative minutes
        let (c2, r2) = extract_natural_reminder("18:30 发会议纪要", now);
        assert_eq!(c2, "发会议纪要");
        assert_eq!(r2.unwrap().expire, ts(2026, 12, 6, 18, 30));
        let (c3, r3) = extract_natural_reminder("明天 10:00 评审胶囊代码", now);
        assert_eq!(c3, "评审胶囊代码");
        assert_eq!(r3.unwrap().expire, ts(2026, 12, 7, 10, 0));
        let (c4, r4) = extract_natural_reminder("今晚 8:00 跑步", now);
        assert_eq!(c4, "跑步");
        assert_eq!(r4.unwrap().expire, ts(2026, 12, 6, 20, 0));
        let (c5, r5) = extract_natural_reminder("15m后 复盘", now);
        assert_eq!(c5, "复盘");
        assert_eq!(r5.unwrap().expire, now + 15 * MINUTE_MS);
    }

    #[test]
    fn delete_and_restore_block_round_trips() {
        let mut doc = crate::markdown::parse_file("- [ ] 任务 A\n- [ ] 任务 B\n", "清单", None);
        let tasks = doc.tasks_and_reminders();
        assert_eq!(tasks.len(), 2);
        let removed = delete_block(&mut doc, &tasks[0].block_ref).unwrap();
        assert_eq!(doc.tasks_and_reminders().len(), 1);
        restore_block(&mut doc, removed);
        let after = doc.tasks_and_reminders();
        assert_eq!(after.len(), 2);
        assert!(after.iter().any(|t| t.text == "任务 A"));
    }

    #[test]
    fn mid_sentence_reminders_keep_readable_dates_and_clear_specific_target() {
        let r1 = make_reminder(ts(2026, 11, 9, 10, 0), false, None, None);
        let r2 = make_reminder(ts(2026, 12, 31, 23, 59), true, None, None);
        let mut rt = RichText::plain("可以把评审安排在 ");
        rt.push(crate::editor::core::EQUATION, crate::model::Marks {
            inline: Some(crate::docxml::to_inline(InlineKind::Reminder(r1))),
            ..Default::default()
        });
        rt.push("，并把年底截止日期设为 ", crate::model::Marks::default());
        rt.push(crate::editor::core::EQUATION, crate::model::Marks {
            inline: Some(crate::docxml::to_inline(InlineKind::Reminder(r2))),
            ..Default::default()
        });
        rt.push("。", crate::model::Marks::default());
        let mut doc = Document { blocks: vec![Block::new(BlockKind::Text, rt)], ..Default::default() };
        let items = doc.tasks_and_reminders();
        assert_eq!(items.len(), 2);
        assert!(items[0].text.contains("11月9日 10:00"));
        assert!(items[0].text.contains("12月31日"));
        let pin = items[1].block_ref.clone();
        clear_block_reminder(&mut doc, &pin, Some(r2.expire)).unwrap();
        let remaining = doc.tasks_and_reminders();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].reminder.unwrap().expire, r1.expire);
    }

    #[test]
    fn category_inheritance_forest_projection_and_dedup() {
        let md = "\
- [ ] 发布 PawMD #工作/产品
    - [x] 整理更新日志
    - 后端准备
        - [ ] 检查安装包 #工作/开发 (@2026-12-16 18:00)
    - [ ] 联系设计师 #工作/产品 #沟通 (@2026-12-20 09:00)
- [ ] 买猫粮 #生活
- [ ] 阅读设计文章
";
        let doc = crate::markdown::parse_file(md, "计划", None);
        let raw_tasks = doc.tasks_and_reminders();
        assert_eq!(raw_tasks.len(), 6);
        let items: Vec<TodoReminderItem> = raw_tasks.iter().map(|t| t.to_item("top1".into(), "d1".into(), "计划".into())).collect();

        // Check inheritance & todo-only depth (intervening bullet does not increment task depth).
        let t_release = &items[0];
        let t_log = &items[1];
        let t_pkg = &items[2];
        let t_design = &items[3];
        let t_cat = &items[4];
        let t_read = &items[5];
        assert_eq!(t_release.context.depth, 0);
        assert_eq!(t_release.context.effective_tags, vec!["工作/产品"]);
        assert_eq!(t_log.context.parent_ref.as_deref(), Some(t_release.block_ref.as_str()));
        assert_eq!(t_log.context.depth, 1);
        assert_eq!(t_log.context.effective_tags, vec!["工作/产品"]);
        assert_eq!(t_pkg.context.parent_ref.as_deref(), Some(t_release.block_ref.as_str()));
        assert_eq!(t_pkg.context.depth, 1);
        assert_eq!(t_pkg.context.effective_tags, vec!["工作/开发"]);
        assert_eq!(t_design.context.effective_tags, vec!["工作/产品", "沟通"]);
        assert_eq!(t_cat.context.effective_tags, vec!["生活"]);
        assert!(t_read.context.effective_tags.is_empty());

        let forest = build_forest(&items);
        let now = ts(2026, 12, 16, 10, 0);
        // Today query: parent has no time, child is due today -> parent included as context_only, matched_count = 1.
        let (today_rows, today_matched) = project_tasks(
            &forest,
            &TaskQuery { category: None, status: TaskStatus::Today, now_ms: now, include_overdue_today: true, todos_only: true },
            &HashSet::new(),
        );
        assert_eq!(today_matched, 1);
        assert_eq!(today_rows.len(), 2);
        assert!(today_rows[0].context_only);
        assert_eq!(today_rows[0].done_children, 1);
        assert_eq!(today_rows[0].total_children, 3);
        assert!(!today_rows[1].context_only);
        assert_eq!(forest.nodes[today_rows[1].node].text, "检查安装包 #工作/开发");

        // Category query `#工作` matches both `#工作/产品` and `#工作/开发` without double-counting.
        let work_cat = TaskCategory::from_raw("#工作");
        let (work_rows, work_matched) = project_tasks(
            &forest,
            &TaskQuery { category: Some(&work_cat), status: TaskStatus::Pending, now_ms: now, include_overdue_today: true, todos_only: true },
            &HashSet::new(),
        );
        assert_eq!(work_matched, 3); // release + pkg + design (log is done)
        assert_eq!(work_rows.len(), 3);

        // Catalog rolls up ancestors without double counting `#工作/产品` + `#工作/开发`.
        let (cats, untagged) = category_catalog(&forest, now);
        assert_eq!(untagged, 1);
        let work_stat = cats.iter().find(|c| c.key == "工作").unwrap();
        assert_eq!(work_stat.pending, 3);
        assert_eq!(work_stat.today, 1);

        // Ensure natural reminder extraction before category tag append preserves time parsing.
        let (clean, rem) = extract_natural_reminder("交周报 明天 9:00", now);
        assert!(rem.is_some());
        let tagged = ensure_category_tag(&clean, &work_cat);
        assert_eq!(tagged, "交周报 #工作");
        assert_eq!(ensure_category_tag("评审 #工作/产品", &work_cat), "评审 #工作/产品");
        assert_eq!(strip_redundant_category_tag("交周报 #工作 #沟通", Some("工作")), "交周报 #沟通");
    }

    #[test]
    fn append_subtask_set_tags_and_lossless_undo() {
        let mut doc = crate::markdown::parse_file("- [ ] 发布版本 #工作 (@2026-12-16 18:00)\n    - [ ] 子任务 1\n", "计划", None);
        let parent_ref = doc.tasks_and_reminders()[0].block_ref.clone();
        let child2_ref = append_subtask(&mut doc, &parent_ref, "子任务 2", None).unwrap();
        assert!(child2_ref.starts_with("#1.2~"), "{child2_ref}");

        // Markdown round-trip preserves subtask nesting
        let md = crate::markdown::write_file(&doc, "", None);
        let back = crate::markdown::parse_file(&md, "计划", None);
        let tasks = back.tasks_and_reminders();
        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[2].text, "子任务 2");
        assert_eq!(tasks[2].context.depth, 1);
        assert_eq!(tasks[2].context.effective_tags, vec!["工作"]);

        // Delete child 1 and restore in exact original slot under parent.
        let child1_ref = doc.tasks_and_reminders()[1].block_ref.clone();
        let deleted = delete_block_with_origin(&mut doc, &child1_ref).unwrap();
        assert_eq!(deleted.index, 0);
        assert!(deleted.parent_pin.is_some());
        assert_eq!(doc.tasks_and_reminders().len(), 2);
        restore_deleted_block(&mut doc, deleted).unwrap();
        let restored = doc.tasks_and_reminders();
        assert_eq!(restored.len(), 3);
        assert_eq!(restored[1].text, "子任务 1");
        assert_eq!(restored[2].text, "子任务 2");

        // set_todo_tags adds/removes tags while keeping inline reminder intact.
        let parent_ref2 = restored[0].block_ref.clone();
        set_todo_tags(&mut doc, &parent_ref2, &["紧急".into()], &["工作".into()]).unwrap();
        let updated = doc.tasks_and_reminders();
        assert_eq!(updated[0].context.own_tags, vec!["紧急"]);
        assert!(updated[0].reminder.is_some());
        assert_eq!(updated[1].context.effective_tags, vec!["紧急"]);
    }

    #[test]
    fn in_core_mutations_preserve_prior_undo_stack_and_block_ids() {
        let doc = crate::markdown::parse_file("正文段落\n\n- [ ] 待办一\n- [ ] 待办二\n", "计划", None);
        let mut core = Core::new(doc);
        let para_id = core.doc.blocks[0].id;
        let todo1_id = core.doc.blocks[1].id;
        let todo2_id = core.doc.blocks[2].id;

        // Simulate user typing in the paragraph (pushes one typing undo step).
        core.sel = crate::editor::core::Selection::caret(Pos::new(para_id, core.len_of(para_id)));
        core.insert_text("补充内容");
        core.break_coalescing();
        assert_eq!(core.block(para_id).unwrap().text.text, "正文段落补充内容");

        // 1) Toggle todo 1 done in-place.
        let pin1 = block_ref::pin_of(&core.doc, todo1_id).unwrap();
        let res = set_todo_done_in_core(&mut core, &pin1, true).unwrap();
        assert!(res.done);
        assert_eq!(core.doc.blocks[0].id, para_id);
        assert_eq!(core.doc.blocks[1].id, todo1_id);
        assert_eq!(core.doc.blocks[2].id, todo2_id);
        assert_eq!(core.sel.head.block, para_id);

        // 2) Append a subtask under todo 1 in-place.
        let sub_ref = append_subtask_in_core(&mut core, &res.new_ref, "子任务 A", None).unwrap();
        assert!(sub_ref.starts_with("#2.1~"), "{sub_ref}");
        assert_eq!(core.doc.blocks[1].id, todo1_id);
        assert_eq!(core.doc.blocks[1].children.len(), 1);

        // 3) Delete todo 2 with origin in-place.
        let pin2 = block_ref::pin_of(&core.doc, todo2_id).unwrap();
        let removed = delete_block_with_origin_in_core(&mut core, &pin2).unwrap();
        assert_eq!(removed.block.id, todo2_id);
        assert_eq!(core.doc.blocks.len(), 2);

        // Ctrl+Z #1: reverts deleting todo 2, restoring original BlockId.
        assert!(core.undo());
        assert_eq!(core.doc.blocks.len(), 3);
        assert_eq!(core.doc.blocks[2].id, todo2_id);
        assert_eq!(core.doc.blocks[1].children.len(), 1);

        // Ctrl+Z #2: reverts appending subtask.
        assert!(core.undo());
        assert!(core.doc.blocks[1].children.is_empty());
        assert_eq!(core.doc.blocks[1].kind, BlockKind::Todo { done: true });

        // Ctrl+Z #3: reverts toggling todo 1 done.
        assert!(core.undo());
        assert_eq!(core.doc.blocks[1].kind, BlockKind::Todo { done: false });
        assert_eq!(core.doc.blocks[1].id, todo1_id);
        assert_eq!(core.block(para_id).unwrap().text.text, "正文段落补充内容");

        // Ctrl+Z #4: reverts the user's prior typing step!
        assert!(core.undo());
        assert_eq!(core.block(para_id).unwrap().text.text, "正文段落");
        assert_eq!(core.doc.blocks[0].id, para_id);
    }

    #[test]
    fn delete_parent_hoists_children_and_lossless_undo_renests() {
        let md = "\
- [ ] 父任务
    - [ ] 子任务一
        - [ ] 孙任务
    - [ ] 子任务二
- [ ] 同级任务
";
        let orig = crate::markdown::parse_file(md, "清单", None);
        let orig_xml = crate::docxml::serialize(&orig);
        let orig_md = crate::markdown::write_file(&orig, "", None);

        // 1) Delete parent -> both children are hoisted in order, grandchild stays under child 1.
        let mut doc = orig.clone();
        let parent_ref = doc.tasks_and_reminders()[0].block_ref.clone();
        let deleted = delete_block_with_origin(&mut doc, &parent_ref).unwrap();
        assert!(deleted.block.children.is_empty());
        assert_eq!(deleted.promoted_pins.len(), 2);
        assert_eq!(doc.blocks.len(), 3);
        assert_eq!(doc.blocks[0].text.text, "子任务一");
        assert_eq!(doc.blocks[0].children.len(), 1);
        assert_eq!(doc.blocks[0].children[0].text.text, "孙任务");
        assert_eq!(doc.blocks[1].text.text, "子任务二");
        assert_eq!(doc.blocks[2].text.text, "同级任务");

        // Simulate reload from disk (fresh BlockIds!) before Toast Undo runs.
        let reloaded_md = crate::markdown::write_file(&doc, "", None);
        let mut reloaded = crate::markdown::parse_file(&reloaded_md, "清单", None);
        restore_deleted_block(&mut reloaded, deleted.clone()).unwrap();
        assert_eq!(crate::markdown::write_file(&reloaded, "", None), orig_md);

        // Also check byte-for-byte DocxXML round-trip when restored directly.
        let mut doc_xml_case = doc.clone();
        restore_deleted_block(&mut doc_xml_case, deleted.clone()).unwrap();
        assert_eq!(crate::docxml::serialize(&doc_xml_case), orig_xml);

        // 2) Graceful Undo when one hoisted child was edited before Undo:
        //    the edited child stays safely in place while the untouched child re-nests.
        let mut edited_doc = doc.clone();
        edited_doc.blocks[0].text = RichText::plain("子任务一（已修改）");
        restore_deleted_block(&mut edited_doc, deleted.clone()).unwrap();
        assert_eq!(edited_doc.blocks[0].text.text, "父任务");
        assert_eq!(edited_doc.blocks[0].children.len(), 1);
        assert_eq!(edited_doc.blocks[0].children[0].text.text, "子任务二");
        assert_eq!(edited_doc.blocks[1].text.text, "子任务一（已修改）");
        assert_eq!(edited_doc.blocks[2].text.text, "同级任务");

        // 3) Graceful Undo when one hoisted child was deleted before Undo.
        let mut shortened_doc = doc;
        shortened_doc.blocks.remove(0);
        restore_deleted_block(&mut shortened_doc, deleted).unwrap();
        assert_eq!(shortened_doc.blocks[0].text.text, "父任务");
        assert_eq!(shortened_doc.blocks[0].children.len(), 1);
        assert_eq!(shortened_doc.blocks[0].children[0].text.text, "子任务二");
        assert_eq!(shortened_doc.blocks[1].text.text, "同级任务");
    }

    #[test]
    fn batch_delete_parent_and_child_preserves_unselected_subtasks_and_undo() {
        let md = "\
- [ ] 父任务
    - [ ] 子任务一
        - [ ] 孙任务
    - [ ] 子任务二
- [ ] 保留任务
";
        let orig = crate::markdown::parse_file(md, "清单", None);
        let orig_md = crate::markdown::write_file(&orig, "", None);
        let tasks = orig.tasks_and_reminders();
        let parent_ref = tasks[0].block_ref.clone();
        let child1_ref = tasks[1].block_ref.clone();

        // Batch delete [parent, child1] while leaving grandchild & child2 unselected.
        let mut core = Core::new(orig.clone());
        let deleted = delete_blocks_with_origin_in_core(&mut core, &[parent_ref, child1_ref]).unwrap();
        assert_eq!(deleted.len(), 2);
        assert_eq!(core.doc.blocks.len(), 3);
        assert_eq!(core.doc.blocks[0].text.text, "孙任务");
        assert_eq!(core.doc.blocks[1].text.text, "子任务二");
        assert_eq!(core.doc.blocks[2].text.text, "保留任务");

        // Single Ctrl+Z reverts the entire batch delete!
        assert!(core.undo());
        assert_eq!(crate::markdown::write_file(&core.doc, "", None), orig_md);

        // Redo then test Toast/Store reverse-order batch restore (even after reload from disk).
        assert!(core.redo());
        let after_md = crate::markdown::write_file(&core.doc, "", None);
        let mut reloaded = crate::markdown::parse_file(&after_md, "清单", None);
        restore_deleted_blocks(&mut reloaded, deleted).unwrap();
        assert_eq!(crate::markdown::write_file(&reloaded, "", None), orig_md);
    }

    #[test]
    fn batch_primitives_preflight_fail_closed_and_single_checkpoint() {
        let md = "\
- [ ] 普通任务
- [ ] 每日例会 (@2026-12-06 09:00 every 1d)
- [ ] 子任务容器
    - [ ] 嵌套待办
";
        let orig = crate::markdown::parse_file(md, "清单", None);
        let orig_md = crate::markdown::write_file(&orig, "", None);
        let tasks = orig.tasks_and_reminders();
        let p0 = tasks[0].block_ref.clone();
        let p1 = tasks[1].block_ref.clone();
        let p3 = tasks[3].block_ref.clone();

        // 1) Preflight fail-closed: 1 stale pin out of 3 -> zero mutations across all batch ops.
        let mut core = Core::new(orig.clone());
        let gen0 = core.generation;
        assert!(set_todos_done_in_core(&mut core, &[p0.clone(), "#99~zzzz".into(), p3.clone()], true).is_err());
        assert_eq!(core.generation, gen0);
        assert!(snooze_blocks_reminder_in_core(&mut core, &[p0.clone(), "#99~zzzz".into()], ts(2026, 12, 7, 9, 0), true).is_err());
        assert_eq!(core.generation, gen0);
        // use_set_reminder == false fails closed when any target lacks a reminder.
        assert!(snooze_blocks_reminder_in_core(&mut core, &[p1.clone(), p0.clone()], ts(2026, 12, 6, 10, 0), false).is_err());
        assert_eq!(core.generation, gen0);
        assert!(delete_blocks_with_origin_in_core(&mut core, &[p0.clone(), "#99~zzzz".into()]).is_err());
        assert_eq!(core.generation, gen0);
        assert_eq!(crate::markdown::write_file(&core.doc, "", None), orig_md);

        // 2) Batch toggle: normal + repeating + nested child under one checkpoint.
        let prev_r1 = tasks[1].reminder;
        let res = set_todos_done_in_core(&mut core, &[p0.clone(), p1.clone(), p3.clone()], true).unwrap();
        assert_eq!(res.len(), 3);
        assert!(res[0].done && res[0].advanced_reminder.is_none());
        assert!(!res[1].done && res[1].advanced_reminder.is_some());
        assert!(res[2].done);
        // Single Ctrl+Z reverts all 3!
        assert!(core.undo());
        assert_eq!(crate::markdown::write_file(&core.doc, "", None), orig_md);
        // Redo then test restore_todos_state_in_core (used by cross-doc Toast Undo).
        assert!(core.redo());
        restore_todos_state_in_core(&mut core, &[
            (res[0].new_ref.clone(), false, None),
            (res[1].new_ref.clone(), false, prev_r1),
            (res[2].new_ref.clone(), false, None),
        ]).unwrap();
        assert_eq!(crate::markdown::write_file(&core.doc, "", None), orig_md);

        // 3) Batch snooze with use_set_reminder == true works on both untimed & timed todos.
        let target_ms = ts(2026, 12, 8, 9, 0);
        let snoozed_refs = snooze_blocks_reminder_in_core(&mut core, &[p0.clone(), p1.clone()], target_ms, true).unwrap();
        assert_eq!(snoozed_refs.len(), 2);
        let after_snooze = core.doc.tasks_and_reminders();
        assert_eq!(after_snooze[0].reminder.unwrap().expire, target_ms);
        assert_eq!(after_snooze[1].reminder.unwrap().expire, target_ms);
        assert_eq!(after_snooze[1].reminder.unwrap().repeat, Some(RepeatRule::Daily));
        // Undo via set_blocks_reminder_in_core strips reminder cleanly from untimed todo and restores timed one.
        set_blocks_reminder_in_core(&mut core, &[
            (snoozed_refs[0].clone(), None),
            (snoozed_refs[1].clone(), prev_r1),
        ]).unwrap();
        assert_eq!(crate::markdown::write_file(&core.doc, "", None), orig_md);
    }
}

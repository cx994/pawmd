use std::{collections::BTreeMap, rc::Rc};
use fdl_core::{spell, tags::{self, TagStat}};
use crate::app::Workspace;

#[derive(Default)]
pub(crate) struct TagIndex {
    pub nodes: BTreeMap<String, TagStat>,
    ranked: Vec<String>,
    spellings: BTreeMap<String, spell::Spelling>,
}

impl Workspace {
    pub(crate) fn tag_index(&self) -> Rc<TagIndex> {
        let generation = self.entries.generation();
        let mut cache = self.tag_index.borrow_mut();
        if cache.0 != generation {
            let nodes = tags::catalog(self.entries.iter());
            let mut ranked: Vec<_> = nodes.keys().cloned().collect();
            ranked.sort_by(|a, b| nodes[b].docs.len().cmp(&nodes[a].docs.len()).then(nodes[b].modified.cmp(&nodes[a].modified)).then(a.cmp(b)));
            let spellings = nodes.iter().filter_map(|(k, n)| spell::spelling(tag_leaf(&n.shown)).map(|s| (k.clone(), s))).collect();
            *cache = (generation, Rc::new(TagIndex { nodes, ranked, spellings }));
        }
        cache.1.clone()
    }
}

fn tag_leaf(tag: &str) -> &str { tag.rsplit('/').next().unwrap_or(tag) }

fn fuzzy(text: &str, query: &str) -> bool {
    let mut left = query.chars().peekable();
    for ch in text.chars() {
        if left.peek() == Some(&ch) { left.next(); }
    }
    left.peek().is_none()
}

impl TagIndex {
    pub fn suggestions(&self, query: &str, limit: usize) -> Vec<(&str, &TagStat)> {
        let (parent, leaf) = query.rsplit_once('/').map_or(("", query), |(p, l)| (p, l));
        let matches = |k: &str| {
            let rest = if parent.is_empty() { k } else { k.strip_prefix(parent)?.strip_prefix('/')? };
            if !parent.is_empty() && rest.contains('/') { return None }
            (rest.contains(leaf) || self.spellings.get(k).is_some_and(|s| s.finds(leaf)) || fuzzy(rest, leaf)).then_some(())
        };
        let mut out = vec![];
        if let Some((k, n)) = self.nodes.get_key_value(query) { out.push((k.as_str(), n)); }
        out.extend(self.ranked.iter().filter(|k| k.as_str() != query && matches(k).is_some()).take(limit.saturating_sub(out.len()))
            .map(|k| (k.as_str(), &self.nodes[k])));
        out
    }

    pub fn has(&self, key: &str, id: &str) -> bool { self.nodes.get(key).is_some_and(|n| n.docs.contains(id)) }
}

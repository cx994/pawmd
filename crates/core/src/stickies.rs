//! Library membership, independent of the machine's desktop pins.
use crate::store::Entry;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickySource { Folder, Collected }

#[derive(Default)]
pub struct StickyIndex {
    pub folder_ids: HashSet<String>,
    pub members: HashMap<String, StickySource>,
}

/// The app presents a library root as a synthetic top-level row; the store and CLI use None.
pub const TOP_ROW: &str = "top:";

pub fn is_root_parent(parent: Option<&str>) -> bool {
    parent.is_none_or(|p| p.starts_with(TOP_ROW))
}

/// Prefer the saved marked folder, otherwise a root folder, then path and id.
pub fn find_sticky_folder<'a>(entries: impl IntoIterator<Item = &'a Entry>, saved_id: &str) -> Option<String> {
    entries.into_iter().filter(|e| e.meta.folder.is_some() && e.meta.sticky)
        .min_by_key(|e| (e.id != saved_id, !is_root_parent(e.meta.parent.as_deref()), &e.meta.rel, &e.id))
        .map(|e| e.id.clone())
}

pub fn is_document(e: &Entry) -> bool { e.meta.folder.is_none() && e.meta.kind.is_doc() && !e.meta.local() }

impl StickyIndex {
    pub fn new(entries: &[Entry]) -> Self {
        let mut index = Self::default();
        let mut children: HashMap<&str, Vec<&Entry>> = HashMap::new();
        let mut folders = Vec::new();
        for e in entries {
            if let Some(p) = e.meta.parent.as_deref() { children.entry(p).or_default().push(e); }
            if e.meta.folder.is_some() && e.meta.sticky {
                index.folder_ids.insert(e.id.clone());
                folders.push(e);
            }
            if is_document(e) && e.meta.sticky { index.members.insert(e.id.clone(), StickySource::Collected); }
        }
        let mut visited = HashSet::new();
        while let Some(folder) = folders.pop() {
            if !visited.insert(folder.id.as_str()) { continue; }
            for e in children.get(folder.id.as_str()).into_iter().flatten().copied() {
                if e.meta.folder.is_some() { folders.push(e); }
                else if is_document(e) { index.members.insert(e.id.clone(), StickySource::Folder); }
            }
        }
        index
    }
}

pub fn membership(entry: &Entry, index: &StickyIndex) -> Option<StickySource> {
    index.members.get(&entry.id).copied()
}

pub fn sticky_docs<'a>(entries: &'a [Entry], index: &StickyIndex) -> Vec<(&'a Entry, StickySource)> {
    let mut docs: Vec<_> = entries.iter().filter_map(|e| Some((e, membership(e, index)?))).collect();
    docs.sort_by(|(a, _), (b, _)| b.meta.modified.cmp(&a.meta.modified).then_with(|| a.title.cmp(&b.title)).then_with(|| a.id.cmp(&b.id)));
    docs
}

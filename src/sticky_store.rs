//! Local-only per-machine sticky notes state, folder management, and one-time
//! migration of legacy root `桌面便签.md` into the dedicated `便签/` folder.
//!
//! Stored at `%LOCALAPPDATA%/pawmd/sticky_desktop.json` (or
//! `Store::settings_dir()/sticky_desktop.json` when `PAWMD_HOME` / `PAWMD_FOLDERS`
//! is set, matching `reminder_state.json`) so desktop pin lists and window
//! coordinates never pollute `.pawmd/meta/` across machines.

use crate::settings::tr;
use crate::store::Entry;
use gpui::{prelude::FluentBuilder, App, Bounds, Global, Pixels};
use serde::{Deserialize, Serialize};
use std::{cell::Ref, collections::{HashMap, HashSet}, path::PathBuf};
pub use fdl_core::stickies::{StickyIndex, StickySource, find_sticky_folder, is_root_parent, membership, sticky_docs};

pub const DEFAULT_CARD_W: f32 = 308.;
pub const DEFAULT_CARD_H: f32 = 340.;
pub const MIN_CARD_W: f32 = 240.;
pub const MIN_CARD_H: f32 = 180.;
pub const MAX_CARD_W: f32 = 640.;
pub const MAX_CARD_H: f32 = 820.;

/// Local-only per-machine state for sticky notes and desktop floating windows.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StickyDesktopState {
    /// Folder ID of the dedicated sticky notes folder (`便签/` / `Sticky Notes/`).
    pub folder_id: String,
    /// Document ID of the default quick-capture sticky note (`Alt+Q` Note mode).
    #[serde(skip_serializing_if = "String::is_empty")]
    default_doc_id: String,
    pub default_docs: HashMap<String, String>,
    /// Replaces the legacy global `migrated_membership` flag (ignored on read).
    #[serde(default)]
    pub migrated_libraries: HashSet<String>,
    /// Whether one-time migration of legacy root `桌面便签.md` has run.
    pub migrated_legacy_doc: bool,
    /// Temporarily hides all pinned desktop floating windows without clearing `pinned`.
    pub desktop_hidden: bool,
    /// Documents currently pinned to the desktop, each with its own local window state.
    pub pinned: Vec<PinnedSticky>,
    #[serde(default = "default_true")]
    pub rail_folded: bool,
    #[serde(default)]
    pub rail_anchor: Option<MonitorAnchor>,
    #[serde(default)]
    pub capsules: Vec<CapsuleRecord>,
    /// Persisted separately from `capsules` so older builds don't fail deserializing unknown `CapsuleKind` variants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub category_capsules: Vec<CapsuleRecord>,
    #[serde(default)]
    pub migrated_capsules: bool,
    #[serde(default)]
    pub note_capsules_folded: bool,
    #[serde(default)]
    pub category_capsules_folded: bool,
    #[serde(default)]
    pub capsules_hidden: bool,
    /// Category task lists popped out as independent always-on-desktop cards (supports multiple simultaneously).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_categories: Vec<PinnedCategoryCard>,
    /// Per-category local visual & write-target preferences keyed by `CategoryScope::pref_key()`.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub category_prefs: HashMap<String, CategoryPref>,
}

impl Default for StickyDesktopState {
    fn default() -> Self {
        Self {
            folder_id: String::new(),
            default_doc_id: String::new(),
            default_docs: HashMap::new(),
            migrated_libraries: HashSet::new(),
            migrated_legacy_doc: false,
            desktop_hidden: false,
            pinned: Vec::new(),
            rail_folded: true,
            rail_anchor: None,
            capsules: Vec::new(),
            category_capsules: Vec::new(),
            migrated_capsules: false,
            note_capsules_folded: false,
            category_capsules_folded: false,
            capsules_hidden: false,
            pinned_categories: Vec::new(),
            category_prefs: HashMap::new(),
        }
    }
}

pub type CapsuleId = String;
pub const MASTER_CAPSULE_ID: &str = "master";

pub fn note_capsule_id(doc_id: &str) -> CapsuleId { format!("note:{doc_id}") }

/// Filter identity for a category task capsule or popped-out category desktop card.
/// Defaults to aggregating across all open libraries (`filter_top: None`), while quick-add
/// writes go to an explicit per-category target document or library inbox (`CategoryPref`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(default)]
pub struct CategoryScope {
    pub category: fdl_core::tasks::TaskCategory,
    /// `None` = aggregate across all libraries (default); `Some(top)` = restrict to one library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_top: Option<String>,
}

impl CategoryScope {
    pub fn all(category: fdl_core::tasks::TaskCategory) -> Self {
        Self { category, filter_top: None }
    }

    pub fn pref_key(&self) -> String {
        self.category.stable_key()
    }

    pub fn pill_title(&self) -> String {
        match &self.category {
            fdl_core::tasks::TaskCategory::Untagged => tr("未分类", "Untagged").to_string(),
            fdl_core::tasks::TaskCategory::Tag(k) => format!("#{k}"),
        }
    }
}

pub fn category_capsule_id(scope: &CategoryScope) -> CapsuleId {
    let top_part = scope.filter_top.as_deref().unwrap_or("all");
    format!("cat:{top_part}:{}", scope.category.stable_key())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CategoryPref {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_top: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_doc_id: Option<String>,
}

/// One category task list popped out as an independent resizable floating desktop card.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PinnedCategoryCard {
    pub id: CapsuleId,
    pub scope: CategoryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f32; 4]>,
    #[serde(default = "default_opacity")]
    pub opacity: u8,
    #[serde(default = "default_true")]
    pub on_top: bool,
    #[serde(rename = "collapsed", default, with = "mode_as_collapsed")]
    pub mode: StickyDisplayMode,
    #[serde(default)]
    pub anchor: Option<MonitorAnchor>,
}

impl Default for PinnedCategoryCard {
    fn default() -> Self {
        Self {
            id: String::new(),
            scope: CategoryScope::default(),
            bounds: None,
            opacity: default_opacity(),
            on_top: true,
            mode: StickyDisplayMode::PoppedOut,
            anchor: None,
        }
    }
}

impl PinnedCategoryCard {
    pub fn set_placement(&mut self, bounds: [f32; 4], anchor: Option<MonitorAnchor>) {
        self.bounds = Some(bounds);
        self.anchor = anchor;
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CapsuleKind {
    #[default]
    Master,
    Note { doc_id: String },
    Category { scope: CategoryScope },
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CapsuleDock {
    Left,
    #[default]
    Right,
    Float,
}

impl CapsuleDock {
    pub fn from_pref(s: &str) -> Self {
        match s { "left" => Self::Left, "float" => Self::Float, _ => Self::Right }
    }
    pub fn as_pref(self) -> &'static str {
        match self { Self::Left => "left", Self::Right => "right", Self::Float => "float" }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CapsuleRecord {
    pub id: CapsuleId,
    pub kind: CapsuleKind,
    pub dock: CapsuleDock,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<MonitorAnchor>,
    #[serde(default = "default_opacity")]
    pub opacity: u8,
    #[serde(default = "default_true")]
    pub on_top: bool,
    #[serde(default)]
    pub hidden: bool,
}

impl Default for CapsuleRecord {
    fn default() -> Self {
        Self {
            id: MASTER_CAPSULE_ID.into(),
            kind: CapsuleKind::Master,
            dock: CapsuleDock::Right,
            anchor: None,
            opacity: default_opacity(),
            on_top: true,
            hidden: false,
        }
    }
}

impl CapsuleRecord {
    pub fn doc_id(&self) -> Option<&str> {
        match &self.kind {
            CapsuleKind::Note { doc_id } => Some(doc_id.as_str()),
            CapsuleKind::Master | CapsuleKind::Category { .. } => None,
        }
    }
}

/// One document pinned as an independent floating window on this machine's desktop.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PinnedSticky {
    pub doc_id: String,
    /// Logical outer card bounds `[x, y, w, h]` (excluding transparent shadow gutter).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f32; 4]>,
    /// Card surface opacity percentage (`55..=100`).
    #[serde(default = "default_opacity")]
    pub opacity: u8,
    /// Keep this sticky card above other windows.
    #[serde(default = "default_true")]
    pub on_top: bool,
    #[serde(rename = "collapsed", default, with = "mode_as_collapsed")]
    pub mode: StickyDisplayMode,
    #[serde(default)]
    pub anchor: Option<MonitorAnchor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StickyDisplayMode { Docked, #[default] PoppedOut }

mod mode_as_collapsed {
    use super::StickyDisplayMode;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(mode: &StickyDisplayMode, s: S) -> Result<S::Ok, S::Error> {
        (*mode == StickyDisplayMode::Docked).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<StickyDisplayMode, D::Error> {
        Ok(if bool::deserialize(d)? { StickyDisplayMode::Docked } else { StickyDisplayMode::PoppedOut })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorAnchor {
    pub display_uuid: String,
    pub x: f32,
    pub y: f32,
}

impl PinnedSticky {
    pub fn set_placement(&mut self, bounds: [f32; 4], anchor: Option<MonitorAnchor>) {
        self.bounds = Some(bounds);
        self.anchor = anchor;
    }
}

fn default_opacity() -> u8 { 94 }
fn default_true() -> bool { true }

impl Default for PinnedSticky {
    fn default() -> Self {
        Self {
            doc_id: String::new(),
            bounds: None,
            opacity: default_opacity(),
            on_top: true,
            mode: StickyDisplayMode::PoppedOut,
            anchor: None,
        }
    }
}

impl StickyDesktopState {
    pub fn is_pinned(&self, doc_id: &str) -> bool {
        self.pinned.iter().any(|p| p.doc_id == doc_id)
    }

    pub fn get_pinned(&self, doc_id: &str) -> Option<&PinnedSticky> {
        self.pinned.iter().find(|p| p.doc_id == doc_id)
    }

    pub fn get_pinned_mut(&mut self, doc_id: &str) -> Option<&mut PinnedSticky> {
        self.pinned.iter_mut().find(|p| p.doc_id == doc_id)
    }

    /// Pin `doc_id` to the desktop (no-op if already pinned), returning a reference to its record.
    pub fn pin(&mut self, doc_id: String, default_opacity: u8, default_on_top: bool) -> &mut PinnedSticky {
        if let Some(pos) = self.pinned.iter().position(|p| p.doc_id == doc_id) {
            return &mut self.pinned[pos];
        }
        self.pinned.push(PinnedSticky {
            doc_id,
            bounds: None,
            opacity: default_opacity.clamp(55, 100),
            on_top: default_on_top,
            mode: StickyDisplayMode::PoppedOut,
            anchor: None,
        });
        self.pinned.last_mut().unwrap()
    }

    /// Unpin `doc_id` from the desktop. Returns `true` if it had been pinned.
    pub fn unpin(&mut self, doc_id: &str) -> bool {
        let before = self.pinned.len();
        self.pinned.retain(|p| p.doc_id != doc_id);
        self.pinned.len() != before
    }

    pub fn reconcile(&mut self, ready: bool, mut confirmed_deleted: impl FnMut(&str) -> bool) -> Vec<String> {
        if !ready { return vec![]; }
        let mut removed = Vec::new();
        self.pinned.retain(|p| {
            if !confirmed_deleted(&p.doc_id) { return true; }
            removed.push(p.doc_id.clone());
            false
        });
        self.capsules.retain(|c| match &c.kind {
            CapsuleKind::Master | CapsuleKind::Category { .. } => true,
            CapsuleKind::Note { doc_id } => {
                if !confirmed_deleted(doc_id) { return true; }
                if !removed.contains(doc_id) { removed.push(doc_id.clone()); }
                false
            }
        });
        removed
    }

    pub fn capsule_visible(&self, c: &CapsuleRecord) -> bool {
        !self.capsules_hidden
            && !c.hidden
            && match &c.kind {
                CapsuleKind::Master => true,
                CapsuleKind::Note { .. } => !self.note_capsules_folded,
                CapsuleKind::Category { .. } => !self.category_capsules_folded,
            }
    }

    pub fn category_capsule(&self, scope: &CategoryScope) -> Option<&CapsuleRecord> {
        let id = category_capsule_id(scope);
        self.capsules.iter().find(|c| c.id == id)
    }

    pub fn has_category_capsule(&self, scope: &CategoryScope) -> bool {
        self.category_capsule(scope).is_some()
    }

    pub fn category_capsule_counts(&self) -> (usize, usize) {
        let mut visible = 0;
        let mut total = 0;
        for c in &self.capsules {
            if matches!(c.kind, CapsuleKind::Category { .. }) {
                total += 1;
                if !self.category_capsules_folded && !c.hidden { visible += 1; }
            }
        }
        (visible, total)
    }

    pub fn upsert_category_capsule(
        &mut self,
        scope: CategoryScope,
        dock: CapsuleDock,
        anchor: Option<MonitorAnchor>,
        opacity: u8,
        on_top: bool,
    ) -> &mut CapsuleRecord {
        let id = category_capsule_id(&scope);
        if let Some(pos) = self.capsules.iter().position(|c| c.id == id) {
            let cap = &mut self.capsules[pos];
            cap.hidden = false;
            if anchor.is_some() { cap.anchor = anchor; cap.dock = dock; }
            return &mut self.capsules[pos];
        }
        self.capsules.push(CapsuleRecord {
            id,
            kind: CapsuleKind::Category { scope },
            dock,
            anchor,
            opacity: opacity.clamp(55, 100),
            on_top,
            hidden: false,
        });
        self.capsules.last_mut().unwrap()
    }

    pub fn get_pinned_category(&self, cid: &str) -> Option<&PinnedCategoryCard> {
        self.pinned_categories.iter().find(|p| p.id == cid)
    }

    pub fn get_pinned_category_mut(&mut self, cid: &str) -> Option<&mut PinnedCategoryCard> {
        self.pinned_categories.iter_mut().find(|p| p.id == cid)
    }

    pub fn pin_category_card(&mut self, scope: CategoryScope, default_opacity: u8, default_on_top: bool) -> &mut PinnedCategoryCard {
        let id = category_capsule_id(&scope);
        if let Some(pos) = self.pinned_categories.iter().position(|p| p.id == id) {
            return &mut self.pinned_categories[pos];
        }
        self.pinned_categories.push(PinnedCategoryCard {
            id,
            scope,
            bounds: None,
            opacity: default_opacity.clamp(55, 100),
            on_top: default_on_top,
            mode: StickyDisplayMode::PoppedOut,
            anchor: None,
        });
        self.pinned_categories.last_mut().unwrap()
    }

    pub fn unpin_category_card(&mut self, cid: &str) -> bool {
        let before = self.pinned_categories.len();
        self.pinned_categories.retain(|p| p.id != cid);
        self.pinned_categories.len() != before
    }

    pub fn category_pref(&self, scope: &CategoryScope) -> CategoryPref {
        self.category_prefs.get(&scope.pref_key()).cloned().unwrap_or_default()
    }

    /// Separate `Category` capsules into `category_capsules` before writing JSON so older builds
    /// can still deserialize `capsules` without losing user desktop state.
    pub fn split_for_disk(&self) -> Self {
        let mut out = self.clone();
        let mut base = Vec::with_capacity(out.capsules.len());
        let mut cats = Vec::new();
        for c in out.capsules {
            if matches!(c.kind, CapsuleKind::Category { .. }) {
                cats.push(c);
            } else {
                base.push(c);
            }
        }
        out.capsules = base;
        out.category_capsules = cats;
        out
    }

    /// Merge persisted `category_capsules` back into `capsules` for unified runtime handling.
    pub fn merge_from_disk(&mut self) {
        let extra = std::mem::take(&mut self.category_capsules);
        for c in extra {
            if !self.capsules.iter().any(|cur| cur.id == c.id) {
                self.capsules.push(c);
            }
        }
    }

    pub fn capsule(&self, id: &str) -> Option<&CapsuleRecord> {
        self.capsules.iter().find(|c| c.id == id)
    }

    pub fn capsule_mut(&mut self, id: &str) -> Option<&mut CapsuleRecord> {
        self.capsules.iter_mut().find(|c| c.id == id)
    }

    pub fn note_capsule(&self, doc_id: &str) -> Option<&CapsuleRecord> {
        self.capsules.iter().find(|c| c.doc_id() == Some(doc_id))
    }

    pub fn has_note_capsule(&self, doc_id: &str) -> bool {
        self.note_capsule(doc_id).is_some()
    }

    pub fn has_visible_note_capsule(&self, doc_id: &str) -> bool {
        !self.note_capsules_folded && self.note_capsule(doc_id).is_some_and(|c| !c.hidden)
    }

    pub fn note_capsule_counts(&self) -> (usize, usize) {
        let mut visible = 0;
        let mut total = 0;
        for c in &self.capsules {
            if matches!(c.kind, CapsuleKind::Note { .. }) {
                total += 1;
                if !self.note_capsules_folded && !c.hidden { visible += 1; }
            }
        }
        (visible, total)
    }

    pub fn ensure_master_capsule(
        &mut self,
        dock: CapsuleDock,
        opacity: u8,
        on_top: bool,
        anchor: Option<MonitorAnchor>,
    ) -> &mut CapsuleRecord {
        if let Some(pos) = self.capsules.iter().position(|c| c.id == MASTER_CAPSULE_ID) {
            return &mut self.capsules[pos];
        }
        self.capsules.insert(0, CapsuleRecord {
            id: MASTER_CAPSULE_ID.into(),
            kind: CapsuleKind::Master,
            dock,
            anchor,
            opacity: opacity.clamp(55, 100),
            on_top,
            hidden: false,
        });
        &mut self.capsules[0]
    }

    pub fn upsert_note_capsule(
        &mut self,
        doc_id: String,
        dock: CapsuleDock,
        anchor: Option<MonitorAnchor>,
        opacity: u8,
        on_top: bool,
    ) -> &mut CapsuleRecord {
        let id = note_capsule_id(&doc_id);
        if let Some(pos) = self.capsules.iter().position(|c| c.id == id) {
            let cap = &mut self.capsules[pos];
            cap.hidden = false;
            if anchor.is_some() { cap.anchor = anchor; cap.dock = dock; }
            return &mut self.capsules[pos];
        }
        self.capsules.push(CapsuleRecord {
            id,
            kind: CapsuleKind::Note { doc_id },
            dock,
            anchor,
            opacity: opacity.clamp(55, 100),
            on_top,
            hidden: false,
        });
        self.capsules.last_mut().unwrap()
    }

    pub fn remove_capsule(&mut self, id: &str) -> bool {
        let before = self.capsules.len();
        self.capsules.retain(|c| c.id != id);
        self.capsules.len() != before
    }

    pub fn remove_note_capsule(&mut self, doc_id: &str) -> bool {
        let before = self.capsules.len();
        self.capsules.retain(|c| c.doc_id() != Some(doc_id));
        self.capsules.len() != before
    }

    pub fn migrate_legacy_capsules(&mut self, dock: CapsuleDock, default_y: f32, opacity: u8, on_top: bool) {
        if self.migrated_capsules { return; }
        self.migrated_capsules = true;
        if !self.capsules.is_empty() { return; }
        let master_anchor = self.rail_anchor.clone();
        self.ensure_master_capsule(dock, opacity, on_top, master_anchor.clone());
        let base_y = master_anchor.as_ref().map_or(default_y, |a| a.y);
        let docked_ids: Vec<(String, u8, bool)> = self.pinned.iter()
            .filter(|p| p.mode == StickyDisplayMode::Docked)
            .map(|p| (p.doc_id.clone(), p.opacity, p.on_top))
            .collect();
        for (ix, (doc_id, op, top)) in docked_ids.into_iter().enumerate() {
            let anchor = master_anchor.as_ref().map(|a| MonitorAnchor {
                display_uuid: a.display_uuid.clone(),
                x: a.x,
                y: base_y + (ix as f32 + 1.) * 38.,
            });
            self.upsert_note_capsule(doc_id, dock, anchor, op, top);
        }
    }

}

/// Compute cascaded default bounds `[x, y, w, h]` for a newly pinned desktop sticky card,
/// inset from the right screen edge so it doesn't cover the edge capsule.
pub fn next_cascade_bounds(existing: &[PinnedSticky], area: Bounds<Pixels>) -> [f32; 4] {
    let ax = f32::from(area.origin.x);
    let ay = f32::from(area.origin.y);
    let aw = f32::from(area.size.width);
    let ah = f32::from(area.size.height);

    let w = DEFAULT_CARD_W.min((aw - 40.).max(MIN_CARD_W));
    let h = DEFAULT_CARD_H.min((ah - 60.).max(MIN_CARD_H));

    // Anchor near top-right with breathing room for the right-docked capsule (~160px),
    // stepping slightly left and down for each open sticky window.
    let base_x = (ax + aw - w - 168.).max(ax + 24.);
    let base_y = ay + 64.;
    let slot = existing.len() % 8;
    let step = slot as f32;
    let x = (base_x - step * 28.).clamp(ax + 16., (ax + aw - w - 16.).max(ax + 16.));
    let y = (base_y + step * 28.).clamp(ay + 16., (ay + ah - h - 24.).max(ay + 16.));
    [x.round(), y.round(), w.round(), h.round()]
}

/// Compute cascaded default bounds `[x, y, w, h]` for a newly popped-out desktop category task card.
pub fn next_category_card_bounds(existing_count: usize, area: Bounds<Pixels>) -> [f32; 4] {
    let ax = f32::from(area.origin.x);
    let ay = f32::from(area.origin.y);
    let aw = f32::from(area.size.width);
    let ah = f32::from(area.size.height);

    let w = 324f32.min((aw - 40.).max(MIN_CARD_W));
    let h = 380f32.min((ah - 60.).max(MIN_CARD_H));

    let base_x = (ax + aw - w - 180.).max(ax + 24.);
    let base_y = ay + 72.;
    let slot = existing_count % 8;
    let step = slot as f32;
    let x = (base_x - step * 32.).clamp(ax + 16., (ax + aw - w - 16.).max(ax + 16.));
    let y = (base_y + step * 32.).clamp(ay + 16., (ay + ah - h - 24.).max(ay + 16.));
    [x.round(), y.round(), w.round(), h.round()]
}

/// Clamp remembered card bounds `[x, y, w, h]` into `area`.
pub fn clamp_card_bounds(raw: [f32; 4], area: Bounds<Pixels>) -> [f32; 4] {
    let ax = f32::from(area.origin.x);
    let ay = f32::from(area.origin.y);
    let aw = f32::from(area.size.width);
    let ah = f32::from(area.size.height);

    let w = if raw[2].is_finite() { raw[2] } else { DEFAULT_CARD_W }
        .clamp(MIN_CARD_W, MAX_CARD_W.min((aw - 32.).max(MIN_CARD_W)));
    let h = if raw[3].is_finite() { raw[3] } else { DEFAULT_CARD_H }
        .clamp(MIN_CARD_H, MAX_CARD_H.min((ah - 48.).max(MIN_CARD_H)));
    let x = if raw[0].is_finite() { raw[0] } else { ax + 40. }
        .clamp(ax + 8., (ax + aw - w - 8.).max(ax + 8.));
    let y = if raw[1].is_finite() { raw[1] } else { ay + 64. }
        .clamp(ay + 8., (ay + ah - h - 8.).max(ay + 8.));
    [x.round(), y.round(), w.round(), h.round()]
}

pub fn state_path() -> PathBuf {
    if std::env::var_os("PAWMD_HOME").is_some() || std::env::var_os("PAWMD_FOLDERS").is_some() {
        return crate::store::Store::settings_dir().join("sticky_desktop.json");
    }
    dirs::data_local_dir()
        .unwrap_or_else(fdl_core::vfs::temp_dir)
        .join("pawmd")
        .join("sticky_desktop.json")
}

pub fn load_state() -> StickyDesktopState {
    let path = state_path();
    let mut state = fdl_core::vfs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<StickyDesktopState>(&b).ok())
        .unwrap_or_default();
    state.merge_from_disk();
    let prefs = crate::settings::prefs();
    if state.default_docs.is_empty() && state.default_doc_id.is_empty() {
        let legacy = prefs.sticky_note_doc;
        if !legacy.is_empty() {
            state.default_doc_id = legacy;
        }
    }
    state.migrate_legacy_capsules(
        CapsuleDock::from_pref(&prefs.sticky_dock),
        prefs.sticky_y,
        prefs.sticky_opacity,
        prefs.sticky_on_top,
    );
    state
}

pub fn save_state(state: &StickyDesktopState) {
    let path = state_path();
    if let Some(dir) = path.parent() {
        let _ = fdl_core::vfs::create_dir_all(dir);
    }
    let disk = state.split_for_disk();
    if let Ok(bytes) = serde_json::to_vec_pretty(&disk) {
        let _ = fdl_core::vfs::write(&path, bytes);
    }
}

/// Global in-memory cache of `StickyDesktopState` synchronized with `sticky_desktop.json`.
pub struct StickyStateGlobal(pub StickyDesktopState);
impl Global for StickyStateGlobal {}

#[derive(Default)]
struct StickySaveTask(Option<gpui::Task<()>>);
impl Global for StickySaveTask {}

pub fn state(cx: &App) -> StickyDesktopState {
    cx.try_global::<StickyStateGlobal>()
        .map(|g| g.0.clone())
        .unwrap_or_else(load_state)
}

pub fn with_state<R>(cx: &App, f: impl FnOnce(&StickyDesktopState) -> R) -> R {
    if let Some(g) = cx.try_global::<StickyStateGlobal>() {
        f(&g.0)
    } else {
        f(&load_state())
    }
}

pub fn init(cx: &mut App) {
    if !cx.has_global::<StickyStateGlobal>() {
        cx.set_global(StickyStateGlobal(load_state()));
    }
    if !cx.has_global::<StickySaveTask>() {
        cx.set_global(StickySaveTask::default());
    }
}

pub fn mutate<R>(cx: &mut App, f: impl FnOnce(&mut StickyDesktopState) -> R) -> R {
    init(cx);
    let g = cx.global_mut::<StickyStateGlobal>();
    let before = g.0.clone();
    let r = f(&mut g.0);
    if g.0 != before {
        save_state(&g.0);
    }
    r
}

/// Update in-memory `StickyDesktopState` immediately and coalesce disk writes onto a
/// background executor so fold/retract/drag interactions never stall the UI thread.
pub fn mutate_deferred<R>(cx: &mut App, f: impl FnOnce(&mut StickyDesktopState) -> R) -> R {
    init(cx);
    let g = cx.global_mut::<StickyStateGlobal>();
    let before = g.0.clone();
    let r = f(&mut g.0);
    if g.0 != before {
        schedule_save(cx);
    }
    r
}

pub fn schedule_save(cx: &mut App) {
    init(cx);
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(std::time::Duration::from_millis(180)).await;
        let snapshot = cx.update(|cx| cx.try_global::<StickyStateGlobal>().map(|g| g.0.clone()));
        if let Some(state) = snapshot {
            cx.background_executor().spawn(async move { save_state(&state); }).await;
        }
    });
    cx.global_mut::<StickySaveTask>().0 = Some(task);
}

/// Update in-memory `StickyDesktopState` without synchronous disk I/O (used during drag/resize);
/// pair with a debounced `flush_state(cx)` call.
pub fn mutate_in_memory<R>(cx: &mut App, f: impl FnOnce(&mut StickyDesktopState) -> R) -> R {
    init(cx);
    let g = cx.global_mut::<StickyStateGlobal>();
    f(&mut g.0)
}

pub fn flush_state(cx: &App) {
    if let Some(g) = cx.try_global::<StickyStateGlobal>() {
        save_state(&g.0);
    }
}

/// Pure decision helper for one-time migration of legacy root `桌面便签.md`.
/// Returns `(legacy_doc_id, should_move_into_folder)`.
pub fn plan_legacy_migration(
    entries: &[Entry],
    folder_id: &str,
    pref_doc_id: &str,
) -> Option<(String, bool)> {
    let legacy = if !pref_doc_id.is_empty() {
        entries.iter().find(|e| e.id == pref_doc_id && e.meta.folder.is_none())
    } else {
        None
    }
    .or_else(|| {
        entries.iter().find(|e| {
            e.meta.folder.is_none()
                && is_root_parent(e.meta.parent.as_deref())
                && (e.title == "桌面便签" || e.title.eq_ignore_ascii_case("sticky note"))
        })
    })?;

    let folder_entry = entries.iter().find(|e| e.id == folder_id && e.meta.folder.is_some())?;
    if legacy.meta.parent.as_deref() == Some(folder_id) {
        return Some((legacy.id.clone(), false));
    }
    // Only auto-move if it currently sits at root in the same top-level folder and has no name collision inside `便签/`.
    let same_top = legacy.top == folder_entry.top;
    let at_root = is_root_parent(legacy.meta.parent.as_deref());
    let has_collision = entries.iter().any(|e| {
        e.meta.folder.is_none()
            && e.meta.parent.as_deref() == Some(folder_id)
            && e.title.eq_ignore_ascii_case(&legacy.title)
    });
    Some((legacy.id.clone(), same_top && at_root && !has_collision))
}

impl crate::app::Workspace {
    pub(crate) fn sticky_index(&self) -> Ref<'_, StickyIndex> {
        let generation = self.entries.generation();
        if self.sticky_index.borrow().0 != generation {
            self.sticky_index.replace((generation, StickyIndex::new(&self.entries)));
        }
        Ref::map(self.sticky_index.borrow(), |c| &c.1)
    }
}

fn legacy_folder(entries: &[Entry], saved_id: &str) -> Option<String> {
    entries.iter().filter(|e| e.meta.folder.is_some()
        && (e.id == saved_id || is_root_parent(e.meta.parent.as_deref())
            && (e.title == "便签" || e.title.eq_ignore_ascii_case("sticky notes"))))
        .min_by_key(|e| (e.id != saved_id, &e.meta.rel, &e.id)).map(|e| e.id.clone())
}

fn membership_migration(groups: &[(String, Vec<Entry>)], state: &StickyDesktopState) -> Vec<(String, Vec<String>)> {
    groups.iter().filter(|(top, _)| !state.migrated_libraries.contains(top)).map(|(top, rows)| {
        let mut mark = Vec::new();
        let mut entries = rows.clone();
        if find_sticky_folder(&entries, &state.folder_id).is_none()
            && let Some(id) = legacy_folder(&entries, &state.folder_id)
            && let Some(e) = entries.iter_mut().find(|e| e.id == id)
        {
            e.meta.sticky = true;
            mark.push(id);
        }
        let index = StickyIndex::new(&entries);
        mark.extend(entries.iter().filter(|e| fdl_core::stickies::is_document(e)
            && state.is_pinned(&e.id) && membership(e, &index).is_none()).map(|e| e.id.clone()));
        (top.clone(), mark)
    }).collect()
}

pub fn migrate_membership(cx: &mut App) -> anyhow::Result<()> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else { return Ok(()) };
    if store.loading() { return Ok(()); }
    let tops: HashSet<_> = store.top_keys_dirs().into_iter().map(|(key, _)| key).collect();
    let plans = with_state(cx, |st| store.listed(|groups| membership_migration(groups, st)));
    let mut changed = false;
    let result = (|| {
        for (top, ids) in plans.into_iter().filter(|(top, _)| tops.contains(top)) {
            for id in ids {
                store.set_sticky(&id, true)?;
                changed = true;
            }
            mutate(cx, |s| { s.migrated_libraries.insert(top); });
        }
        Ok(())
    })();
    if changed { sync_entries_to_workspaces(cx); }
    result
}

fn folder_for(cx: &mut App, top: Option<&str>) -> anyhow::Result<String> {
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    anyhow::ensure!(!store.loading(), "{}", tr("文档库尚未打开", "The library is still loading"));
    migrate_membership(cx)?;
    let mut entries = store.listed_rows();
    if let Some(top) = top { entries.retain(|e| e.top == top); }
    let id = if let Some(id) = find_sticky_folder(&entries, &state(cx).folder_id) { id }
    else {
        let parent = top.map(crate::shared_store::top_row);
        let id = store.create_folder(tr("便签", "Sticky Notes"), parent.as_deref())?;
        store.set_sticky(&id, true)?;
        sync_entries_to_workspaces(cx);
        id
    };
    mutate(cx, |s| s.folder_id = id.clone());
    migrate_legacy_sticky_doc(&id, cx)?;
    Ok(id)
}

pub fn ensure_sticky_folder(cx: &mut App) -> anyhow::Result<String> { folder_for(cx, None) }

fn migrate_legacy_sticky_doc(folder_id: &str, cx: &mut App) -> anyhow::Result<()> {
    let st = state(cx);
    if st.migrated_legacy_doc { return Ok(()); }
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else { return Ok(()) };
    let entries = store.listed_rows();
    if let Some((id, move_it)) = plan_legacy_migration(&entries, folder_id, &st.default_doc_id) {
        if move_it {
            store.set_parent(&id, Some(folder_id))?;
            sync_entries_to_workspaces(cx);
        }
        let entries = store.listed_rows();
        if StickyIndex::new(&entries).members.contains_key(&id) && let Some(top) = store.top_of(&id) {
            mutate(cx, |s| { s.default_docs.entry(top).or_insert(id); });
        }
    }
    mutate(cx, |s| s.migrated_legacy_doc = true);
    Ok(())
}

fn preferred_id<'a>(s: &'a StickyDesktopState, key: &str) -> &'a str {
    s.default_docs.get(key).map_or(s.default_doc_id.as_str(), String::as_str)
}

pub fn default_sticky_entry<'a>(entries: &'a [Entry], index: &StickyIndex, top: &str, state: &StickyDesktopState) -> Option<&'a Entry> {
    let id = preferred_id(state, top);
    entries.iter().find(|e| e.top == top && e.id == id && index.members.contains_key(id))
}

fn with_default_target<R>(cx: &App, f: impl FnOnce(&str, Option<&Entry>) -> R) -> Option<R> {
    let store = cx.try_global::<crate::shared_store::SharedStore>()?;
    let key = store.active_top()?;
    Some(with_state(cx, |s| store.listed(|groups| {
        let id = preferred_id(s, &key);
        let entry = groups.iter().find(|(top, _)| top == &key).and_then(|(_, rows)| {
            rows.iter().find(|e| e.id == id && fdl_core::stickies::is_document(e))
                .filter(|e| e.meta.sticky || StickyIndex::new(rows).members.contains_key(id))
        });
        f(id, entry)
    })))
}

pub fn default_target_missing(cx: &App) -> bool {
    with_default_target(cx, |id, entry| !id.is_empty() && entry.is_none()).unwrap_or(false)
}

pub fn default_sticky_id(cx: &App) -> Option<String> {
    with_default_target(cx, |_, entry| entry.map(|e| e.id.clone())).flatten()
}

pub fn ensure_default_sticky_doc(cx: &mut App) -> anyhow::Result<String> {
    if let Some(id) = default_sticky_id(cx) {
        if with_state(cx, |s| s.default_doc_id == id) { set_default_sticky_doc(&id, cx); }
        return Ok(id);
    }
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let folder_id = folder_for(cx, store.active_top().as_deref())?;
    if let Some(id) = default_sticky_id(cx) { return Ok(id); }
    let entries = store.listed_rows();
    let id = if let Some(e) = entries.iter().find(|e| fdl_core::stickies::is_document(e)
        && e.meta.parent.as_deref() == Some(&folder_id)
        && (e.title == "速记" || e.title == "桌面便签" || e.title.eq_ignore_ascii_case("quick sticky") || e.title.eq_ignore_ascii_case("sticky note")))
    {
        e.id.clone()
    } else {
        let doc = fdl_core::model::Document {
            title: fdl_core::model::RichText::plain(tr("速记", "Quick Sticky")),
            ..Default::default()
        };
        let id = store.create_markdown_in(&doc, "", Some(&folder_id))?;
        sync_entries_to_workspaces(cx);
        id
    };
    set_default_sticky_doc(&id, cx);
    Ok(id)
}

/// The target is remembered against the library containing it, not the window in front.
pub fn set_default_sticky_doc(doc_id: &str, cx: &mut App) {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>() else { return };
    let Some(top) = store.top_of(doc_id) else { return };
    mutate(cx, |s| {
        s.default_docs.insert(top, doc_id.to_string());
        if s.default_doc_id == doc_id { s.default_doc_id.clear(); }
    });
}

pub fn default_sticky_label(cx: &App) -> String {
    with_default_target(cx, |_, entry| entry.map(|e| {
        let ext = if e.meta.markdown { ".md" } else { "" };
        format!("{}{ext}", fdl_core::model::display_title(&e.title))
    })).flatten().unwrap_or_else(|| tr("便签/速记.md", "Sticky Notes/Quick Sticky.md").to_string())
}

/// Create a brand-new Markdown sticky note inside `便签/`.
pub fn create_sticky_note(title: Option<&str>, initial_line: Option<&str>, cx: &mut App) -> anyhow::Result<String> {
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let folder_id = folder_for(cx, store.active_top().as_deref())?;
    let clean_title = title.map(str::trim).filter(|s| !s.is_empty());
    let title_str = match clean_title {
        Some(t) => t.to_string(),
        None => {
            let now_s = crate::time::now();
            let (_, mo, d, h, mi) = crate::time::civil(now_s);
            let prefix = tr("便签", "Sticky");
            format!("{prefix} {mo:02}-{d:02} {h:02}:{mi:02}")
        }
    };
    let mut doc = fdl_core::model::Document {
        title: fdl_core::model::RichText::plain(&title_str),
        ..Default::default()
    };
    if let Some(line) = initial_line.map(str::trim).filter(|s| !s.is_empty()) {
        let blocks = fdl_core::paste::markdown_to_blocks(
            line,
            fdl_core::paste::Off { file: true, ..Default::default() },
        );
        if !blocks.is_empty() {
            doc.blocks = blocks;
        }
    }
    let id = store.create_markdown_in(&doc, "", Some(&folder_id))?;
    sync_entries_to_workspaces(cx);
    Ok(id)
}

pub fn flush_open_workspace(doc_id: &str, cx: &mut App) -> anyhow::Result<()> {
    for ws in cx.windows().into_iter().filter_map(|h| h.downcast::<crate::app::Workspace>()) {
        let flushed = ws.update(cx, |w, _, cx| {
            !w.unsaved || !w.current.as_deref().is_some_and(|c| w.store.same_file(c, doc_id)) || (w.flush(cx) && !w.unsaved)
        })?;
        anyhow::ensure!(flushed, "{}", tr("主窗口的修改未能保存；请先处理保存错误。", "Save the pending changes in the main window before editing this note."));
    }
    Ok(())
}

/// Append a Markdown line (text, `- item`, `1. item`, or `- [ ] todo`) to `doc_id`.
pub fn append_line_to_doc(doc_id: &str, line: &str, cx: &mut App) -> anyhow::Result<()> {
    let line = line.trim();
    if line.is_empty() { return Ok(()); }
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    flush_open_workspace(doc_id, cx)?;
    store.with(Some(doc_id), |s| {
        let mut doc = s.load(doc_id)?;
        let mut blocks = fdl_core::paste::markdown_to_blocks(
            line,
            fdl_core::paste::Off { file: true, ..Default::default() },
        );
        if blocks.is_empty() {
            blocks.push(fdl_core::model::Block::text(line));
        }
        if matches!(
            doc.blocks.as_slice(),
            [only] if only.kind == fdl_core::model::BlockKind::Text && only.text.is_empty() && only.children.is_empty()
        ) {
            doc.blocks = blocks;
        } else {
            doc.blocks.extend(blocks);
        }
        s.save(doc_id, &doc)?;
        Ok(())
    })?;
    sync_doc_to_workspaces(doc_id, cx);
    crate::reminder_service::poke(cx);
    crate::sticky_note::refresh_doc(doc_id, cx);
    Ok(())
}

/// A source path, relative to a marked folder for its own documents.
pub fn source_label(entries: &[Entry], entry: &Entry, source: StickySource) -> Option<String> {
    let mut parts = Vec::new();
    let mut cur = entry.meta.parent.as_deref();
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = cur {
        if !seen.insert(id) { break; }
        let Some(parent) = entries.iter().find(|e| e.id == id) else { break };
        if source == StickySource::Folder && parent.meta.sticky { break; }
        parts.push(fdl_core::model::display_title(&parent.title));
        cur = parent.meta.parent.as_deref();
    }
    if parts.is_empty() { return (source == StickySource::Collected).then(|| tr("根目录", "Root").to_string()); }
    parts.reverse();
    Some(parts.join(" / "))
}

pub fn collected_label(id: &str, cx: &App) -> Option<String> {
    let store = cx.try_global::<crate::shared_store::SharedStore>()?;
    let entries = store.listed_rows();
    let entry = entries.iter().find(|e| e.id == id && e.meta.sticky)?;
    (membership(entry, &StickyIndex::new(&entries)) == Some(StickySource::Collected))
        .then(|| source_label(&entries, entry, StickySource::Collected)).flatten()
}

pub fn library_members(cx: &App) -> Vec<(String, String)> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>() else { return vec![] };
    let entries = store.listed_rows();
    sticky_docs(&entries, &StickyIndex::new(&entries)).into_iter().map(|(e, _)| (e.id.clone(), e.title.clone())).collect()
}

pub fn is_library_member(id: &str, cx: &App) -> bool {
    cx.try_global::<crate::shared_store::SharedStore>().is_some_and(|store| store.listed(|groups| {
        groups.iter().any(|(_, rows)| rows.iter().find(|e| e.id == id)
            .is_some_and(|e| fdl_core::stickies::is_document(e)
                && (e.meta.sticky || StickyIndex::new(rows).members.contains_key(id))))
    }))
}

pub fn set_collection(ids: &[&str], on: bool, cx: &mut App) -> anyhow::Result<()> {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else { anyhow::bail!("文档库尚未打开") };
    let requested: HashSet<_> = ids.iter().copied().collect();
    let planned: HashMap<_, _> = store.listed(|groups| {
        let mut planned = HashMap::new();
        for (_, rows) in groups {
            let mut picked = rows.iter().filter(|e| requested.contains(e.id.as_str()) && fdl_core::stickies::is_document(e)).peekable();
            if picked.peek().is_none() { continue; }
            let index = StickyIndex::new(rows);
            planned.extend(picked.map(|e| (e.id.clone(), membership(e, &index))));
        }
        planned
    });
    let mut changed = false;
    let mut removed = HashSet::new();
    let result = (|| {
        for &id in ids {
            match planned.get(id) {
                None => anyhow::bail!("{}", tr("文档不在库中", "The document is not in the library")),
                Some(Some(StickySource::Folder)) => anyhow::ensure!(on, "{}", tr("位于便签夹", "In the Stickies folder")),
                Some(source) => {
                    if source.is_some() != on {
                        store.set_sticky(id, on)?;
                        changed = true;
                    }
                    if !on { removed.insert(id); }
                }
            }
        }
        Ok(())
    })();
    let unpinned = crate::sticky_note::clear_collection_pins(&removed, cx);
    if changed { sync_entries_to_workspaces(cx); }
    if changed || unpinned { crate::sticky_note::refresh(cx); }
    result
}

pub fn change_collection(ids: Vec<String>, on: bool, cx: &mut App) {
    if let Err(e) = set_collection(&ids.iter().map(String::as_str).collect::<Vec<_>>(), on, cx) {
        let msg = crate::settings::diagnostic(&e.to_string());
        crate::reminder_service::report_feedback(crate::design::Toast::new(crate::design::ToastTone::Error, msg.clone()), msg, false, cx);
    }
}

impl crate::app::Workspace {
    pub(crate) fn sticky_row(&self, key: &'static str, id: &str) -> crate::design::MenuItem {
        let source = self.sticky_index().members.get(id).copied();
        let locked = source == Some(StickySource::Folder);
        let allowed = self.entries.iter().any(|e| e.id == id && fdl_core::stickies::is_document(e));
        crate::design::MenuItem::new(key).icon("sticky-note")
            .label(tr("加入便签", "Add to Stickies"))
            .when(locked, |m| m.description(tr("位于便签夹", "In the Stickies folder")))
            .checked(source.is_some()).disabled(locked || !allowed)
    }
}

pub fn sync_entries_to_workspaces(cx: &mut App) {
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else { return };
    let entries = store.list();
    for handle in cx.windows() {
        if let Some(ws) = handle.downcast::<crate::app::Workspace>() {
            let entries = entries.clone();
            let _ = ws.update(cx, |w, _, cx| {
                w.entries.set(entries);
                w.sort();
                w.reapply_pending_tree_writes();
                cx.notify();
            });
        }
    }
}

pub fn sync_doc_to_workspaces(doc_id: &str, cx: &mut App) {
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else { return };
    let entries = store.list();
    for handle in cx.windows() {
        if let Some(ws) = handle.downcast::<crate::app::Workspace>() {
            let entries = entries.clone();
            let doc_id = doc_id.to_string();
            let _ = ws.update(cx, |w, _, cx| {
                w.entries.set(entries);
                w.sort();
                if w.current.as_deref().is_some_and(|c| w.store.same_file(c, &doc_id))
                    && let Ok(doc) = w.store.load(&doc_id)
                {
                    let core = crate::editor::core::Core::new(doc);
                    if let Some(ed) = &w.editor {
                        ed.update(cx, |e, cx| e.receive_document(&core, cx));
                    }
                    w.unsaved = false;
                }
                cx.notify();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Entry, Meta};
    use gpui::{Bounds, point, px, size};

    fn make_entry(id: &str, title: &str, folder: Option<&str>, parent: Option<&str>, top: &str) -> Entry {
        Entry {
            id: id.into(),
            meta: Meta {
                folder: folder.map(str::to_string),
                parent: parent.map(str::to_string),
                markdown: folder.is_none(),
                ..Meta::default()
            },
            title: title.into(),
            icon: None,
            body: "".into(),
            reminders: vec![],
            tasks: vec![],
            links: vec![], tags: vec![],
            note: None,
            top: top.into(),
        }
    }

    fn folder_entry(id: &str, title: &str, top: &str) -> Entry {
        make_entry(id, title, Some(title), None, top)
    }

    fn doc_entry(id: &str, title: &str, parent: Option<&str>, top: &str) -> Entry {
        make_entry(id, title, None, parent, top)
    }

    #[test]
    fn descendants_and_collected_have_distinct_sources() {
        let mut f = folder_entry("f", "Renamed", "t1");
        f.meta.sticky = true;
        let mut child = folder_entry("child", "Meetings", "t1");
        child.meta.parent = Some("f".into());
        let mut nested = doc_entry("nested", "Nested", Some("child"), "t1");
        nested.meta.sticky = true;
        let mut outside = doc_entry("outside", "Collected", None, "t2");
        outside.meta.sticky = true;
        let rows = [f, child, nested, outside, doc_entry("plain", "Plain", None, "t2")];
        let index = StickyIndex::new(&rows);
        assert_eq!(membership(&rows[2], &index), Some(StickySource::Folder));
        assert_eq!(source_label(&rows, &rows[2], StickySource::Folder).as_deref(), Some("Meetings"));
        assert_eq!(membership(&rows[3], &index), Some(StickySource::Collected));
        assert_eq!(sticky_docs(&rows, &index).len(), 2);
    }

    fn migration_rows(top: &str) -> (String, Vec<Entry>) {
        let folder = format!("{top}-folder");
        (top.into(), vec![folder_entry(&folder, "便签", top),
            doc_entry(&format!("{top}-inside"), "Inside", Some(&folder), top),
            doc_entry(&format!("{top}-outside"), "Outside", None, top),
            doc_entry(&format!("{top}-plain"), "Plain", None, top)])
    }

    #[test]
    fn membership_upgrade_migrates_each_open_library() {
        let mut st: StickyDesktopState = serde_json::from_str(r#"{"migrated_membership":true}"#).unwrap();
        for id in ["a-inside", "b-inside", "a-outside", "b-outside"] { st.pin(id.into(), 90, true); }
        let groups = [migration_rows("a"), migration_rows("b")];
        assert_eq!(membership_migration(&groups, &st), [
            ("a".to_string(), vec!["a-folder".to_string(), "a-outside".to_string()]),
            ("b".to_string(), vec!["b-folder".to_string(), "b-outside".to_string()]),
        ]);
    }

    #[test]
    fn switching_libraries_skips_only_the_previously_migrated_library() {
        let mut st = StickyDesktopState::default();
        st.pin("b-outside".into(), 90, true);
        let first = membership_migration(&[migration_rows("a")], &st);
        assert_eq!(first, [("a".to_string(), vec!["a-folder".to_string()])]);
        st.migrated_libraries.extend(first.into_iter().map(|(top, _)| top));
        let st: StickyDesktopState = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        let second = membership_migration(&[migration_rows("a"), migration_rows("b")], &st);
        assert_eq!(second, [("b".to_string(), vec!["b-folder".to_string(), "b-outside".to_string()])]);
        assert!(st.is_pinned("b-outside"));
    }

    #[test]
    fn marked_folder_selection_prefers_saved_then_root_path_and_id() {
        let mut rows = [folder_entry("nested", "Nested", "a"), folder_entry("z", "Z", "a"),
            folder_entry("b", "A", "a"), folder_entry("a", "A", "a")];
        rows[0].meta.parent = Some("z".into());
        rows[1].meta.rel = "Z/".into();
        rows[2].meta.rel = "A/".into();
        rows[3].meta.rel = "A/".into();
        rows[3].meta.parent = Some(crate::shared_store::top_row("a"));
        for row in &mut rows { row.meta.sticky = true; }
        assert_eq!(find_sticky_folder(&rows, "nested").as_deref(), Some("nested"));
        assert_eq!(find_sticky_folder(&rows, "lost").as_deref(), Some("a"));
        assert_eq!(find_sticky_folder(rows.iter().rev(), "").as_deref(), Some("a"));
    }

    #[test]
    fn stale_sticky_folder_id_does_not_resolve() {
        let rows = [folder_entry("removed", "No longer marked", "a")];
        assert_eq!(find_sticky_folder(&rows, "removed"), None);
    }

    #[test]
    fn quick_capture_defaults_are_scoped_to_their_library() {
        let mut rows = [doc_entry("id1", "One", None, "lib1"), doc_entry("id2", "Two", None, "lib2"),
            doc_entry("id3", "Not collected", None, "lib2")];
        rows[0].meta.sticky = true;
        rows[1].meta.sticky = true;
        let index = StickyIndex::new(&rows);
        let mut state: StickyDesktopState = serde_json::from_str(r#"{"default_doc_id":"id1"}"#).unwrap();
        let target = |s: &StickyDesktopState, top: &str| default_sticky_entry(&rows, &index, top, s).map(|e| e.id.as_str());
        assert_eq!(target(&state, "lib1"), Some("id1"));
        assert_eq!(target(&state, "lib2"), None);
        state.default_docs.insert("lib2".into(), "id2".into());
        assert_eq!(target(&state, "lib2"), Some("id2"));
        state.default_docs.insert("lib2".into(), "id3".into());
        assert_eq!(target(&state, "lib2"), None);
    }

    #[test]
    fn pin_unpin_prune_and_json_roundtrip() {
        let mut st = StickyDesktopState::default();
        st.folder_id = "f1".into();
        st.default_doc_id = "d1".into();
        st.pin("d1".into(), 90, true);
        st.pin("d2".into(), 80, false);
        st.pin("d1".into(), 70, false); // idempotent: keeps first record
        assert_eq!(st.pinned.len(), 2);
        assert!(st.is_pinned("d1") && st.is_pinned("d2"));
        assert_eq!(st.get_pinned("d1").unwrap().opacity, 90);

        let json = serde_json::to_string(&st).unwrap();
        let back: StickyDesktopState = serde_json::from_str(&json).unwrap();
        assert_eq!(st, back);

        assert!(st.reconcile(false, |_| true).is_empty());
        assert!(st.reconcile(true, |_| false).is_empty());
        let removed = st.reconcile(true, |id| id == "d2");
        assert_eq!(removed, vec!["d2".to_string()]);
        assert!(st.is_pinned("d1") && !st.is_pinned("d2"));
        assert_eq!(st.folder_id, "f1");
        assert_eq!(st.default_doc_id, "d1");

        assert!(st.unpin("d1"));
        assert!(!st.unpin("d1"));
        assert!(st.pinned.is_empty());
    }

    #[test]
    fn collapsed_boolean_compatibility_and_monitor_roundtrip() {
        let mut state: StickyDesktopState = serde_json::from_str(r#"{"desktop_hidden":true,"pinned":[{"doc_id":"a","collapsed":true,"bounds":[-400,20,300,320]},{"doc_id":"b","collapsed":false},{"doc_id":"c"}]}"#).unwrap();
        assert_eq!(state.pinned.iter().map(|p| p.mode).collect::<Vec<_>>(),
            [StickyDisplayMode::Docked, StickyDisplayMode::PoppedOut, StickyDisplayMode::PoppedOut]);
        assert!(state.rail_folded);
        state.rail_folded = false;
        state.rail_anchor = Some(MonitorAnchor { display_uuid: "left".into(), x: 20., y: 40. });
        state.pinned[0].anchor = state.rail_anchor.clone();
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["pinned"][0]["collapsed"], true);
        assert_eq!(json["pinned"][1]["collapsed"], false);
        assert_eq!(json["pinned"][2]["collapsed"], false);
        assert_eq!(serde_json::from_value::<StickyDesktopState>(json).unwrap(), state);
    }

    #[test]
    fn placement_cannot_restore_old_mode_or_style() {
        let mut pin = PinnedSticky { mode: StickyDisplayMode::Docked, opacity: 65, on_top: false, ..Default::default() };
        pin.set_placement([10., 20., 300., 320.], None);
        assert_eq!((pin.mode, pin.opacity, pin.on_top), (StickyDisplayMode::Docked, 65, false));
        assert_eq!(pin.bounds, Some([10., 20., 300., 320.]));
    }

    #[test]
    fn legacy_migration_moves_root_doc_and_skips_collision() {
        let f = folder_entry("f_sticky", "便签", "t1");
        let legacy = doc_entry("d_old", "桌面便签", None, "t1");
        let inbox = doc_entry("d_inbox", "待办收件箱", None, "t1");

        // Normal case: root 桌面便签.md moves into 便签/ (both lone Store and top_row parent)
        let entries = vec![f.clone(), legacy.clone(), inbox.clone()];
        assert_eq!(plan_legacy_migration(&entries, "f_sticky", "d_old"), Some(("d_old".into(), true)));
        let top_parent = crate::shared_store::top_row("t1");
        let legacy_top = doc_entry("d_old_top", "桌面便签", Some(&top_parent), "t1");
        assert_eq!(plan_legacy_migration(&[f.clone(), legacy_top], "f_sticky", ""), Some(("d_old_top".into(), true)));

        // Collision case: 便签/桌面便签.md already exists -> bind without moving/overwriting
        let existing = doc_entry("d_dup", "桌面便签", Some("f_sticky"), "t1");
        let entries_dup = vec![f.clone(), legacy.clone(), existing];
        assert_eq!(plan_legacy_migration(&entries_dup, "f_sticky", "d_old"), Some(("d_old".into(), false)));

        // Already inside 便签/ -> no move needed
        let moved = doc_entry("d_old", "桌面便签", Some("f_sticky"), "t1");
        assert_eq!(plan_legacy_migration(&[f, moved], "f_sticky", "d_old"), Some(("d_old".into(), false)));
    }

    #[test]
    fn cascade_bounds_step_and_stay_inside_work_area() {
        let area = Bounds { origin: point(px(0.), px(0.)), size: size(px(1440.), px(900.)) };
        let b0 = next_cascade_bounds(&[], area);
        let p0 = PinnedSticky { doc_id: "a".into(), bounds: Some(b0), ..Default::default() };
        let b1 = next_cascade_bounds(&[p0], area);
        assert!(b1[0] < b0[0] && b1[1] > b0[1]);
        assert!(b1[0] >= 16. && b1[0] + b1[2] <= 1440.);
        assert!(b1[1] >= 16. && b1[1] + b1[3] <= 900.);
    }

    #[test]
    fn on_disk_store_migrates_legacy_sticky_and_leaves_inbox_at_root() {
        let dir = fdl_core::vfs::temp_dir().join(format!("pawmd-sticky-migrate-{}", fdl_core::vfs::process_id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = crate::store::Store::open_library(dir.clone()).unwrap();

        let legacy_doc = fdl_core::model::Document {
            title: fdl_core::model::RichText::plain("桌面便签"),
            blocks: vec![fdl_core::model::Block::text("旧便签内容")],
            ..Default::default()
        };
        let legacy_id = store.create_markdown(&legacy_doc, "").unwrap();
        let inbox_doc = fdl_core::model::Document {
            title: fdl_core::model::RichText::plain("待办收件箱"),
            blocks: vec![fdl_core::model::Block::new(
                fdl_core::model::BlockKind::Todo { done: false },
                fdl_core::model::RichText::plain("测试待办"),
            )],
            ..Default::default()
        };
        let inbox_id = store.create_markdown(&inbox_doc, "").unwrap();
        let folder_id = store.create_folder("便签", None).unwrap();

        let entries = store.list();
        let plan = plan_legacy_migration(&entries, &folder_id, &legacy_id);
        assert_eq!(plan, Some((legacy_id.clone(), true)));

        store.set_parent(&legacy_id, Some(&folder_id)).unwrap();
        let after = store.list();
        let moved = after.iter().find(|e| e.id == legacy_id).unwrap();
        let inbox = after.iter().find(|e| e.id == inbox_id).unwrap();
        assert_eq!(moved.meta.parent.as_deref(), Some(folder_id.as_str()));
        assert_eq!(inbox.meta.parent, None);
        assert!(dir.join("便签").join("桌面便签.md").is_file());
        assert!(dir.join("待办收件箱.md").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_capsule_migration_and_reconcile_roundtrip() {
        let mut st: StickyDesktopState = serde_json::from_str(
            r#"{"rail_anchor":{"display_uuid":"d1","x":0,"y":160},"pinned":[{"doc_id":"n1","collapsed":true,"opacity":80},{"doc_id":"n2","collapsed":false}]}"#
        ).unwrap();
        assert!(!st.migrated_capsules);
        st.migrate_legacy_capsules(CapsuleDock::Left, 120., 90, true);
        assert!(st.migrated_capsules);
        assert_eq!(st.capsules.len(), 2);
        assert_eq!(st.capsules[0].id, MASTER_CAPSULE_ID);
        assert_eq!(st.capsules[0].dock, CapsuleDock::Left);
        assert_eq!(st.capsules[1].doc_id(), Some("n1"));
        assert_eq!(st.capsules[1].opacity, 80);

        // Idempotent second call does not duplicate
        st.migrate_legacy_capsules(CapsuleDock::Right, 100., 100, false);
        assert_eq!(st.capsules.len(), 2);

        let json = serde_json::to_string(&st).unwrap();
        let mut back: StickyDesktopState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, st);

        let removed = back.reconcile(true, |id| id == "n1");
        assert_eq!(removed, vec!["n1".to_string()]);
        assert_eq!(back.capsules.len(), 1);
        assert_eq!(back.capsules[0].id, MASTER_CAPSULE_ID);
    }

    #[test]
    fn category_capsule_split_merge_reconcile_and_multi_cards() {
        let mut st = StickyDesktopState::default();
        st.ensure_master_capsule(CapsuleDock::Right, 94, true, None);
        let work = CategoryScope::all(fdl_core::tasks::TaskCategory::from_raw("工作"));
        let life = CategoryScope::all(fdl_core::tasks::TaskCategory::from_raw("生活"));
        st.upsert_category_capsule(work.clone(), CapsuleDock::Right, None, 90, true);
        st.upsert_category_capsule(life.clone(), CapsuleDock::Right, None, 85, true);
        st.pin_category_card(work.clone(), 92, true);
        st.pin_category_card(life.clone(), 88, false);
        assert_eq!(st.pinned_categories.len(), 2);
        assert_eq!(st.category_capsule_counts(), (2, 2));

        // Disk split keeps `capsules` free of `Category` variants for older builds.
        let disk = st.split_for_disk();
        assert_eq!(disk.capsules.len(), 1);
        assert_eq!(disk.category_capsules.len(), 2);

        let json = serde_json::to_string(&disk).unwrap();
        let mut back: StickyDesktopState = serde_json::from_str(&json).unwrap();
        back.merge_from_disk();
        assert_eq!(back.capsules.len(), 3);
        assert!(back.has_category_capsule(&work));
        assert!(back.has_category_capsule(&life));

        // Reconcile never drops category capsules even if all documents are marked deleted.
        let removed = back.reconcile(true, |_| true);
        assert!(removed.is_empty());
        assert_eq!(back.category_capsule_counts(), (2, 2));
        assert_eq!(back.pinned_categories.len(), 2);

        // Folding notes does not fold category capsules and vice versa.
        back.note_capsules_folded = true;
        assert!(back.capsule_visible(back.category_capsule(&work).unwrap()));
        back.category_capsules_folded = true;
        assert!(!back.capsule_visible(back.category_capsule(&work).unwrap()));
    }
}

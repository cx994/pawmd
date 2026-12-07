//! Local-only per-machine sticky notes state, folder management, and one-time
//! migration of legacy root `桌面便签.md` into the dedicated `便签/` folder.
//!
//! Stored at `%LOCALAPPDATA%/pawmd/sticky_desktop.json` (or
//! `Store::settings_dir()/sticky_desktop.json` when `PAWMD_HOME` / `PAWMD_FOLDERS`
//! is set, matching `reminder_state.json`) so desktop pin lists and window
//! coordinates never pollute `.pawmd/meta/` across machines.

use crate::settings::tr;
use crate::store::Entry;
use gpui::{App, Bounds, Global, Pixels};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
    pub default_doc_id: String,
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
}

impl Default for StickyDesktopState {
    fn default() -> Self {
        Self {
            folder_id: String::new(),
            default_doc_id: String::new(),
            migrated_legacy_doc: false,
            desktop_hidden: false,
            pinned: Vec::new(),
            rail_folded: true,
            rail_anchor: None,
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
        removed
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
    if state.default_doc_id.is_empty() {
        let legacy = crate::settings::prefs().sticky_note_doc;
        if !legacy.is_empty() {
            state.default_doc_id = legacy;
        }
    }
    state
}

pub fn save_state(state: &StickyDesktopState) {
    let path = state_path();
    if let Some(dir) = path.parent() {
        let _ = fdl_core::vfs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(state) {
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

/// True when `parent` places an entry directly at the root of a top-level folder
/// (either `None` in a lone `Store`, or `Some(top_row)` in `SharedStore`).
pub fn is_root_parent(parent: Option<&str>) -> bool {
    parent.is_none() || parent.is_some_and(|p| crate::shared_store::top_of_row(p).is_some())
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

/// Find an existing sticky folder in `entries` without creating anything.
pub fn find_sticky_folder(entries: &[Entry], saved_id: &str) -> Option<String> {
    if !saved_id.is_empty()
        && entries.iter().any(|e| e.id == saved_id && e.meta.folder.is_some())
    {
        return Some(saved_id.to_string());
    }
    entries
        .iter()
        .find(|e| {
            e.meta.folder.is_some()
                && is_root_parent(e.meta.parent.as_deref())
                && (e.title == "便签" || e.title.eq_ignore_ascii_case("sticky notes"))
        })
        .map(|e| e.id.clone())
}

/// Ensure the dedicated real `便签/` folder exists in the active library, and run
/// the one-time legacy `桌面便签.md` migration into it (without overwriting conflicts).
pub fn ensure_sticky_folder(cx: &mut App) -> anyhow::Result<String> {
    init(cx);
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let entries = store.listed_rows();
    let saved_id = state(cx).folder_id;
    let folder_id = if let Some(id) = find_sticky_folder(&entries, &saved_id) {
        if id != saved_id {
            mutate(cx, |s| s.folder_id = id.clone());
        }
        id
    } else {
        let name = tr("便签", "Sticky Notes");
        let id = store.create_folder(name, None)?;
        mutate(cx, |s| s.folder_id = id.clone());
        sync_entries_to_workspaces(cx);
        id
    };

    migrate_legacy_sticky_doc(&folder_id, cx);
    Ok(folder_id)
}

/// One-time migration: moves root-level legacy `桌面便签.md` into `folder_id` via `Store::set_parent`
/// (preserving internal links and never overwriting an existing file of the same name).
/// Leaves `待办收件箱.md` untouched.
fn migrate_legacy_sticky_doc(folder_id: &str, cx: &mut App) {
    if state(cx).migrated_legacy_doc {
        return;
    }
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else { return };
    let entries = store.listed_rows();
    let pref_id = {
        let s = state(cx);
        if !s.default_doc_id.is_empty() { s.default_doc_id } else { crate::settings::prefs().sticky_note_doc }
    };
    if let Some((legacy_id, should_move)) = plan_legacy_migration(&entries, folder_id, &pref_id) {
        if should_move {
            let _ = store.set_parent(&legacy_id, Some(folder_id));
            sync_entries_to_workspaces(cx);
        }
        mutate(cx, |s| {
            if s.default_doc_id.is_empty() {
                s.default_doc_id = legacy_id.clone();
            }
            s.migrated_legacy_doc = true;
        });
        let mut p = crate::settings::prefs();
        if p.sticky_note_doc != legacy_id {
            p.sticky_note_doc = legacy_id;
            let _ = crate::settings::save(&p);
        }
    } else {
        mutate(cx, |s| s.migrated_legacy_doc = true);
    }
}

/// Ensure a default `.md` quick-capture sticky document exists inside `便签/`
/// (used by `Alt+Q` Note mode and quick-append).
pub fn ensure_default_sticky_doc(cx: &mut App) -> anyhow::Result<String> {
    let folder_id = ensure_sticky_folder(cx)?;
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
    let entries = store.listed_rows();
    let cur = state(cx).default_doc_id;
    if !cur.is_empty() && entries.iter().any(|e| e.id == cur && e.meta.folder.is_none()) {
        return Ok(cur);
    }
    // Prefer an existing quick sticky inside the sticky folder.
    if let Some(found) = entries.iter().find(|e| {
        e.meta.folder.is_none()
            && e.meta.parent.as_deref() == Some(folder_id.as_str())
            && (e.title == "速记"
                || e.title == "桌面便签"
                || e.title.eq_ignore_ascii_case("quick sticky")
                || e.title.eq_ignore_ascii_case("sticky note"))
    }) {
        let id = found.id.clone();
        set_default_sticky_doc(&id, cx);
        return Ok(id);
    }
    let title = tr("速记", "Quick Sticky");
    let doc = fdl_core::model::Document {
        title: fdl_core::model::RichText::plain(title),
        ..Default::default()
    };
    let id = store.create_markdown_in(&doc, "", Some(&folder_id))?;
    set_default_sticky_doc(&id, cx);
    sync_entries_to_workspaces(cx);
    Ok(id)
}

/// Bind `doc_id` as the default target for `Alt+Q` Note mode.
pub fn set_default_sticky_doc(doc_id: &str, cx: &mut App) {
    mutate(cx, |s| s.default_doc_id = doc_id.to_string());
    let mut p = crate::settings::prefs();
    if p.sticky_note_doc != doc_id {
        p.sticky_note_doc = doc_id.to_string();
        let _ = crate::settings::save(&p);
    }
}

/// Display name of the current default `Alt+Q` sticky note (for placeholders/labels).
pub fn default_sticky_label(cx: &App) -> String {
    let Some(store) = cx.try_global::<crate::shared_store::SharedStore>() else {
        return tr("便签/速记.md", "Sticky Notes/Quick Sticky.md").to_string();
    };
    let default_id = with_state(cx, |s| s.default_doc_id.clone());
    if !default_id.is_empty()
        && let Some(label) = store.listed(|groups| {
            groups
                .iter()
                .flat_map(|(_, v)| v.iter())
                .find(|e| e.id == default_id && e.meta.folder.is_none())
                .map(|e| {
                    let title = fdl_core::model::display_title(&e.title);
                    let ext = if e.meta.markdown { ".md" } else { "" };
                    format!("{title}{ext}")
                })
        })
    {
        return label;
    }
    tr("便签/速记.md", "Sticky Notes/Quick Sticky.md").to_string()
}

/// Create a brand-new Markdown sticky note inside `便签/`.
pub fn create_sticky_note(title: Option<&str>, initial_line: Option<&str>, cx: &mut App) -> anyhow::Result<String> {
    let folder_id = ensure_sticky_folder(cx)?;
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        anyhow::bail!("文档库尚未打开");
    };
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

/// List all documents inside the `便签/` folder (direct children, sorted by modified desc).
pub fn folder_sticky_docs(entries: &[Entry], folder_id: &str) -> Vec<Entry> {
    if folder_id.is_empty() { return vec![]; }
    let mut docs: Vec<Entry> = entries
        .iter()
        .filter(|e| e.meta.folder.is_none() && e.meta.parent.as_deref() == Some(folder_id))
        .cloned()
        .collect();
    docs.sort_by(|a, b| b.meta.modified.cmp(&a.meta.modified).then_with(|| a.title.cmp(&b.title)));
    docs
}

/// Human-readable parent folder breadcrumb for a document outside `便签/` (empty if at root or inside `便签/`).
pub fn external_source_label(entries: &[Entry], entry: &Entry, sticky_folder_id: &str) -> Option<String> {
    if !sticky_folder_id.is_empty() && entry.meta.parent.as_deref() == Some(sticky_folder_id) {
        return None;
    }
    let mut parts = Vec::new();
    let mut cur = entry.meta.parent.clone();
    let mut guard = 0;
    while let Some(pid) = cur && guard < 8 {
        guard += 1;
        if crate::shared_store::top_of_row(&pid).is_some() {
            break;
        }
        let Some(parent) = entries.iter().find(|e| e.id == pid) else { break };
        parts.push(fdl_core::model::display_title(&parent.title));
        cur = parent.meta.parent.clone();
    }
    if parts.is_empty() {
        Some(tr("根目录", "Root").to_string())
    } else {
        parts.reverse();
        Some(parts.join(" / "))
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
    use super::{MonitorAnchor, StickyDisplayMode};
    use super::{PinnedSticky, StickyDesktopState, next_cascade_bounds, plan_legacy_migration};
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
            links: vec![],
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
}

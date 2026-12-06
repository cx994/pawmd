//! The two-second library poll. Keep one stamp per visited directory or ignore file,
//! including empty directories that might gain their first note.
use super::{layout, Store};
use std::{hash::{Hash, Hasher}, path::{Path, PathBuf}};

pub(super) fn directory(root: &Path) -> PathBuf {
    if Store::flat_at(root) { root.join("docs") } else { root.to_path_buf() }
}

pub(super) fn read(dir: &Path, observe: &mut impl FnMut(&Path)) -> (u64, bool) {
    let found = layout::scan_observing(dir, &mut |_, _, _, _| true, observe);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (found.dirs, found.docs, found.pending).hash(&mut h);
    (h.finish(), !found.partial)
}

/// Reuse the last shape while all filesystem inputs to its scan are unchanged.
#[derive(Default)]
pub struct FolderShape {
    #[cfg(unix)]
    snapshot: Option<Snapshot>,
}

#[cfg(unix)]
struct Snapshot {
    dir: PathBuf,
    since: std::time::Instant,
    hash: u64,
    inputs: Vec<(PathBuf, Option<Stamp>)>,
}

#[cfg(unix)]
#[derive(PartialEq)]
struct Stamp { device: u64, inode: u64, modified: (i64, i64), changed: (i64, i64) }

#[cfg(unix)]
fn stamp(path: &Path) -> std::io::Result<Option<Stamp>> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(path) {
        // A second-resolution stamp can stay equal across two directory edits.
        Ok(m) if m.mtime_nsec() == 0 && m.ctime_nsec() == 0 => Err(std::io::ErrorKind::Unsupported.into()),
        Ok(m) => Ok(Some(Stamp { device: m.dev(), inode: m.ino(), modified: (m.mtime(), m.mtime_nsec()), changed: (m.ctime(), m.ctime_nsec()) })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl FolderShape {
    #[cfg(unix)]
    pub fn poll(&mut self, root: &Path) -> u64 {
        let dir = directory(root);
        // Periodically reconcile even on volumes that coalesce directory timestamps.
        if let Some(s) = &self.snapshot && s.dir == dir && s.since.elapsed().as_secs() < 60
            && s.inputs.iter().all(|(p, old)| stamp(p).is_ok_and(|now| &now == old)) { return s.hash }
        let mut inputs = vec![];
        let mut valid = true;
        let since = std::time::Instant::now();
        let (hash, complete) = read(&dir, &mut |p| match stamp(p) {
            Ok(s) => inputs.push((p.to_owned(), s)),
            Err(_) => valid = false,
        });
        // As git's racy clean: a stamp from the last couple of seconds can still be shared by the next
        // edit (Linux stamps by clock tick), so a scan that saw one is not reused, only redone.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let settled = inputs.iter().all(|(_, s)| s.as_ref().is_none_or(|s| now - s.modified.0.max(s.changed.0) >= 2));
        self.snapshot = (valid && complete && settled).then_some(Snapshot { dir, since, hash, inputs });
        hash
    }

    #[cfg(not(unix))]
    pub fn poll(&mut self, root: &Path) -> u64 { Store::shape_at(root) }
}

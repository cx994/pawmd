//! A research archive is never a PawMD library. Only a checked, explicitly opened desk is.
use std::{fs, path::{Component, Path, PathBuf}};
use anyhow::{Result, ensure};
use crate::settings::tr;

pub(super) fn name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 160 && !s.starts_with(['.', '-']) && !s.ends_with('.')
        && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')) && normal(s)
}

fn normal(s: &str) -> bool {
    if s.is_empty() || s.ends_with([' ', '.']) || s.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        || s.chars().any(char::is_control) { return false }
    let stem = s.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !["COM", "LPT"].iter().any(|p| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit() || matches!(n, "¹" | "²" | "³")))
}

fn ordinary(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return false }
    }
    meta.is_dir() || meta.is_file()
}

fn single_file(path: &Path, meta: &fs::Metadata) -> Result<()> {
    ensure!(meta.is_file() && ordinary(meta), "file");
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle}};
        let file = fs::File::open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // The handle remains owned by file for the duration of the call.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)?; }
        ensure!(info.nNumberOfLinks == 1, "hard link");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        ensure!(meta.nlink() == 1, "hard link");
    }
    Ok(())
}

/// Check every path component before following it. A canonical prefix alone would
/// silently accept a junction to another case in the same Home.
pub(super) fn checked(path: &Path, directory: bool) -> Result<PathBuf> {
    let path = local(path, directory)?;
    if !directory { single_file(&path, &fs::symlink_metadata(&path)?)?; }
    Ok(path)
}

// A trusted installed executable (not a data file) can have hard links, e.g.
// Git for Windows installs the same binary in both cmd and the program tree.
pub(super) fn local(path: &Path, directory: bool) -> Result<PathBuf> {
    ensure!(path.is_absolute() && path.file_name().is_some(), "absolute");
    let mut at = PathBuf::new();
    for c in path.components() {
        match c {
            #[cfg(windows)]
            Component::Prefix(p) if matches!(p.kind(), std::path::Prefix::Disk(_)) => {}
            Component::RootDir => {}
            Component::Normal(s) if s.to_str().is_some_and(normal) => {}
            _ => anyhow::bail!("path"),
        }
        at.push(c);
        if matches!(c, Component::Normal(_)) { ensure!(ordinary(&fs::symlink_metadata(&at)?), "link"); }
    }
    let meta = fs::symlink_metadata(&at)?;
    ensure!(meta.is_dir() == directory && ordinary(&meta), "type");
    Ok(fdl_core::top_folders::plain(at.canonicalize()?))
}

pub(super) fn artifact(case: &Path, rel: &str, report: bool) -> Result<PathBuf> {
    let dir = if report { "reports" } else { "artifacts" };
    ensure!(rel.split_once('/').is_some_and(|(d, _)| d == dir)
        && rel.split('/').all(|s| normal(s) && !s.starts_with('.')), "artifact");
    let file = checked(&case.join(rel), false)?;
    ensure!(file.starts_with(case.join(dir)), "outside");
    Ok(file)
}

pub(super) fn check_tree(root: &Path) -> Result<()> {
    ensure!(checked(root, true)? == root, "desk");
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in fs::read_dir(dir)? {
            let e = e?;
            let meta = fs::symlink_metadata(e.path())?;
            ensure!(ordinary(&meta), "link");
            if meta.is_dir() { todo.push(e.path()); } else { single_file(&e.path(), &meta)?; }
        }
    }
    Ok(())
}

/// Called only by the desk's explicit enable action, never by an overview or refresh.
pub(super) fn open_desk(home: &Path, case: &str) -> Result<PathBuf> {
    ensure!(name(case) && checked(home, true)? == home, "home");
    let mut path = home.to_path_buf();
    for part in ["desk", case] {
        path.push(part);
        if let Err(e) = fs::symlink_metadata(&path) {
            if e.kind() != std::io::ErrorKind::NotFound { return Err(e.into()) }
            fs::create_dir(&path)?;
        }
        ensure!(checked(&path, true)? == path, "redirected desk");
    }
    check_tree(&path)?;
    Ok(path)
}

pub(super) fn unsafe_desk() -> &'static str {
    tr("无法安全打开笔记目录，请检查权限、链接和旧版库。", "Check desk permissions, links and legacy library formats.")
}

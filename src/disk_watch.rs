//! What changes on disk, from the system (#497): FSEvents on macOS, ReadDirectoryChangesW on
//! Windows. A loop that used to look at the disk every couple of seconds waits here instead and
//! looks only when something changed, or after a long fallback. Linux, the web build, and on
//! Windows a removable or network drive (an open handle there would stop "Safely remove", and
//! shares report changes unreliably) keep looking every couple of seconds: `Watch::covers` says
//! which. The look itself stays what it was (`FolderShape::poll` and the rest): an event only says
//! when to look, never what changed, so a missed or merged event costs latency, not correctness.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::task::{Poll, Waker};
use std::time::Duration;

/// Set by the system's callback (any thread), taken by the waiting loop.
#[derive(Default)]
struct Signal { hit: AtomicBool, waker: Mutex<Option<Waker>> }

impl Signal {
    fn fire(&self) {
        self.hit.store(true, Ordering::Release);
        if let Some(w) = self.waker.lock().ok().and_then(|mut w| w.take()) { w.wake(); }
    }
    fn poll(&self, cx: &mut std::task::Context<'_>) -> Poll<()> {
        if self.hit.swap(false, Ordering::AcqRel) { return Poll::Ready(()) }
        if let Ok(mut w) = self.waker.lock() { *w = Some(cx.waker().clone()); }
        // one that fired while the waker was being stored
        if self.hit.swap(false, Ordering::AcqRel) { Poll::Ready(()) } else { Poll::Pending }
    }
}

/// The folders a loop follows: each with everything under it (`deep`), or only its own entries.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Target { pub path: PathBuf, pub deep: bool }

pub struct Watch {
    signal: Arc<Signal>,
    targets: Vec<Target>,
    os: Option<os::Streams>,
    covered: bool,
}

thread_local! { static WATCHES: std::cell::RefCell<Vec<std::sync::Weak<Signal>>> = const { std::cell::RefCell::new(Vec::new()) }; }

/// What the windows follow changed (a top-level folder added, removed, renamed or back; a document
/// opened from outside them): every window's loop looks again and follows the new set.
pub fn look_again() {
    WATCHES.with(|w| w.borrow_mut().retain(|s| s.upgrade().map(|s| s.fire()).is_some()));
}

impl Default for Watch {
    fn default() -> Self {
        let signal = Arc::new(Signal::default());
        WATCHES.with(|w| w.borrow_mut().push(Arc::downgrade(&signal)));
        Watch { signal, targets: vec![], os: None, covered: false }
    }
}

impl Watch {
    /// Follows `targets` from now on (the same set again changes nothing).
    pub fn follow(&mut self, targets: Vec<Target>) {
        if targets == self.targets && (self.os.is_some() || targets.is_empty()) { return }
        self.os = None;
        self.targets = targets;
        let (os, covered) = os::Streams::start(&self.targets, self.signal.clone());
        self.os = os;
        self.covered = covered && !self.targets.is_empty();
    }

    /// Whether the system reports every change under the targets, so a look after a long
    /// fallback is enough; otherwise the caller keeps looking every couple of seconds.
    pub fn covers(&self) -> bool { self.covered }

    /// What wakes `wait` from the app itself (a window shown again, say).
    pub fn poker(&self) -> impl Fn() + 'static { let s = self.signal.clone(); move || s.fire() }

    /// Until something changed (or `poke`), or `fallback` passed, if given.
    pub async fn wait(&self, fallback: Option<Duration>, bg: &gpui::BackgroundExecutor) {
        let signal = self.signal.clone();
        let mut timer = fallback.map(|d| Box::pin(bg.timer(d)));
        std::future::poll_fn(move |cx| {
            if signal.poll(cx).is_ready() { return Poll::Ready(()) }
            match timer.as_mut() { Some(t) => t.as_mut().poll(cx).map(|_| ()), None => Poll::Pending }
        }).await
    }
}

/// Whether `event` (a path the system reported) concerns `t`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn concerns(t: &Target, event: &Path) -> bool {
    if t.deep { event.starts_with(&t.path) || t.path.starts_with(event) } else { event == t.path || event.parent() == Some(&t.path) || t.path.starts_with(event) }
}

#[cfg(target_os = "macos")]
mod os {
    //! One FSEvents stream for every target, its callbacks on a background dispatch queue.
    //! FSEvents always watches whole trees: a shallow target keeps only events for itself and
    //! its own entries (`concerns`). `WatchRoot` also reports a target renamed, moved or deleted.
    use super::{Signal, Target, concerns};
    use core_foundation::{array::CFArray, base::TCFType, string::CFString};
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::Arc;

    type StreamRef = *mut c_void;
    #[repr(C)]
    struct Context { version: isize, info: *mut c_void, retain: *const c_void, release: *const c_void, copy_description: *const c_void }
    type Callback = extern "C" fn(StreamRef, *mut c_void, usize, *mut c_void, *const u32, *const u64);
    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn FSEventStreamCreate(alloc: *const c_void, cb: Callback, ctx: *mut Context, paths: *const c_void, since: u64, latency: f64, flags: u32) -> StreamRef;
        fn FSEventStreamSetDispatchQueue(s: StreamRef, q: *mut c_void);
        fn FSEventStreamStart(s: StreamRef) -> u8;
        fn FSEventStreamStop(s: StreamRef);
        fn FSEventStreamInvalidate(s: StreamRef);
        fn FSEventStreamRelease(s: StreamRef);
    }
    unsafe extern "C" { fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut c_void; }
    const SINCE_NOW: u64 = u64::MAX;
    const NO_DEFER: u32 = 0x2;
    const WATCH_ROOT: u32 = 0x4;
    const QOS_CLASS_UTILITY: isize = 0x11;

    struct Shared { signal: Arc<Signal>, targets: Vec<Target> }

    pub struct Streams { stream: StreamRef, shared: *mut Shared }

    extern "C" fn callback(_: StreamRef, info: *mut c_void, n: usize, paths: *mut c_void, _: *const u32, _: *const u64) {
        let shared = unsafe { &*(info as *const Shared) };
        let paths = paths as *const *const c_char;
        let hit = (0..n).any(|i| {
            let p = unsafe { CStr::from_ptr(*paths.add(i)) }.to_string_lossy();
            let p = std::path::Path::new(p.trim_end_matches('/'));
            shared.targets.iter().any(|t| concerns(t, p))
        });
        if hit { shared.signal.fire(); }
    }

    impl Streams {
        pub fn start(targets: &[Target], signal: Arc<Signal>) -> (Option<Self>, bool) {
            if targets.is_empty() { return (None, false) }
            // FSEvents reports paths as the system resolves them (/private/var for /var, say).
            let targets: Vec<Target> = targets.iter().map(|t| Target { path: t.path.canonicalize().unwrap_or_else(|_| t.path.clone()), deep: t.deep }).collect();
            let paths = CFArray::from_CFTypes(&targets.iter().map(|t| CFString::new(&t.path.to_string_lossy())).collect::<Vec<_>>());
            let shared = Box::into_raw(Box::new(Shared { signal, targets }));
            let mut ctx = Context { version: 0, info: shared as *mut c_void, retain: std::ptr::null(), release: std::ptr::null(), copy_description: std::ptr::null() };
            unsafe {
                // 0.1 s: a burst of writes (a sync, an agent saving often) is one look.
                let stream = FSEventStreamCreate(std::ptr::null(), callback, &mut ctx, paths.as_concrete_TypeRef() as *const c_void, SINCE_NOW, 0.1, NO_DEFER | WATCH_ROOT);
                if stream.is_null() { drop(Box::from_raw(shared)); return (None, false) }
                FSEventStreamSetDispatchQueue(stream, dispatch_get_global_queue(QOS_CLASS_UTILITY, 0));
                if FSEventStreamStart(stream) == 0 {
                    FSEventStreamInvalidate(stream);
                    FSEventStreamRelease(stream);
                    drop(Box::from_raw(shared));
                    return (None, false);
                }
                (Some(Streams { stream, shared }), true)
            }
        }
    }

    impl Drop for Streams {
        fn drop(&mut self) {
            unsafe {
                // Invalidate waits for a callback in progress; none runs after it.
                FSEventStreamStop(self.stream);
                FSEventStreamInvalidate(self.stream);
                FSEventStreamRelease(self.stream);
                drop(Box::from_raw(self.shared));
            }
        }
    }
}

#[cfg(windows)]
mod os {
    //! A thread per target, blocked in a synchronous ReadDirectoryChangesW (no wakeups while
    //! nothing changes). Dropping cancels the read and joins the thread.
    use super::{Signal, Target};
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Storage::FileSystem::*;
    use windows::Win32::System::IO::CancelSynchronousIo;
    use windows::core::PCWSTR;

    struct One { stop: Arc<AtomicBool>, thread: Option<std::thread::JoinHandle<()>> }
    pub struct Streams(Vec<One>);

    /// A removable or network drive is looked at instead (see the module's note).
    fn watchable(path: &std::path::Path) -> bool {
        let Some(std::path::Component::Prefix(p)) = path.components().next() else { return false };
        let root: Vec<u16> = std::ffi::OsStr::new(&format!("{}\\", p.as_os_str().to_string_lossy())).encode_wide().chain([0]).collect();
        let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
        kind == 3 // DRIVE_FIXED (Win32_System_WindowsProgramming, a feature for one constant)
    }

    fn open(path: &std::path::Path) -> Option<HANDLE> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            CreateFileW(PCWSTR(wide.as_ptr()), FILE_LIST_DIRECTORY.0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None,
                OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None).ok()
        }
    }

    impl Streams {
        pub fn start(targets: &[Target], signal: Arc<Signal>) -> (Option<Self>, bool) {
            let mut all = true;
            let mut ones = vec![];
            for t in targets {
                if !watchable(&t.path) { all = false; continue }
                let Some(h) = open(&t.path) else { all = false; continue };
                let (stop, deep, signal) = (Arc::new(AtomicBool::new(false)), t.deep, signal.clone());
                let h_raw = h.0 as isize;
                let s = stop.clone();
                let thread = std::thread::Builder::new().name("disk-watch".into()).spawn(move || {
                    let h = HANDLE(h_raw as _);
                    let mut buf = vec![0u32; 16 * 1024];
                    let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
                    while !s.load(Ordering::Acquire) {
                        let mut n = 0u32;
                        let ok = unsafe { ReadDirectoryChangesW(h, buf.as_mut_ptr() as _, (buf.len() * 4) as u32, deep, filter, Some(&mut n), None, None) };
                        if s.load(Ordering::Acquire) { break }
                        // a change, an overflowed buffer (n == 0), or the folder gone: look either way
                        signal.fire();
                        if ok.is_err() { break }
                    }
                    unsafe { let _ = CloseHandle(h); }
                });
                match thread {
                    Ok(t) => ones.push(One { stop, thread: Some(t) }),
                    Err(_) => { unsafe { let _ = CloseHandle(h); } all = false; }
                }
            }
            (Some(Streams(ones)), all)
        }
    }

    impl Drop for Streams {
        fn drop(&mut self) {
            for one in &mut self.0 {
                one.stop.store(true, Ordering::Release);
                if let Some(t) = one.thread.take() {
                    // A cancel that lands before the read starts misses it: try again for a moment.
                    for _ in 0..50 {
                        unsafe { let _ = CancelSynchronousIo(HANDLE(t.as_raw_handle() as _)); }
                        if t.is_finished() { break }
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    if t.is_finished() { let _ = t.join(); }
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    use super::{Signal, Target};
    use std::sync::Arc;
    pub struct Streams;
    impl Streams { pub fn start(_: &[Target], _: Arc<Signal>) -> (Option<Self>, bool) { (None, false) } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shallow_target_ignores_what_changes_deeper_down() {
        let deep = Target { path: "/a/b".into(), deep: true };
        let shallow = Target { path: "/a/b".into(), deep: false };
        assert!(concerns(&deep, Path::new("/a/b/c/d")) && concerns(&deep, Path::new("/a/b")));
        assert!(concerns(&shallow, Path::new("/a/b")) && concerns(&shallow, Path::new("/a/b/c")));
        assert!(!concerns(&shallow, Path::new("/a/b/c/d")));
        // the folder itself renamed or removed (an event on a parent)
        assert!(concerns(&deep, Path::new("/a")) && concerns(&shallow, Path::new("/a")));
        assert!(!concerns(&deep, Path::new("/a/x")) && !concerns(&shallow, Path::new("/a/bc")));
    }

    /// The system reports a file written under a followed folder, and nothing for another.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn a_write_under_a_followed_folder_wakes_the_waiter() {
        let root = std::env::temp_dir().join(format!("quiet-watch-{}", uuid::Uuid::new_v4()));
        let (inside, outside) = (root.join("in/sub"), root.join("out"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let mut w = Watch::default();
        w.follow(vec![Target { path: root.join("in"), deep: true }]);
        assert!(w.covers());
        let fired = |w: &Watch| { let s = w.signal.clone(); (0..40).any(|_| { std::thread::sleep(Duration::from_millis(50)); s.hit.swap(false, Ordering::AcqRel) }) };
        std::thread::sleep(Duration::from_millis(300));
        w.signal.hit.store(false, Ordering::Release);
        std::fs::write(outside.join("a.md"), "x").unwrap();
        assert!(!fired(&w), "a write elsewhere");
        std::fs::write(inside.join("a.md"), "x").unwrap();
        assert!(fired(&w), "a write under the folder");
        drop(w);
        std::fs::remove_dir_all(&root).unwrap();
    }
}

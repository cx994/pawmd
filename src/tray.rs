//! Windows system tray icon (`Shell_NotifyIconW`) for background residency,
//! quick actions and balloon fallback notifications. Non-Windows platforms
//! compile to lightweight stubs.

use std::sync::atomic::{AtomicBool, Ordering};

static QUITTING: AtomicBool = AtomicBool::new(false);

pub fn mark_quitting() { QUITTING.store(true, Ordering::Release); }
pub fn quitting() -> bool { QUITTING.load(Ordering::Acquire) }

#[cfg(target_os = "windows")]
mod os {
    use super::*;
    use gpui::App;
    use std::ffi::c_void;
    use std::sync::{Arc, Mutex, OnceLock};
    use std::task::{Poll, Waker};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
        GetCursorPos, GetMessageW, IDI_APPLICATION, LoadIconW, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
        MSG, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
        TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK,
        WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
    };
    use windows::core::PCWSTR;

    const WM_TRAY: u32 = WM_APP + 1;
    const WM_BALLOON: u32 = WM_APP + 2;
    const WM_SHUTDOWN: u32 = WM_APP + 3;
    const TRAY_ID: u32 = 1;

    const CMD_OPEN: usize = 1001;
    const CMD_OVERVIEW: usize = 1008;
    const CMD_STICKY: usize = 1002;
    const CMD_FOLD_NOTES: usize = 1009;
    const CMD_TOGGLE_DOCK: usize = 1010;
    const CMD_DESKTOP_STICKIES: usize = 1007;
    const CMD_CAPTURE: usize = 1006;
    const CMD_QUICK_NOTE: usize = 1003;
    const CMD_DND: usize = 1004;
    const CMD_QUIT: usize = 1005;

    #[derive(Clone, Copy, Debug)]
    enum Action { OpenMain, OpenOverview, ToggleSticky, ToggleFoldNotes, ToggleDockMode, ToggleDesktopStickies, QuickCapture, QuickNote, ToggleDnd, Quit }

    #[derive(Default)]
    struct Queue {
        actions: Mutex<Vec<Action>>,
        waker: Mutex<Option<Waker>>,
    }

    impl Queue {
        fn push(&self, act: Action) {
            if let Ok(mut q) = self.actions.lock() { q.push(act); }
            if let Some(w) = self.waker.lock().ok().and_then(|mut w| w.take()) { w.wake(); }
        }
        fn take_all(&self) -> Vec<Action> {
            self.actions.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
        }
        async fn wait(&self) {
            std::future::poll_fn(|cx| {
                if self.actions.lock().is_ok_and(|q| !q.is_empty()) { return Poll::Ready(()); }
                if let Ok(mut w) = self.waker.lock() { *w = Some(cx.waker().clone()); }
                if self.actions.lock().is_ok_and(|q| !q.is_empty()) { Poll::Ready(()) } else { Poll::Pending }
            }).await
        }
    }

    static STARTED: AtomicBool = AtomicBool::new(false);
    static TRAY_HWND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();
    static BALLOON: Mutex<Option<(String, String)>> = Mutex::new(None);

    fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

    fn copy_wide(dst: &mut [u16], s: &str) {
        dst.fill(0);
        let max = dst.len().saturating_sub(1);
        for (i, u) in s.encode_utf16().take(max).enumerate() { dst[i] = u; }
    }

    unsafe fn add_icon(hwnd: HWND) {
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let icon = unsafe {
            LoadIconW(Some(hinst.into()), PCWSTR(std::ptr::without_provenance::<u16>(1)))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default()
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon,
            ..Default::default()
        };
        copy_wide(&mut nid.szTip, "PawMD");
        let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
    }

    unsafe fn remove_icon(hwnd: HWND) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            ..Default::default()
        };
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
    }

    unsafe fn send_balloon(hwnd: HWND, title: &str, body: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        copy_wide(&mut nid.szInfoTitle, title);
        copy_wide(&mut nid.szInfo, body);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }

    unsafe fn show_menu(hwnd: HWND) {
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return };
        let zh = crate::settings::lang() == crate::settings::Lang::Zh;
        let dnd = crate::settings::prefs().reminder_dnd;
        let add = |id: usize, flags, label: &str| {
            let w = wide(label);
            let _ = unsafe { AppendMenuW(menu, flags, id, PCWSTR(w.as_ptr())) };
        };
        add(CMD_OPEN, MF_STRING, if zh { "打开 PawMD 主窗口" } else { "Open PawMD" });
        add(CMD_STICKY, MF_STRING, if zh { "显示 / 隐藏桌面胶囊 (Alt+Shift+S)" } else { "Show / Hide Capsules (Alt+Shift+S)" });
        add(CMD_FOLD_NOTES, MF_STRING, if zh { "折叠 / 展开便签胶囊" } else { "Fold / Unfold Note Capsules" });
        add(CMD_TOGGLE_DOCK, MF_STRING, if zh { "切换贴边 / 悬浮模式" } else { "Switch Edge / Float Mode" });
        add(CMD_OVERVIEW, MF_STRING, crate::settings::tr("打开总览", "Open overview"));
        add(CMD_DESKTOP_STICKIES, MF_STRING, if zh { "显示 / 隐藏桌面便签" } else { "Show / Hide Desktop Stickies" });
        add(CMD_CAPTURE, MF_STRING, if zh { "全局速记框 (Alt+Q)" } else { "Quick Capture (Alt+Q)" });
        add(CMD_QUICK_NOTE, MF_STRING, if zh { "新建快速笔记" } else { "New Quick Note" });
        add(CMD_DND, MF_STRING | if dnd { MF_CHECKED } else { MF_UNCHECKED }, if zh { "暂停提醒（免打扰）" } else { "Pause Reminders (DND)" });
        let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
        add(CMD_QUIT, MF_STRING, if zh { "退出 PawMD" } else { "Quit PawMD" });

        let mut pt = POINT::default();
        let _ = unsafe { GetCursorPos(&mut pt) };
        let _ = unsafe { SetForegroundWindow(hwnd) };
        let _ = unsafe { TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, Some(0), hwnd, None) };
        let _ = unsafe { DestroyMenu(menu) };
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_TRAY => {
                let ev = (lparam.0 & 0xffff) as u32;
                match ev {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        if let Some(q) = QUEUE.get() { q.push(Action::OpenMain); }
                    }
                    WM_RBUTTONUP => unsafe { show_menu(hwnd); },
                    _ => {}
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let cmd = wparam.0 & 0xffff;
                if let Some(q) = QUEUE.get() {
                    match cmd {
                        CMD_OPEN => q.push(Action::OpenMain),
                        CMD_OVERVIEW => q.push(Action::OpenOverview),
                        CMD_STICKY => q.push(Action::ToggleSticky),
                        CMD_FOLD_NOTES => q.push(Action::ToggleFoldNotes),
                        CMD_TOGGLE_DOCK => q.push(Action::ToggleDockMode),
                        CMD_DESKTOP_STICKIES => q.push(Action::ToggleDesktopStickies),
                        CMD_CAPTURE => q.push(Action::QuickCapture),
                        CMD_QUICK_NOTE => q.push(Action::QuickNote),
                        CMD_DND => q.push(Action::ToggleDnd),
                        CMD_QUIT => q.push(Action::Quit),
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_BALLOON => {
                if let Some((title, body)) = BALLOON.lock().ok().and_then(|mut b| b.take()) {
                    unsafe { send_balloon(hwnd, &title, &body); }
                }
                LRESULT(0)
            }
            WM_SHUTDOWN => {
                unsafe {
                    remove_icon(hwnd);
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe {
                    remove_icon(hwnd);
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn init(cx: &mut App) {
        if crate::devtools::scripted() || STARTED.swap(true, Ordering::AcqRel) { return; }
        let queue = QUEUE.get_or_init(|| Arc::new(Queue::default())).clone();
        let _ = std::thread::Builder::new().name("pawmd-tray".into()).spawn(move || unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name = wide("PawMDTrayWindowClass");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassW(&wc);
            let title = wide("PawMDTray");
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WINDOW_STYLE(0),
                0, 0, 0, 0,
                None, None, Some(hinst.into()), None,
            ) else { return };
            TRAY_HWND.store(hwnd.0 as usize, Ordering::Release);
            add_icon(hwnd);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            TRAY_HWND.store(0, Ordering::Release);
        });

        cx.spawn(async move |cx| loop {
            queue.wait().await;
            let actions = queue.take_all();
            cx.update(|cx| {
                for act in actions {
                    match act {
                        Action::OpenMain => {
                            let existing = cx.windows().into_iter().find_map(|w| w.downcast::<crate::app::Workspace>());
                            if let Some(h) = existing {
                                let _ = h.update(cx, |_, window, _| window.activate_window());
                                cx.activate(true);
                            } else {
                                crate::open_main_window(false, None, cx);
                                cx.activate(true);
                            }
                        }
                        Action::OpenOverview => crate::sticky_note::open_overview(false, cx),
                        Action::ToggleSticky => {
                            crate::sticky_note::toggle(cx);
                        }
                        Action::ToggleFoldNotes => {
                            crate::sticky_note::toggle_note_capsules_folded(cx);
                        }
                        Action::ToggleDockMode => {
                            crate::sticky_note::toggle_edge_float_mode(cx);
                        }
                        Action::ToggleDesktopStickies => {
                            crate::sticky_note::toggle_desktop_stickies_visible(cx);
                        }
                        Action::QuickCapture => {
                            crate::quick_capture::toggle(cx);
                        }
                        Action::QuickNote => {
                            crate::quick_note::open(cx);
                        }
                        Action::ToggleDnd => {
                            let mut p = crate::settings::prefs();
                            p.reminder_dnd = !p.reminder_dnd;
                            let _ = crate::settings::save(&p);
                            crate::reminder_service::poke(cx);
                        }
                        Action::Quit => {
                            mark_quitting();
                            crate::app::quit(cx);
                        }
                    }
                }
            });
        }).detach();
    }

    pub fn show_balloon(title: &str, body: &str) {
        let raw = TRAY_HWND.load(Ordering::Acquire);
        if raw == 0 { return; }
        if let Ok(mut b) = BALLOON.lock() { *b = Some((title.to_string(), body.to_string())); }
        unsafe { let _ = PostMessageW(Some(HWND(raw as *mut c_void)), WM_BALLOON, WPARAM(0), LPARAM(0)); }
    }

    pub fn shutdown() {
        let raw = TRAY_HWND.swap(0, Ordering::AcqRel);
        if raw != 0 {
            unsafe { let _ = PostMessageW(Some(HWND(raw as *mut c_void)), WM_SHUTDOWN, WPARAM(0), LPARAM(0)); }
        }
    }
}

#[cfg(target_os = "windows")]
pub fn init(cx: &mut gpui::App) { os::init(cx); }
#[cfg(not(target_os = "windows"))]
pub fn init(_: &mut gpui::App) {}

#[cfg(target_os = "windows")]
pub fn show_balloon(title: &str, body: &str) { os::show_balloon(title, body); }
#[cfg(not(target_os = "windows"))]
pub fn show_balloon(_: &str, _: &str) {}

#[cfg(target_os = "windows")]
pub fn shutdown() { os::shutdown(); }
#[cfg(not(target_os = "windows"))]
pub fn shutdown() {}

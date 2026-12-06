//! 窗口保持在最前 (#127): the "…" menu floats this window above other apps'
//! windows, like a sticky note, until it is turned off or the window closes;
//! on macOS and Windows alike, the menu only. Not remembered: a window left above
//! everything is easy to forget, so it is turned on each time.
use crate::app::Workspace;
use gpui::*;

/// The menu row's glyph, a layer in front of others (Nucleo LayerFront): the
/// pin is 置顶's, which pins a document, not the window.
pub const ICON: &str = "layer-front";

/// Whether this platform keeps a window on top: macOS and Windows. Linux hides
/// it: GPUI sets a window's level only when making it, and Wayland leaves
/// stacking to the compositor.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Float `window` above other apps' windows, or put it back among them.
pub fn set(window: &Window, on: bool) {
    let handle = crate::printing::parent_of(window);
    if handle == 0 { return }
    #[cfg(target_os = "macos")]
    unsafe {
        use objc::runtime::Object;
        use objc::{msg_send, sel, sel_impl};
        let win: *mut Object = msg_send![handle as *mut Object, window];
        if win.is_null() { return }
        // NSFloatingWindowLevel, or back to NSNormalWindowLevel
        let _: () = msg_send![win, setLevel: if on { 3isize } else { 0isize }];
    }
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};
        if let Err(e) = SetWindowPos(HWND(handle as *mut std::ffi::c_void), Some(if on { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) {
            log::warn!("on top: {e}");
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = on;
}

/// Strip OS non-client frame, Windows 11 DWM border/rounding/shadow, and accent backdrop
/// from a `WindowKind::PopUp` + `WindowBackgroundAppearance::Transparent` overlay window so
/// GPUI's DirectComposition premultiplied-alpha swapchain draws pure rounded shapes & shadows
/// with zero non-client border inset.
pub fn make_borderless_transparent(window: &Window) {
    let handle = crate::printing::parent_of(window);
    if handle == 0 { return; }
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{
            DWMNCRP_DISABLED, DWMSBT_NONE, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY,
            DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
        };
        use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_STYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            SetWindowLongPtrW, SetWindowPos, WS_CLIPSIBLINGS, WS_POPUP, WS_VISIBLE,
        };
        use windows::core::{BOOL, PCSTR};

        let hwnd = HWND(handle as *mut std::ffi::c_void);
        // Switch from WS_OVERLAPPED (0x0) to pure frameless WS_POPUP so WM_NCCALCSIZE leaves
        // client rect 1:1 with window rect (no 14px invisible side frame clipping the right edge).
        let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE | WS_CLIPSIBLINGS).0 as isize);

        // Disable Windows 11 DWM rounded corners, 1px gray border, outer DWM shadow, and system backdrop.
        let corner = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, std::mem::size_of_val(&corner) as u32);
        let no_border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &no_border as *const _ as *const _, std::mem::size_of_val(&no_border) as u32);
        let ncrp = DWMNCRP_DISABLED;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_NCRENDERING_POLICY, &ncrp as *const _ as *const _, std::mem::size_of_val(&ncrp) as u32);
        let backdrop = DWMSBT_NONE;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop as *const _ as *const _, std::mem::size_of_val(&backdrop) as u32);

        // Reset SetWindowCompositionAttribute accent back to ACCENT_DISABLED (0) so Windows 11
        // doesn't paint a translucent/tinted accent sheet behind DirectComposition alpha=0 pixels.
        #[repr(C)]
        struct AccentPolicy { state: u32, flags: u32, color: u32, anim: u32 }
        #[repr(C)]
        struct WinCompAttrData { attrib: u32, data: *mut std::ffi::c_void, size: usize }
        type SetWcaFn = unsafe extern "system" fn(HWND, *mut WinCompAttrData) -> BOOL;
        if let Ok(user32) = GetModuleHandleA(PCSTR(c"user32.dll".as_ptr() as *const u8))
            && let Some(raw) = GetProcAddress(user32, PCSTR(c"SetWindowCompositionAttribute".as_ptr() as *const u8))
        {
            let set_wca: SetWcaFn = std::mem::transmute(raw);
            let mut accent = AccentPolicy { state: 0, flags: 0, color: 0, anim: 0 };
            let mut data = WinCompAttrData {
                attrib: 19,
                data: &mut accent as *mut _ as *mut _,
                size: std::mem::size_of::<AccentPolicy>(),
            };
            let _ = set_wca(hwnd, &mut data);
        }

        let _ = SetWindowPos(
            hwnd,
            None,
            0, 0, 0, 0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    #[cfg(target_os = "macos")]
    unsafe {
        use objc::runtime::{NO, Object};
        use objc::{msg_send, sel, sel_impl};
        let win: *mut Object = msg_send![handle as *mut Object, window];
        if !win.is_null() {
            let _: () = msg_send![win, setHasShadow: NO];
        }
    }
}

/// Read the true logical screen bounds of `window` (bypassing stale non-client border offsets on `WS_POPUP`).
pub fn window_rect(window: &Window) -> Option<Bounds<Pixels>> {
    #[cfg(target_os = "windows")]
    {
        let handle = crate::printing::parent_of(window);
        if handle != 0 {
            use windows::Win32::Foundation::{HWND, RECT};
            use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
            let mut r = RECT::default();
            if unsafe { GetWindowRect(HWND(handle as *mut std::ffi::c_void), &mut r) }.is_ok() {
                let s = window.scale_factor().max(0.5);
                return Some(Bounds {
                    origin: point(px(r.left as f32 / s), px(r.top as f32 / s)),
                    size: size(px((r.right - r.left) as f32 / s), px((r.bottom - r.top) as f32 / s)),
                });
            }
        }
    }
    match window.window_bounds() {
        WindowBounds::Windowed(b) => Some(b),
        _ => None,
    }
}

/// Atomically move and resize a floating window to logical `(origin, size)` without activating it.
pub fn set_bounds(window: &mut Window, origin: Point<Pixels>, size: Size<Pixels>) {
    let handle = crate::printing::parent_of(window);
    if handle == 0 {
        window.resize(size);
        return;
    }
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};
        let s = window.scale_factor();
        let x = (f32::from(origin.x) * s).round() as i32;
        let y = (f32::from(origin.y) * s).round() as i32;
        let w = (f32::from(size.width) * s).round().max(1.) as i32;
        let h = (f32::from(size.height) * s).round().max(1.) as i32;
        let _ = SetWindowPos(HWND(handle as *mut std::ffi::c_void), None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        use core_graphics::geometry::{CGPoint, CGRect, CGSize};
        use objc::runtime::{NO, Object};
        use objc::{class, msg_send, sel, sel_impl};
        let win: *mut Object = msg_send![handle as *mut Object, window];
        if win.is_null() {
            window.resize(size);
            return;
        }
        let screens: *mut Object = msg_send![class!(NSScreen), screens];
        let count: usize = msg_send![screens, count];
        let screen_h = if count > 0 {
            let primary: *mut Object = msg_send![screens, objectAtIndex: 0usize];
            let frame: CGRect = msg_send![primary, frame];
            frame.size.height
        } else {
            900.0
        };
        let w = f64::from(f32::from(size.width));
        let h = f64::from(f32::from(size.height));
        let x = f64::from(f32::from(origin.x));
        let y = screen_h - f64::from(f32::from(origin.y)) - h;
        let rect = CGRect::new(&CGPoint::new(x, y), &CGSize::new(w, h));
        let _: () = msg_send![win, setFrame: rect display: NO animate: NO];
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = origin;
        window.resize(size);
    }
}

/// Capture the currently active OS foreground window handle before popping up a transient HUD.
pub fn capture_foreground() -> usize {
    #[cfg(target_os = "windows")]
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as usize
    }
    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}

/// Restore OS keyboard focus back to `hwnd` captured before opening a transient HUD.
pub fn restore_foreground(hwnd: usize) {
    if hwnd == 0 { return; }
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};
        let h = HWND(hwnd as *mut std::ffi::c_void);
        if IsWindow(Some(h)).as_bool() {
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Bring a newly created Win32 popup window reliably into OS foreground focus (e.g. from a global hotkey).
pub fn force_foreground(window: &Window) {
    let handle = crate::printing::parent_of(window);
    if handle == 0 { return; }
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowPos};
        let hwnd = HWND(handle as *mut std::ffi::c_void);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(hwnd);
    }
}

impl Workspace {
    /// The "…" menu's switch.
    pub fn set_on_top(&mut self, on: bool, window: &Window, cx: &mut Context<Self>) {
        self.on_top = on;
        set(window, on);
        cx.notify();
    }
}

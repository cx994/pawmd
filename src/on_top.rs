//! 窗口保持在最前 (#127): the "…" menu floats this window above other apps'
//! windows, like a sticky note, until it is turned off or the window closes;
//! on macOS and Windows alike, the menu only. Not remembered: a window left above
//! everything is easy to forget, so it is turned on each time.
use crate::app::Workspace;
use gpui::*;
use crate::capsule_scheduler::{RectF, WorkArea};
use crate::sticky_store::MonitorAnchor;
use std::rc::Rc;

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
        use objc::runtime::{YES, Object};
        use objc::{msg_send, sel, sel_impl};
        let win: *mut Object = msg_send![handle as *mut Object, window];
        if !win.is_null() { let _: () = msg_send![win, setHasShadow: YES]; }
    }
}

pub fn make_sticky_surface(window: &Window) {
    make_borderless_transparent(window);
    #[cfg(target_os = "macos")]
    unsafe {
        use objc::runtime::{NO, Object};
        use objc::{msg_send, sel, sel_impl};
        let win: *mut Object = msg_send![crate::printing::parent_of(window) as *mut Object, window];
        if !win.is_null() { let _: () = msg_send![win, setHasShadow: NO]; }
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

pub struct DisplayArea {
    pub display: Rc<dyn PlatformDisplay>,
    pub area: WorkArea,
    global_x: f32,
    global_y: f32,
}

impl DisplayArea {
    pub fn id(&self) -> DisplayId { self.display.id() }

    pub fn new(display: Rc<dyn PlatformDisplay>) -> Self {
        let b = display.visible_bounds();
        #[cfg(target_os = "macos")]
        let (global_x, global_y) = mac_work_frame(display.id()).map(|(frame, primary_top)| {
            (frame.origin.x as f32, (primary_top - frame.origin.y - frame.size.height) as f32)
        }).unwrap_or((b.origin.x.into(), b.origin.y.into()));
        #[cfg(not(target_os = "macos"))]
        let (global_x, global_y) = (b.origin.x.into(), b.origin.y.into());
        Self { display, area: WorkArea { width: b.size.width.into(), height: b.size.height.into() }, global_x, global_y }
    }

    pub fn anchor(&self, rect: RectF) -> MonitorAnchor {
        MonitorAnchor { display_uuid: self.display.uuid().map(|id| id.to_string()).unwrap_or_default(), x: rect.x, y: rect.y }
    }

    pub fn legacy_bounds(&self, rect: RectF) -> [f32; 4] {
        [self.global_x + rect.x, self.global_y + rect.y, rect.w, rect.h]
    }

    pub fn legacy_local(&self, rect: [f32; 4]) -> (f32, f32) {
        (rect[0] - self.global_x, rect[1] - self.global_y)
    }

    pub fn initial_bounds(&self, rect: RectF) -> WindowBounds {
        #[cfg(target_os = "macos")]
        let (x, y) = {
            let b = self.display.visible_bounds();
            (f32::from(b.origin.x) + rect.x, f32::from(b.origin.y) + rect.y)
        };
        #[cfg(not(target_os = "macos"))]
        let (x, y) = (self.global_x + rect.x, self.global_y + rect.y);
        WindowBounds::Windowed(Bounds::new(point(px(x), px(y)), size(px(rect.w), px(rect.h))))
    }
}

pub fn resolve_display(cx: &App, saved: Option<&MonitorAnchor>, legacy: Option<[f32; 4]>) -> Option<DisplayArea> {
    let displays = cx.displays().into_iter().map(DisplayArea::new).collect();
    pick_display(displays, cx.primary_display().map(|d| d.id()), saved, legacy)
}

fn pick_display(mut displays: Vec<DisplayArea>, primary: Option<DisplayId>, saved: Option<&MonitorAnchor>, legacy: Option<[f32; 4]>) -> Option<DisplayArea> {
    let saved = saved.filter(|s| !s.display_uuid.is_empty()).and_then(|s| {
        displays.iter().position(|d| d.display.uuid().is_ok_and(|id| id.to_string() == s.display_uuid))
    });
    let plausible = || {
        let b = legacy?;
        displays.iter().position(|d| {
            let (x, y) = d.legacy_local(b);
            let (x, y) = (x + b[2] / 2., y + b[3] / 2.);
            x >= 0. && x < d.area.width && y >= 0. && y < d.area.height
        })
    };
    let index = saved.or_else(plausible).or_else(|| displays.iter().position(|d| Some(d.id()) == primary))?;
    Some(displays.swap_remove(index))
}

#[cfg(target_os = "windows")]
fn native_rect(local: RectF, left: i32, top: i32, scale: f32) -> (i32, i32, i32, i32) {
    let px = |value: f32| (value * scale).round() as i32;
    (left + px(local.x), top + px(local.y), px(local.w).max(1), px(local.h).max(1))
}

#[cfg(target_os = "windows")]
fn local_rect(native: windows::Win32::Foundation::RECT, work: windows::Win32::Foundation::RECT, scale: f32) -> RectF {
    RectF { x: (native.left - work.left) as f32 / scale, y: (native.top - work.top) as f32 / scale,
        w: (native.right - native.left) as f32 / scale, h: (native.bottom - native.top) as f32 / scale }
}

#[cfg(target_os = "windows")]
fn win_display_metrics(id: DisplayId) -> Option<(windows::Win32::Foundation::RECT, f32)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let monitor = HMONITOR(u64::from(id) as _);
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut x, mut y) = (0, 0);
    unsafe {
        if !GetMonitorInfoW(monitor, &mut info).as_bool() { return None; }
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).ok()?;
    }
    Some((info.rcWork, (x as f32 / 96.).max(0.5)))
}

#[cfg(target_os = "macos")]
fn mac_work_frame(id: DisplayId) -> Option<(core_graphics::geometry::CGRect, f64)> {
    use core_graphics::geometry::CGRect;
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let screens: *mut Object = msg_send![class!(NSScreen), screens];
        let count: usize = msg_send![screens, count];
        if count == 0 { return None; }
        let primary: *mut Object = msg_send![screens, objectAtIndex: 0usize];
        let main: CGRect = msg_send![primary, frame];
        let key: *mut Object = msg_send![class!(NSString), stringWithUTF8String: c"NSScreenNumber".as_ptr()];
        for i in 0..count {
            let screen: *mut Object = msg_send![screens, objectAtIndex: i];
            let desc: *mut Object = msg_send![screen, deviceDescription];
            let number: *mut Object = msg_send![desc, objectForKey: key];
            let raw: u32 = msg_send![number, unsignedIntValue];
            if u64::from(raw) == u64::from(id) {
                return Some((msg_send![screen, visibleFrame], main.origin.y + main.size.height));
            }
        }
        None
    }
}

pub fn window_anchor_on_display(window: &Window, cx: &App) -> Option<(DisplayArea, RectF)> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let hwnd = HWND(crate::printing::parent_of(window) as _);
        let mut b = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut b) }.ok()?;
        let id = DisplayId::new(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }.0 as u64);
        let (work, scale) = win_display_metrics(id)?;
        let d = cx.displays().into_iter().find(|d| d.id() == id)?;
        let rect = local_rect(b, work, scale);
        Some((DisplayArea::new(d), rect))
    }
    #[cfg(target_os = "macos")]
    {
        use core_graphics::geometry::CGRect;
        use objc::runtime::Object;
        use objc::{msg_send, sel, sel_impl};
        let d = DisplayArea::new(window.display(cx)?);
        let (work, _) = mac_work_frame(d.id())?;
        let view = crate::printing::parent_of(window) as *mut Object;
        unsafe {
            let win: *mut Object = msg_send![view, window];
            if win.is_null() { return None; }
            let b: CGRect = msg_send![win, frame];
            let rect = RectF { x: (b.origin.x - work.origin.x) as f32,
                y: (work.origin.y + work.size.height - b.origin.y - b.size.height) as f32,
                w: b.size.width as f32, h: b.size.height as f32 };
            Some((d, rect))
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let d = DisplayArea::new(window.display(cx)?);
        let WindowBounds::Windowed(b) = window.window_bounds() else { return None };
        let rect = RectF { x: f32::from(b.origin.x) - d.global_x, y: f32::from(b.origin.y) - d.global_y,
            w: b.size.width.into(), h: b.size.height.into() };
        Some((d, rect))
    }
}

pub fn set_bounds_on_display(window: &mut Window, d: &DisplayArea, rect: RectF, cx: &App) {
    #[cfg(target_os = "windows")]
    if let Some((work, scale)) = win_display_metrics(d.id()) {
        let handle = window.window_handle();
        let raw = crate::printing::parent_of(window);
        if raw != 0 {
            let (x, y, w, h) = native_rect(rect, work.left, work.top, scale);
            cx.spawn(async move |cx| {
                if !cx.update(|cx| cx.windows().contains(&handle)) { return; }
                use windows::Win32::Foundation::HWND;
                use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};
                let hwnd = HWND(raw as _);
                if unsafe { IsWindow(Some(hwnd)).as_bool() } {
                    let _ = unsafe { SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
                }
            }).detach();
            return;
        }
    }
    #[cfg(target_os = "macos")]
    if let Some((work, _)) = mac_work_frame(d.id()) {
        let handle = window.window_handle();
        let raw = crate::printing::parent_of(window);
        if raw != 0 {
            let x = work.origin.x + f64::from(rect.x);
            let y = work.origin.y + work.size.height - f64::from(rect.y + rect.h);
            let w = f64::from(rect.w);
            let h = f64::from(rect.h);
            cx.spawn(async move |cx| {
                if !cx.update(|cx| cx.windows().contains(&handle)) { return; }
                use core_graphics::geometry::{CGPoint, CGRect, CGSize};
                use objc::runtime::{NO, Object};
                use objc::{msg_send, sel, sel_impl};
                unsafe {
                    let win: *mut Object = msg_send![raw as *mut Object, window];
                    if !win.is_null() {
                        let b = CGRect::new(&CGPoint::new(x, y), &CGSize::new(w, h));
                        let _: () = msg_send![win, setFrame: b display: NO animate: NO];
                    }
                }
            }).detach();
            return;
        }
    }
    let _ = (d, cx);
    window.resize(size(px(rect.w), px(rect.h)));
}

pub fn primary_mouse_down() -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
        let vk = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
        unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
    }
    #[cfg(target_os = "macos")]
    { use objc::{class, msg_send, sel, sel_impl}; let buttons: usize = unsafe { msg_send![class!(NSEvent), pressedMouseButtons] }; buttons & 1 != 0 }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    { false }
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

#[cfg(test)]
mod placement_tests {
    use super::{DisplayArea, MonitorAnchor, RectF, WorkArea, pick_display};
    use gpui::{Bounds, DisplayId, Pixels, PlatformDisplay, point, px, size};
    use std::rc::Rc;

    #[derive(Debug)]
    struct Display(u64);
    impl PlatformDisplay for Display {
        fn id(&self) -> DisplayId { DisplayId::new(self.0) }
        fn uuid(&self) -> anyhow::Result<uuid::Uuid> { Ok(uuid::Uuid::from_u128(self.0.into())) }
        fn bounds(&self) -> Bounds<Pixels> { Bounds::new(point(px(0.), px(0.)), size(px(900.), px(700.))) }
        fn refresh_interval(&self) -> Option<std::time::Duration> { None }
    }

    #[test]
    fn restore_prefers_uuid_then_legacy_negative_origin_then_primary() {
        let displays = || vec![
            DisplayArea { display: Rc::new(Display(1)), area: WorkArea { width: 900., height: 700. }, global_x: 0., global_y: 0. },
            DisplayArea { display: Rc::new(Display(2)), area: WorkArea { width: 1300., height: 900. }, global_x: -1300., global_y: -40. },
        ];
        let primary = Some(DisplayId::new(1));
        let secondary = uuid::Uuid::from_u128(2).to_string();
        let anchor = MonitorAnchor { display_uuid: secondary, x: 10., y: 20. };
        assert_eq!(pick_display(displays(), primary, Some(&anchor), Some([0., 0., 308., 340.])).unwrap().id(), DisplayId::new(2));
        let negative = [-900., -20., 308., 340.];
        assert_eq!(pick_display(displays(), primary, None, Some(negative)).unwrap().id(), DisplayId::new(2));
        let removed = displays().into_iter().take(1).collect();
        let chosen = pick_display(removed, primary, Some(&anchor), Some(negative)).unwrap();
        assert_eq!(chosen.id(), DisplayId::new(1));
        assert_eq!(RectF { x: -900., y: -20., w: 308., h: 340. }.clamped(chosen.area).x, 0.);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn placement_uses_destination_dpi_with_negative_origin_and_taskbar() {
        use super::{native_rect, local_rect};
        use windows::Win32::Foundation::RECT;
        let local = RectF { x: 30., y: 10., w: 300., h: 340. };
        assert_eq!(native_rect(local, 0, 0, 1.), (30, 10, 300, 340));
        let work = RECT { left: -1870, top: -40, right: 0, bottom: 1040 };
        let (x, y, w, h) = native_rect(local, work.left, work.top, 1.5);
        assert_eq!((x, y, w, h), (-1825, -25, 450, 510));
        assert_eq!(local_rect(RECT { left: x, top: y, right: x + w, bottom: y + h }, work, 1.5), local);
    }
}

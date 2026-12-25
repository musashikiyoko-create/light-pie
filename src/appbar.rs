use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
    DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
    UpdateWindow,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowRect, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOP,
    HWND_TOPMOST, IsIconic, IsWindowVisible, SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED,
    SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, WM_APP,
};
use windows::core::{BOOL, PCSTR};

pub const APPBAR_CALLBACK_MSG: u32 = WM_APP + 101;

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut core::ffi::c_void,
    cb_data: usize,
}

/// Applies or removes native Windows 11 DWM acrylic blur behind a window.
pub fn apply_acrylic(hwnd: HWND, enabled: bool, gradient_abgr: u32) {
    unsafe {
        let Ok(user32) = GetModuleHandleA(PCSTR::from_raw(c"user32.dll".as_ptr() as *const u8))
        else {
            return;
        };
        let Some(proc_fn) = GetProcAddress(
            user32,
            PCSTR::from_raw(c"SetWindowCompositionAttribute".as_ptr() as *const u8),
        ) else {
            return;
        };
        type SetWcaFn =
            unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;
        let set_wca: SetWcaFn = std::mem::transmute(proc_fn);

        let col = if (gradient_abgr >> 24) == 0 {
            (0x01 << 24) | (gradient_abgr & 0x00FF_FFFF)
        } else {
            gradient_abgr
        };
        let mut accent = AccentPolicy {
            accent_state: if enabled { 4 } else { 0 },
            accent_flags: if enabled { 2 } else { 0 },
            gradient_color: if enabled { col } else { 0 },
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: 19,
            pv_data: &mut accent as *mut _ as *mut core::ffi::c_void,
            cb_data: std::mem::size_of::<AccentPolicy>(),
        };
        let _ = set_wca(hwnd, &mut data);
    }
}

pub struct AppBarState {
    pub hwnd: HWND,
    pub registered: bool,
    pub logical_height: u32,
    pub reserve_space: bool,
    pub always_on_top: bool,
    pub fullscreen_hidden: bool,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
}

impl AppBarState {
    pub fn new(hwnd: HWND, logical_height: u32, reserve_space: bool, always_on_top: bool) -> Self {
        let mut s = Self {
            hwnd,
            registered: false,
            logical_height,
            reserve_space,
            always_on_top,
            fullscreen_hidden: false,
            width: 1920,
            height: logical_height as i32,
            dpi: 96,
        };
        if reserve_space {
            s.register();
        }
        s.apply_dwm_chrome();
        s.reposition(false);
        s
    }

    pub fn set_reserve_space(&mut self, reserve: bool) {
        self.reserve_space = reserve;
        if reserve && !self.registered {
            self.register();
        } else if !reserve && self.registered {
            self.unregister();
        }
        self.reposition(self.fullscreen_hidden);
    }

    pub fn apply_dwm_chrome(&self) {
        unsafe {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
            let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const _,
                std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            let border_none = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_BORDER_COLOR,
                &border_none as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(self.hwnd, &margins);
        }
    }

    pub fn apply_blur(&self, enabled: bool, gradient_abgr: u32) {
        apply_acrylic(self.hwnd, enabled, gradient_abgr);
    }

    fn register(&mut self) {
        if self.registered {
            return;
        }
        unsafe {
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: self.hwnd,
                uCallbackMessage: APPBAR_CALLBACK_MSG,
                ..Default::default()
            };
            if SHAppBarMessage(ABM_NEW, &mut abd) != 0 {
                self.registered = true;
            }
        }
    }

    pub fn unregister(&mut self) {
        if !self.registered {
            return;
        }
        unsafe {
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: self.hwnd,
                ..Default::default()
            };
            SHAppBarMessage(ABM_REMOVE, &mut abd);
        }
        self.registered = false;
    }

    pub fn reposition(&mut self, fullscreen_active: bool) {
        self.fullscreen_hidden = fullscreen_active;
        unsafe {
            let hmon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
                return;
            }
            let dpi = {
                let d = GetDpiForWindow(self.hwnd);
                if d == 0 { primary_dpi() } else { d }
            };
            self.dpi = dpi;
            let phys_h = (((self.logical_height as u64 * dpi as u64) + 48) / 96) as i32;

            let mut rc = RECT {
                left: mi.rcMonitor.left,
                top: mi.rcMonitor.top,
                right: mi.rcMonitor.right,
                bottom: mi.rcMonitor.top + phys_h,
            };

            if self.reserve_space && self.registered {
                let mut abd = APPBARDATA {
                    cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                    hWnd: self.hwnd,
                    uEdge: ABE_TOP,
                    rc,
                    ..Default::default()
                };
                SHAppBarMessage(ABM_QUERYPOS, &mut abd);
                abd.rc.bottom = abd.rc.top + phys_h;
                SHAppBarMessage(ABM_SETPOS, &mut abd);
                rc = abd.rc;
            }

            self.width = (rc.right - rc.left).max(1);
            self.height = (rc.bottom - rc.top).max(1);

            if fullscreen_active {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_BOTTOM),
                    rc.left,
                    rc.top,
                    self.width,
                    self.height,
                    SWP_NOACTIVATE | SWP_HIDEWINDOW,
                );
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                if self.always_on_top {
                    let _ = SetWindowPos(
                        self.hwnd,
                        Some(HWND_TOPMOST),
                        rc.left,
                        rc.top,
                        self.width,
                        self.height,
                        SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
                    );
                } else {
                    // HWND_NOTOPMOST does not lift a window from HWND_BOTTOM, so follow with HWND_TOP.
                    let _ = SetWindowPos(
                        self.hwnd,
                        Some(HWND_NOTOPMOST),
                        rc.left,
                        rc.top,
                        self.width,
                        self.height,
                        SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
                    );
                    let _ = SetWindowPos(
                        self.hwnd,
                        Some(HWND_TOP),
                        rc.left,
                        rc.top,
                        self.width,
                        self.height,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                let _ = UpdateWindow(self.hwnd);
            }
        }
    }

    pub fn is_foreground_fullscreen(&self) -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.0.is_null()
                || fg == self.hwnd
                || !IsWindowVisible(fg).as_bool()
                || IsIconic(fg).as_bool()
            {
                return false;
            }

            let mut cls_buf = [0u16; 64];
            let clen = GetClassNameW(fg, &mut cls_buf);
            if clen > 0 {
                let cls = String::from_utf16_lossy(&cls_buf[..clen as usize]);
                if matches!(
                    cls.as_str(),
                    "Progman"
                        | "WorkerW"
                        | "Shell_TrayWnd"
                        | "Shell_SecondaryTrayWnd"
                        | "LightPieStatusBarClass"
                        | "LightPieSettingsClass"
                        | "LightPieDockClass"
                        | "LightPieDockBackdropClass"
                        | "LightPieLeftIslandClass"
                        | "LightPieLauncherClass"
                        | "LightPieFilesClass"
                        | "LightPieMonitorWidgetClass"
                        | "LightPieSystemMonitorClass"
                ) {
                    return false;
                }
            }

            let bar_mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY);
            let fg_mon = MonitorFromWindow(fg, MONITOR_DEFAULTTOPRIMARY);
            if fg_mon != bar_mon {
                return false;
            }

            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(bar_mon, &mut mi).as_bool() {
                return false;
            }

            let mut fg_rc = RECT::default();
            if DwmGetWindowAttribute(
                fg,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut fg_rc as *mut RECT as *mut _,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_err()
                && GetWindowRect(fg, &mut fg_rc).is_err()
            {
                return false;
            }

            fg_rc.left <= mi.rcMonitor.left + 2
                && fg_rc.top <= mi.rcMonitor.top + 2
                && fg_rc.right >= mi.rcMonitor.right - 2
                && fg_rc.bottom >= mi.rcMonitor.bottom - 2
        }
    }
}

impl Drop for AppBarState {
    fn drop(&mut self) {
        self.unregister();
    }
}

pub fn primary_dpi() -> u32 {
    unsafe {
        let hmon = MonitorFromPoint(
            windows::Win32::Foundation::POINT { x: 0, y: 0 },
            MONITOR_DEFAULTTOPRIMARY,
        );
        let mut dx = 96u32;
        let mut dy = 96u32;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
            return dx;
        }
    }
    96
}

pub fn primary_monitor_rect() -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(
            windows::Win32::Foundation::POINT { x: 0, y: 0 },
            MONITOR_DEFAULTTOPRIMARY,
        );
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return mi.rcMonitor;
        }
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    }
}

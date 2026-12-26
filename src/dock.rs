use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{COLORREF, CloseHandle, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, HFONT, HGDIOBJ, RDW_ALLCHILDREN, RDW_FRAME,
    RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    EnumWindows, FindWindowW, GW_OWNER, GWL_EXSTYLE, GWLP_USERDATA, GetClassNameW,
    GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowLongW, GetWindowTextW,
    GetWindowThreadProcessId, HCURSOR, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IsIconic,
    IsWindow, IsWindowVisible, KillTimer, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, PostMessageW,
    RegisterClassExW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetCursor,
    SetForegroundWindow, SetLayeredWindowAttributes,
    SetTimer, SetWindowLongPtrW, SetWindowLongW, SetWindowPos, ShowWindow, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_RBUTTONUP,
    WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, PWSTR, Result as WinResult, w};

use crate::appbar::{primary_dpi, primary_monitor_rect};
use crate::canvas::{Canvas, make_font};
use crate::config::{DockConfig, DockPin, Rgba};
use crate::icons::IconCache;
use crate::widgets::actions;

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const DOCK_CLASS: PCWSTR = w!("LightPieDockClass");
pub const LEFT_ISLAND_CLASS: PCWSTR = w!("LightPieLeftIslandClass");

const TIMER_DOCK_ANIM: usize = 101;

const HEADROOM_DIP: f32 = 68.0;
const BOTTOM_MARGIN_DIP: f32 = 10.0;
const PILL_PAD_X: f32 = 18.0;
const PILL_PAD_Y: f32 = 8.0;
const ICON_GAP: f32 = 8.0;
const MAX_MAG_BOOST: f32 = 0.52;
const DIVIDER_SPACE: f32 = 16.0;
const SIDE_MARGIN_DIP: f32 = 96.0;
const MAX_UNPINNED: usize = 10;

// Bottom-left Start + Search floating pill (matches RustyFiles left island)
const LEFT_W_DIP: f32 = 252.0;
const LEFT_H_DIP: f32 = 50.0;
const LEFT_MARGIN_X_DIP: f32 = 10.0;

#[derive(Debug, Clone)]
struct RunningApp {
    hwnd: HWND,
    title: String,
    exe_path: String,
    exe_lower: String,
    is_foreground: bool,
}

#[derive(Clone)]
struct DockItem {
    key: String,
    name: String,
    path: String,
    args: String,
    pinned: bool,
    running_hwnd: Option<HWND>,
    is_foreground: bool,
    scale: f32,
    bounce_t: f32,
}

struct FontSet {
    tooltip: HFONT,
    badge: HFONT,
}

impl FontSet {
    fn create(dpi: u32) -> Self {
        let s = dpi.max(96) as f32 / 96.0;
        Self {
            tooltip: make_font("Segoe UI Variable Text Semibold", 11.5, s, FW_SEMIBOLD.0 as i32),
            badge: make_font("Segoe UI Variable Text Semibold", 15.0, s, FW_MEDIUM.0 as i32),
        }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        unsafe {
            for f in [self.tooltip, self.badge] {
                if !f.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ItemRect {
    idx: usize,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    cx: f32,
}

struct DockWinState {
    hwnd: HWND,
    bar_hwnd: HWND,
    open_monitor_msg: u32,
    open_settings_msg: u32,
    open_files_msg: u32,
    cfg: DockConfig,
    dpi: u32,
    mon: RECT,
    items: Vec<DockItem>,
    icons: IconCache,
    canvas: Canvas,
    fonts: FontSet,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    tracking_mouse: bool,
    mouse_inside: bool,
    mouse_lx: f32,
    mouse_ly: f32,
    hovered_idx: Option<usize>,
    anim_running: bool,
    reveal: f32,
    fullscreen_hidden: bool,
    win_x: i32,
    win_y: i32,
    win_w_dip: f32,
    win_h_dip: f32,
    last_item_rects: Vec<ItemRect>,
    last_pill_l: f32,
    last_pill_r: f32,
    last_pill_t: f32,
    last_pill_b: f32,
}

// ---------------------------------------------------------------------------
// Bottom-Left Start + Search Pill Island (exact RustyFiles left island)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeftHit {
    Start,
    Search,
}

struct LeftIslandState {
    hwnd: HWND,
    bar_hwnd: HWND,
    open_launcher_msg: u32,
    dpi: u32,
    mon: RECT,
    canvas: Canvas,
    font_search: HFONT,
    font_icon: HFONT,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    hovered: Option<LeftHit>,
    tracking: bool,
    fullscreen_hidden: bool,
}

impl Drop for LeftIslandState {
    fn drop(&mut self) {
        unsafe {
            for f in [self.font_search, self.font_icon] {
                if !f.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
        }
    }
}

pub struct DockController {
    hwnd: Option<HWND>,
    left_hwnd: Option<HWND>,
    taskbar_hidden: bool,
}

impl DockController {
    pub fn new() -> Self {
        Self {
            hwnd: None,
            left_hwnd: None,
            taskbar_hidden: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        bar_hwnd: HWND,
        open_monitor_msg: u32,
        open_settings_msg: u32,
        open_launcher_msg: u32,
        open_files_msg: u32,
        cfg: &DockConfig,
        fullscreen_hidden: bool,
    ) {
        if !cfg.enabled {
            self.destroy();
            self.apply_taskbar_visibility(false);
            return;
        }

        // 1. Center Dock Pill
        if self.hwnd.is_none() {
            self.hwnd = create_dock_window(
                bar_hwnd,
                open_monitor_msg,
                open_settings_msg,
                open_files_msg,
                cfg,
                fullscreen_hidden,
            );
        } else if let Some(h) = self.hwnd {
            let ptr = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *mut DockWinState;
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                st.cfg = cfg.clone();
                st.dpi = primary_dpi().max(96);
                st.mon = primary_monitor_rect();
                st.fonts = FontSet::create(st.dpi);
                st.fullscreen_hidden = fullscreen_hidden;
                if !cfg.auto_hide {
                    st.reveal = 1.0;
                }
                st.rebuild_items();
                st.apply_visibility_and_render();
            }
        }

        // 2. Bottom-Left Start + Search Pill Island
        if cfg.show_left_island {
            if self.left_hwnd.is_none() {
                self.left_hwnd =
                    create_left_island(bar_hwnd, open_launcher_msg, fullscreen_hidden);
            } else if let Some(lh) = self.left_hwnd {
                let ptr = unsafe { GetWindowLongPtrW(lh, GWLP_USERDATA) } as *mut LeftIslandState;
                if !ptr.is_null() {
                    let st = unsafe { &mut *ptr };
                    st.dpi = primary_dpi().max(96);
                    st.mon = primary_monitor_rect();
                    st.fullscreen_hidden = fullscreen_hidden;
                    st.apply_visibility_and_render();
                }
            }
        } else {
            self.destroy_left_island();
        }

        self.apply_taskbar_visibility(cfg.hide_windows_taskbar);
    }

    pub fn refresh_running(&self) {
        if self.taskbar_hidden {
            ensure_windows_taskbar_hidden();
        }
        let Some(h) = self.hwnd else { return };
        let ptr = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *mut DockWinState;
        if ptr.is_null() {
            return;
        }
        let st = unsafe { &mut *ptr };
        if st.rebuild_items() {
            st.render_frame();
        }
    }

    pub fn set_fullscreen_hidden(&self, hidden: bool) {
        if let Some(h) = self.hwnd {
            let ptr = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *mut DockWinState;
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                if st.fullscreen_hidden != hidden {
                    st.fullscreen_hidden = hidden;
                    st.apply_visibility_and_render();
                }
            }
        }
        if let Some(lh) = self.left_hwnd {
            let ptr = unsafe { GetWindowLongPtrW(lh, GWLP_USERDATA) } as *mut LeftIslandState;
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                if st.fullscreen_hidden != hidden {
                    st.fullscreen_hidden = hidden;
                    st.apply_visibility_and_render();
                }
            }
        }
    }

    pub fn on_display_change(&mut self, cfg: &DockConfig) {
        if let Some(h) = self.hwnd {
            let ptr = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *mut DockWinState;
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                st.dpi = primary_dpi().max(96);
                st.mon = primary_monitor_rect();
                st.fonts = FontSet::create(st.dpi);
                st.render_frame();
            }
        }
        if let Some(lh) = self.left_hwnd {
            let ptr = unsafe { GetWindowLongPtrW(lh, GWLP_USERDATA) } as *mut LeftIslandState;
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                st.dpi = primary_dpi().max(96);
                st.mon = primary_monitor_rect();
                st.apply_visibility_and_render();
            }
        }
        if cfg.enabled && cfg.hide_windows_taskbar {
            set_windows_taskbar_hidden(true);
            self.taskbar_hidden = true;
        }
    }

    fn apply_taskbar_visibility(&mut self, hide: bool) {
        if self.taskbar_hidden != hide {
            set_windows_taskbar_hidden(hide);
            self.taskbar_hidden = hide;
        } else if hide {
            set_windows_taskbar_hidden(true);
        }
    }

    fn destroy_left_island(&mut self) {
        if let Some(h) = self.left_hwnd.take() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
    }

    pub fn destroy(&mut self) {
        self.destroy_left_island();
        if let Some(h) = self.hwnd.take() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
        if self.taskbar_hidden {
            set_windows_taskbar_hidden(false);
            self.taskbar_hidden = false;
        }
    }
}

impl Drop for DockController {
    fn drop(&mut self) {
        self.destroy();
    }
}

pub fn register_dock_classes() {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };

    let wc_dock = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(dock_wndproc),
        hInstance: hinst.into(),
        hCursor: cursor,
        lpszClassName: DOCK_CLASS,
        ..Default::default()
    };
    let wc_left = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(left_island_wndproc),
        hInstance: hinst.into(),
        hCursor: cursor,
        lpszClassName: LEFT_ISLAND_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc_dock);
        RegisterClassExW(&wc_left);
    }
}

static ORIG_TASKBAR_STATE: AtomicIsize = AtomicIsize::new(-1);
static LAST_HIDDEN_TRAY: AtomicIsize = AtomicIsize::new(0);

fn set_tray_cloaked_alpha(hwnd: HWND, hide: bool) {
    unsafe {
        if hide {
            // Keep WS_VISIBLE set so Windows 11 Precision Touchpad 3/4-finger gestures,
            // Task View, and Virtual Desktops keep working cleanly.
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let want = ex | WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
            if want != ex {
                SetWindowLongW(hwnd, GWL_EXSTYLE, want as i32);
            }
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        } else {
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex & WS_EX_LAYERED.0) != 0 {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            }
            let want = ex & !(WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0);
            if want != ex {
                SetWindowLongW(hwnd, GWL_EXSTYLE, want as i32);
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
            let _ = RedrawWindow(
                Some(hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN | RDW_FRAME,
            );
        }
    }
}

fn apply_secondary_trays(hide: bool) {
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let mut cls = [0u16; 64];
        let n = unsafe { GetClassNameW(hwnd, &mut cls) };
        if n > 0 {
            let name = String::from_utf16_lossy(&cls[..n as usize]);
            if name == "Shell_SecondaryTrayWnd" {
                set_tray_cloaked_alpha(hwnd, lparam.0 != 0);
            }
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(if hide { 1 } else { 0 }));
    }
}

fn ensure_windows_taskbar_hidden() {
    unsafe {
        if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())
            && !tray.0.is_null()
        {
            let cur = tray.0 as isize;
            if LAST_HIDDEN_TRAY.load(Ordering::Relaxed) != cur {
                set_windows_taskbar_hidden(true);
            }
        }
    }
}

pub fn set_windows_taskbar_hidden(hide: bool) {
    unsafe {
        if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())
            && !tray.0.is_null()
        {
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: tray,
                ..Default::default()
            };
            if hide {
                if ORIG_TASKBAR_STATE.load(Ordering::Relaxed) < 0 {
                    let prev = SHAppBarMessage(ABM_GETSTATE, &mut abd) as isize;
                    ORIG_TASKBAR_STATE.store(prev, Ordering::Relaxed);
                }
                abd.lParam = LPARAM(ABS_AUTOHIDE as isize);
                let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
                set_tray_cloaked_alpha(tray, true);
                apply_secondary_trays(true);
                LAST_HIDDEN_TRAY.store(tray.0 as isize, Ordering::Relaxed);
            } else {
                ORIG_TASKBAR_STATE.store(-1, Ordering::Relaxed);
                // First exit native auto-hide so Explorer slides the full taskbar (Start + Search + Tray) back into view
                abd.lParam = LPARAM(0);
                let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
                set_tray_cloaked_alpha(tray, false);
                apply_secondary_trays(false);
                LAST_HIDDEN_TRAY.store(0, Ordering::Relaxed);
            }
        } else if !hide {
            LAST_HIDDEN_TRAY.store(0, Ordering::Relaxed);
        }
    }
}

fn create_left_island(
    bar_hwnd: HWND,
    open_launcher_msg: u32,
    fullscreen_hidden: bool,
) -> Option<HWND> {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            LEFT_ISLAND_CLASS,
            w!("Light Pie Start Island"),
            WS_POPUP,
            0,
            0,
            260,
            54,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .ok()?
    };

    let dpi = primary_dpi().max(96);
    let scale = dpi as f32 / 96.0;
    let Ok(canvas) = Canvas::new(320, 64) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return None;
    };

    let mut state = LeftIslandState {
        hwnd,
        bar_hwnd,
        open_launcher_msg,
        dpi,
        mon: primary_monitor_rect(),
        canvas,
        font_search: make_font("Segoe UI Variable Text", 13.0, scale, FW_NORMAL.0 as i32),
        font_icon: make_font("Segoe Fluent Icons", 13.5, scale, FW_NORMAL.0 as i32),
        cursor_arrow: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        cursor_hand: unsafe { LoadCursorW(None, IDC_HAND).unwrap_or_default() },
        hovered: None,
        tracking: false,
        fullscreen_hidden,
    };
    state.apply_visibility_and_render();

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(state)) as isize);
    }
    Some(hwnd)
}

impl LeftIslandState {
    fn hit_test(&self, lx: f32, ly: f32) -> Option<LeftHit> {
        if ly < 0.0 || ly > LEFT_H_DIP || lx < 0.0 || lx > LEFT_W_DIP {
            return None;
        }
        if lx < 52.0 {
            Some(LeftHit::Start)
        } else {
            Some(LeftHit::Search)
        }
    }

    fn apply_visibility_and_render(&mut self) {
        if self.fullscreen_hidden {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            return;
        }
        let scale = self.dpi.max(96) as f32 / 96.0;
        let pw = (LEFT_W_DIP * scale).round() as i32;
        let ph = (LEFT_H_DIP * scale).round() as i32;
        let wx = self.mon.left + (LEFT_MARGIN_X_DIP * scale).round() as i32;
        let wy = self.mon.bottom - ph - (BOTTOM_MARGIN_DIP * scale).round() as i32;

        if self.canvas.ensure_size(pw, ph).is_err() {
            return;
        }

        self.canvas.clear(0x0000_0000);
        let rad = (LEFT_H_DIP - 2.0) * 0.5;

        // Clean full-stadium translucent dark glass pill (zero square acrylic corners)
        self.canvas.fill_rounded_rect(
            1.0,
            1.0,
            LEFT_W_DIP - 1.0,
            LEFT_H_DIP - 1.0,
            rad,
            Rgba::from_u32(0x1C1D22CC),
            scale,
        );
        self.canvas.fill_rounded_rect(
            2.0,
            1.5,
            LEFT_W_DIP - 2.0,
            LEFT_H_DIP * 0.44,
            rad - 1.0,
            Rgba::from_u32(0xFFFFFF0D),
            scale,
        );
        self.canvas.stroke_rounded_rect(
            1.0,
            1.0,
            LEFT_W_DIP - 1.0,
            LEFT_H_DIP - 1.0,
            rad,
            1.0,
            Rgba::from_u32(0xFFFFFF2A),
            scale,
        );

        // Windows 4-square Start logo on the left
        if self.hovered == Some(LeftHit::Start) {
            self.canvas.fill_rounded_rect(
                8.0,
                7.0,
                46.0,
                LEFT_H_DIP - 7.0,
                16.0,
                Rgba::from_u32(0xFFFFFF18),
                scale,
            );
        }
        let wx0 = 19.0;
        let wy0 = (LEFT_H_DIP - 17.0) * 0.5;
        let sq = 7.5;
        let gap = 2.0;
        let win_col = Rgba::from_u32(0xF5F7FAEE);
        self.canvas
            .fill_rounded_rect(wx0, wy0, wx0 + sq, wy0 + sq, 1.0, win_col, scale);
        self.canvas.fill_rounded_rect(
            wx0 + sq + gap,
            wy0,
            wx0 + sq * 2.0 + gap,
            wy0 + sq,
            1.0,
            win_col,
            scale,
        );
        self.canvas.fill_rounded_rect(
            wx0,
            wy0 + sq + gap,
            wx0 + sq,
            wy0 + sq * 2.0 + gap,
            1.0,
            win_col,
            scale,
        );
        self.canvas.fill_rounded_rect(
            wx0 + sq + gap,
            wy0 + sq + gap,
            wx0 + sq * 2.0 + gap,
            wy0 + sq * 2.0 + gap,
            1.0,
            win_col,
            scale,
        );

        // Inner pill-shaped Search bar on the right
        let sl = 52.0;
        let sr = LEFT_W_DIP - 8.0;
        let st = 8.0;
        let sb = LEFT_H_DIP - 8.0;
        let sh = sb - st;
        let search_fill = if self.hovered == Some(LeftHit::Search) {
            Rgba::from_u32(0xFFFFFF24)
        } else {
            Rgba::from_u32(0xFFFFFF14)
        };
        self.canvas
            .fill_rounded_rect(sl, st, sr, sb, sh * 0.5, search_fill, scale);
        self.canvas.draw_text(
            "\u{E721}",
            self.font_icon,
            sl + 12.0,
            st,
            18.0,
            sh,
            Rgba::from_u32(0xFFFFFFB8),
            true,
            false,
            scale,
        );
        self.canvas.draw_text(
            "Search",
            self.font_search,
            sl + 34.0,
            st,
            sr - sl - 42.0,
            sh,
            Rgba::from_u32(0xFFFFFFB8),
            false,
            false,
            scale,
        );

        self.canvas.present_layered(self.hwnd, wx, wy);

        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                wx,
                wy,
                pw,
                ph,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

unsafe extern "system" fn left_island_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut LeftIslandState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),

        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                unsafe {
                    SetCursor(Some(if state.hovered.is_some() {
                        state.cursor_hand
                    } else {
                        state.cursor_arrow
                    }));
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_MOUSEMOVE => {
            if !state.tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                state.tracking = true;
            }
            let (px, py) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            let next = state.hit_test(px as f32 / scale, py as f32 / scale);
            if next != state.hovered {
                state.hovered = next;
                state.apply_visibility_and_render();
            }
            LRESULT(0)
        }

        WM_MOUSELEAVE => {
            state.tracking = false;
            if state.hovered.is_some() {
                state.hovered = None;
                state.apply_visibility_and_render();
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            let (px, py) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            if let Some(hit) = state.hit_test(px as f32 / scale, py as f32 / scale) {
                let focus_search = usize::from(hit == LeftHit::Search);
                unsafe {
                    let _ = PostMessageW(
                        Some(state.bar_hwnd),
                        state.open_launcher_msg,
                        WPARAM(focus_search),
                        LPARAM(0),
                    );
                }
            }
            LRESULT(0)
        }

        WM_RBUTTONUP => {
            actions::open_start_menu();
            LRESULT(0)
        }

        WM_DESTROY => unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            LRESULT(0)
        },

        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------
// Center Magnifying Bouncy Glassy Dock Pill
// ---------------------------------------------------------------------------

fn create_dock_window(
    bar_hwnd: HWND,
    open_monitor_msg: u32,
    open_settings_msg: u32,
    open_files_msg: u32,
    cfg: &DockConfig,
    fullscreen_hidden: bool,
) -> Option<HWND> {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };

    let dock_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            DOCK_CLASS,
            w!("Light Pie Dock"),
            WS_POPUP,
            0,
            0,
            300,
            120,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .ok()?
    };

    let Ok(mut state) = DockWinState::new(
        dock_hwnd,
        bar_hwnd,
        open_monitor_msg,
        open_settings_msg,
        open_files_msg,
        cfg.clone(),
        fullscreen_hidden,
    ) else {
        unsafe {
            let _ = DestroyWindow(dock_hwnd);
        }
        return None;
    };

    state.rebuild_items();
    state.apply_visibility_and_render();

    unsafe {
        SetWindowLongPtrW(
            dock_hwnd,
            GWLP_USERDATA,
            Box::into_raw(Box::new(state)) as isize,
        );
    }

    Some(dock_hwnd)
}

impl DockWinState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        hwnd: HWND,
        bar_hwnd: HWND,
        open_monitor_msg: u32,
        open_settings_msg: u32,
        open_files_msg: u32,
        cfg: DockConfig,
        fullscreen_hidden: bool,
    ) -> WinResult<Self> {
        let dpi = primary_dpi().max(96);
        let mon = primary_monitor_rect();
        let canvas = Canvas::new(400, 64)?;
        let cursor_arrow = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let cursor_hand = unsafe { LoadCursorW(None, IDC_HAND).unwrap_or_default() };
        let reveal = if cfg.auto_hide { 0.0 } else { 1.0 };

        Ok(Self {
            hwnd,
            bar_hwnd,
            open_monitor_msg,
            open_settings_msg,
            open_files_msg,
            cfg,
            dpi,
            mon,
            items: Vec::with_capacity(24),
            icons: IconCache::new(),
            canvas,
            fonts: FontSet::create(dpi),
            cursor_arrow,
            cursor_hand,
            tracking_mouse: false,
            mouse_inside: false,
            mouse_lx: -1000.0,
            mouse_ly: -1000.0,
            hovered_idx: None,
            anim_running: false,
            reveal,
            fullscreen_hidden,
            win_x: 0,
            win_y: 0,
            win_w_dip: 320.0,
            win_h_dip: 120.0,
            last_item_rects: Vec::with_capacity(24),
            last_pill_l: 0.0,
            last_pill_r: 0.0,
            last_pill_t: 0.0,
            last_pill_b: 0.0,
        })
    }

    fn base_icon_dip(&self) -> f32 {
        self.cfg.icon_size.clamp(32, 52) as f32
    }

    fn pill_height_dip(&self) -> f32 {
        self.base_icon_dip() + PILL_PAD_Y * 2.0 + 4.0
    }

    fn start_anim(&mut self) {
        if !self.anim_running {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_DOCK_ANIM, 16, None);
            }
            self.anim_running = true;
        }
    }

    fn stop_anim(&mut self) {
        if self.anim_running {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_DOCK_ANIM);
            }
            self.anim_running = false;
        }
    }

    fn apply_visibility_and_render(&mut self) {
        if self.fullscreen_hidden {
            self.stop_anim();
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            return;
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        if !self.mouse_inside {
            self.hovered_idx = None;
        }
        self.render_frame();
    }

    fn rebuild_items(&mut self) -> bool {
        let running = enumerate_running_apps();
        let mut used = vec![false; running.len()];

        let mut next: Vec<DockItem> = Vec::with_capacity(self.cfg.pins.len() + running.len() + 1);

        // Automatically pin Light Pie itself onto the dock so its logo is always visible
        // (left-click: Settings, middle-click: System Monitor, right-click: Quit & restore taskbar).
        if !self.cfg.pins.iter().any(|p| p.path == "lightpie://app") {
            let key = "pin:lightpie://app".to_string();
            let prev = self.items.iter().find(|it| it.key == key);
            next.push(DockItem {
                key,
                name: "Light Pie".into(),
                path: "lightpie://app".into(),
                args: String::new(),
                pinned: true,
                running_hwnd: Some(self.bar_hwnd),
                is_foreground: false,
                scale: prev.map(|p| p.scale).unwrap_or(1.0),
                bounce_t: prev.map(|p| p.bounce_t).unwrap_or(0.0),
            });
        }

        for pin in &self.cfg.pins {
            let key = pin_key(pin);
            let mut matched_hwnd = if pin.path == "lightpie://app" {
                Some(self.bar_hwnd)
            } else {
                None
            };
            let mut matched_fg = false;
            for (i, app) in running.iter().enumerate() {
                if !used[i] && pin_matches_running(pin, app) {
                    used[i] = true;
                    matched_hwnd = Some(app.hwnd);
                    matched_fg = app.is_foreground;
                    break;
                }
            }
            let prev = self.items.iter().find(|it| it.key == key);
            next.push(DockItem {
                key,
                name: pin.name.clone(),
                path: pin.path.clone(),
                args: pin.args.clone(),
                pinned: true,
                running_hwnd: matched_hwnd,
                is_foreground: matched_fg,
                scale: prev.map(|p| p.scale).unwrap_or(1.0),
                bounce_t: prev.map(|p| p.bounce_t).unwrap_or(0.0),
            });
        }

        let mut unpinned_added = 0usize;
        let mut seen_exes: Vec<String> = Vec::new();
        for (i, app) in running.iter().enumerate() {
            if used[i] || unpinned_added >= MAX_UNPINNED {
                continue;
            }
            let dedup = if !app.exe_lower.is_empty() {
                app.exe_lower.clone()
            } else {
                app.title.to_lowercase()
            };
            if seen_exes.contains(&dedup) {
                if app.is_foreground
                    && let Some(slot) = next
                        .iter_mut()
                        .find(|it| !it.pinned && it.key == format!("run:{dedup}"))
                {
                    slot.is_foreground = true;
                    slot.running_hwnd = Some(app.hwnd);
                }
                continue;
            }
            seen_exes.push(dedup.clone());
            let key = format!("run:{dedup}");
            let prev = self.items.iter().find(|it| it.key == key);
            let display_name = friendly_app_name(&app.exe_path, &app.title);
            next.push(DockItem {
                key,
                name: display_name,
                path: app.exe_path.clone(),
                args: String::new(),
                pinned: false,
                running_hwnd: Some(app.hwnd),
                is_foreground: app.is_foreground,
                scale: prev.map(|p| p.scale).unwrap_or(1.0),
                bounce_t: prev.map(|p| p.bounce_t).unwrap_or(0.0),
            });
            unpinned_added += 1;
        }

        let changed = next.len() != self.items.len()
            || next.iter().zip(self.items.iter()).any(|(a, b)| {
                a.key != b.key
                    || a.running_hwnd != b.running_hwnd
                    || a.is_foreground != b.is_foreground
                    || a.name != b.name
            });

        self.items = next;
        if let Some(h) = self.hovered_idx
            && h >= self.items.len()
        {
            self.hovered_idx = None;
        }
        changed
    }

    fn step_animation(&mut self) {
        let mut active = false;

        let target_reveal = if !self.cfg.auto_hide || self.mouse_inside {
            1.0
        } else {
            0.0
        };
        let dr = target_reveal - self.reveal;
        if dr.abs() > 0.004 {
            self.reveal += dr * 0.26;
            active = true;
        } else {
            self.reveal = target_reveal;
        }

        let base = self.base_icon_dip();
        let sigma = base * 1.48;
        let can_mag = self.cfg.magnify && self.mouse_inside && self.reveal > 0.4;
        let centers = self.estimate_resting_centers();

        for (i, item) in self.items.iter_mut().enumerate() {
            let target_scale = if can_mag && i < centers.len() {
                let dx = self.mouse_lx - centers[i];
                let norm = dx / sigma;
                1.0 + MAX_MAG_BOOST * (-norm * norm).exp()
            } else {
                1.0
            };

            let ds = target_scale - item.scale;
            if ds.abs() > 0.002 {
                item.scale += ds * 0.28;
                active = true;
            } else {
                item.scale = target_scale;
            }

            if item.bounce_t > 0.002 {
                item.bounce_t = (item.bounce_t - 0.024).max(0.0);
                active = true;
            } else {
                item.bounce_t = 0.0;
            }
        }

        if self.mouse_inside {
            self.hovered_idx = self.hit_test_item(self.mouse_lx, self.mouse_ly);
        } else {
            self.hovered_idx = None;
        }
        self.render_frame();

        if !active {
            self.stop_anim();
        }
    }

    fn estimate_resting_centers(&self) -> Vec<f32> {
        let base = self.base_icon_dip();
        let pinned_cnt = self.items.iter().filter(|i| i.pinned).count();
        let has_unpinned = pinned_cnt < self.items.len() && pinned_cnt > 0;
        let mut total_w = PILL_PAD_X * 2.0 + (self.items.len() as f32) * base;
        if self.items.len() > 1 {
            total_w += ((self.items.len() - 1) as f32) * ICON_GAP;
        }
        if has_unpinned {
            total_w += DIVIDER_SPACE;
        }
        let start_x = (self.win_w_dip - total_w) * 0.5 + PILL_PAD_X;
        let mut x = start_x;
        let mut out = Vec::with_capacity(self.items.len());
        for (i, _) in self.items.iter().enumerate() {
            if has_unpinned && i == pinned_cnt {
                x += DIVIDER_SPACE;
            }
            out.push(x + base * 0.5);
            x += base + ICON_GAP;
        }
        out
    }

    fn render_frame(&mut self) {
        if self.fullscreen_hidden {
            return;
        }

        let scale = self.dpi.max(96) as f32 / 96.0;
        let base = self.base_icon_dip();
        let pill_h = self.pill_height_dip();
        let pill_radius = pill_h * 0.5;
        let pinned_cnt = self.items.iter().filter(|i| i.pinned).count();
        let has_unpinned = pinned_cnt < self.items.len() && pinned_cnt > 0;

        let mut content_w = 0.0f32;
        for (i, item) in self.items.iter().enumerate() {
            if i > 0 {
                content_w += ICON_GAP;
            }
            if has_unpinned && i == pinned_cnt {
                content_w += DIVIDER_SPACE;
            }
            content_w += base * item.scale;
        }
        let pill_w = (content_w + PILL_PAD_X * 2.0).max(90.0);

        let rest_content = (self.items.len() as f32) * base
            + (self.items.len().saturating_sub(1) as f32) * ICON_GAP
            + if has_unpinned { DIVIDER_SPACE } else { 0.0 };
        let max_mon_w_dip = ((self.mon.right - self.mon.left) as f32 / scale - 16.0).max(240.0);
        let desired_w_dip = (rest_content + PILL_PAD_X * 2.0 + SIDE_MARGIN_DIP * 2.0)
            .max(pill_w + 64.0)
            .min(max_mon_w_dip);
        let desired_h_dip = HEADROOM_DIP + pill_h + BOTTOM_MARGIN_DIP;

        self.win_w_dip = desired_w_dip;
        self.win_h_dip = desired_h_dip;

        let phys_w = (desired_w_dip * scale).round().max(1.0) as i32;
        let phys_h = (desired_h_dip * scale).round().max(1.0) as i32;
        let win_x = self.mon.left + ((self.mon.right - self.mon.left) - phys_w) / 2;
        let win_y = self.mon.bottom - phys_h;
        self.win_x = win_x;
        self.win_y = win_y;

        if self.canvas.ensure_size(phys_w, phys_h).is_err() {
            return;
        }

        self.canvas.clear(0x0000_0000);

        if self.cfg.auto_hide && self.reveal < 0.02 {
            let trig_w = (pill_w * 0.7).max(160.0);
            let tl = (desired_w_dip - trig_w) * 0.5;
            self.canvas.fill_rect(
                tl,
                desired_h_dip - 4.0,
                tl + trig_w,
                desired_h_dip,
                Rgba::from_u32(0xFFFFFF02),
                scale,
            );
            self.last_item_rects.clear();
            self.canvas.present_layered(self.hwnd, win_x, win_y);
            return;
        }

        let slide_y = (1.0 - self.reveal) * (pill_h + BOTTOM_MARGIN_DIP + 12.0);
        let pill_l = (desired_w_dip - pill_w) * 0.5;
        let pill_r = pill_l + pill_w;
        let pill_t = HEADROOM_DIP + slide_y;
        let pill_b = pill_t + pill_h;
        self.last_pill_l = pill_l;
        self.last_pill_r = pill_r;
        self.last_pill_t = pill_t;
        self.last_pill_b = pill_b;

        // Soft drop shadow + clean full-stadium translucent glass pill (zero square acrylic halo)
        self.canvas.fill_rounded_rect(
            pill_l + 2.0,
            pill_t + 2.0,
            pill_r - 2.0,
            pill_b + 3.0,
            pill_radius,
            Rgba::from_u32(0x00000042),
            scale,
        );
        self.canvas.fill_rounded_rect(
            pill_l,
            pill_t,
            pill_r,
            pill_b,
            pill_radius,
            Rgba::from_u32(0x1C1D22CC),
            scale,
        );
        self.canvas.fill_rounded_rect(
            pill_l + 2.0,
            pill_t + 1.0,
            pill_r - 2.0,
            pill_t + pill_h * 0.44,
            pill_radius - 1.0,
            Rgba::from_u32(0xFFFFFF0D),
            scale,
        );
        self.canvas.stroke_rounded_rect(
            pill_l,
            pill_t,
            pill_r,
            pill_b,
            pill_radius,
            1.0,
            Rgba::from_u32(0xFFFFFF2C),
            scale,
        );

        self.last_item_rects.clear();
        let baseline_y = pill_b - PILL_PAD_Y - 3.0;
        let mut cursor_x = pill_l + PILL_PAD_X;

        for idx in 0..self.items.len() {
            if has_unpinned && idx == pinned_cnt {
                let div_x = cursor_x + DIVIDER_SPACE * 0.5 - ICON_GAP * 0.5;
                self.canvas.fill_rect(
                    div_x,
                    pill_t + 13.0,
                    div_x + 1.0,
                    pill_b - 13.0,
                    Rgba::from_u32(0xFFFFFF24),
                    scale,
                );
                cursor_x += DIVIDER_SPACE;
            }

            let item_scale = self.items[idx].scale;
            let bounce_t = self.items[idx].bounce_t;
            let sz = base * item_scale;
            let lift = (item_scale - 1.0) * 14.0;
            let bounce_y = if bounce_t > 0.001 {
                let phase = 1.0 - bounce_t;
                (phase * std::f32::consts::PI * 3.0).sin().abs() * (-phase * 2.0).exp() * 16.0
            } else {
                0.0
            };

            let ix = cursor_x;
            let iy = baseline_y - sz - lift - bounce_y;
            let cx = ix + sz * 0.5;

            self.last_item_rects.push(ItemRect {
                idx,
                left: ix,
                top: iy,
                right: ix + sz,
                bottom: baseline_y + 4.0,
                cx,
            });

            let key = self.items[idx].key.clone();
            let path = self.items[idx].path.clone();
            let name = self.items[idx].name.clone();
            let hwnd = self.items[idx].running_hwnd;

            let self_exe_owned = if path == "lightpie://app" {
                std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let icon_lookup_path = if path == "lightpie://app" {
                self_exe_owned.as_str()
            } else if path == "lightpie://files" {
                "explorer.exe"
            } else {
                path.as_str()
            };
            if path.starts_with("shell:") && name.to_lowercase().contains("omen") {
                self.draw_builtin_omen_icon(ix, iy, sz, scale);
            } else if let Some(bmp) = self.icons.get_for_path(&key, icon_lookup_path, hwnd) {
                if item_scale > 1.08 || bounce_y > 1.0 {
                    self.canvas.fill_rounded_rect(
                        ix + sz * 0.14,
                        baseline_y - 3.0,
                        ix + sz * 0.86,
                        baseline_y + 1.0,
                        2.0,
                        Rgba::from_u32(0x00000040),
                        scale,
                    );
                }
                self.canvas
                    .draw_bgra_scaled(&bmp.pixels, bmp.w, bmp.h, ix, iy, sz, sz, scale);
            } else {
                self.draw_fallback_badge(ix, iy, sz, &name, scale);
            }

            // Crisp white active pill / subtle background dot (exact RustyFiles ref_rfqs_1.png)
            if self.items[idx].running_hwnd.is_some() {
                let (dot_w, dot_h, dot_col) = if self.items[idx].is_foreground {
                    (14.0, 3.0, Rgba::from_u32(0xFFFFFFF0))
                } else {
                    (4.0, 3.0, Rgba::from_u32(0xFFFFFF99))
                };
                let dot_y = pill_b - 5.5;
                self.canvas.fill_rounded_rect(
                    cx - dot_w * 0.5,
                    dot_y,
                    cx + dot_w * 0.5,
                    dot_y + dot_h,
                    1.5,
                    dot_col,
                    scale,
                );
            }

            cursor_x += sz + ICON_GAP;
        }

        // Hover tooltip pill
        if let Some(hidx) = self.hovered_idx
            && let Some(rect) = self.last_item_rects.get(hidx).copied()
            && let Some(item) = self.items.get(hidx)
        {
            let label = item.name.clone();
            let tw = self.canvas.measure_text(&label, self.fonts.tooltip, scale);
            let tip_w = (tw + 20.0).clamp(48.0, 220.0);
            let tip_h = 24.0;
            let tip_x = (rect.cx - tip_w * 0.5).clamp(6.0, desired_w_dip - tip_w - 6.0);
            let tip_y = (rect.top - tip_h - 10.0).max(4.0);

            self.canvas.fill_rounded_rect(
                tip_x,
                tip_y,
                tip_x + tip_w,
                tip_y + tip_h,
                7.0,
                Rgba::from_u32(0x18181AEB),
                scale,
            );
            self.canvas.stroke_rounded_rect(
                tip_x,
                tip_y,
                tip_x + tip_w,
                tip_y + tip_h,
                7.0,
                1.0,
                Rgba::from_u32(0xFFFFFF22),
                scale,
            );
            self.canvas.draw_text(
                &label,
                self.fonts.tooltip,
                tip_x + 8.0,
                tip_y,
                tip_w - 16.0,
                tip_h,
                Rgba::from_u32(0xFFFFFFF0),
                true,
                true,
                scale,
            );
        }

        self.canvas.present_layered(self.hwnd, win_x, win_y);

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                win_x,
                win_y,
                phys_w,
                phys_h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    fn draw_builtin_omen_icon(&mut self, x: f32, y: f32, sz: f32, scale: f32) {
        let steps = ((sz * scale).round() as i32).clamp(24, 96);
        let cx = x + sz * 0.5;
        let cy = y + sz * 0.5;
        let half = sz * 0.44;
        for i in 0..steps {
            let t0 = i as f32 / steps as f32;
            let t1 = (i + 1) as f32 / steps as f32;
            let tm = (t0 + t1) * 0.5;
            let px0 = cx - half + t0 * half * 2.0;
            let px1 = cx - half + t1 * half * 2.0 + (0.6 / scale);
            let span = (1.0 - (tm * 2.0 - 1.0).abs()) * half;
            if span <= 0.3 {
                continue;
            }
            let r = (242.0 + tm * 13.0).min(255.0) as u8;
            let g = (18.0 + tm * 124.0).min(255.0) as u8;
            let b = (118.0 * (1.0 - tm)).max(6.0) as u8;
            self.canvas.fill_rect(
                px0,
                cy - span,
                px1,
                cy + span,
                Rgba { r, g, b, a: 255 },
                scale,
            );
        }
    }

    fn draw_fallback_badge(&mut self, x: f32, y: f32, sz: f32, name: &str, scale: f32) {
        let rad = (sz * 0.24).clamp(7.0, 15.0);
        self.canvas
            .fill_rounded_rect(x, y, x + sz, y + sz, rad, Rgba::from_u32(0x2C2C2CE6), scale);
        self.canvas.stroke_rounded_rect(
            x,
            y,
            x + sz,
            y + sz,
            rad,
            1.0,
            Rgba::from_u32(0xFFFFFF26),
            scale,
        );
        let ch: String = name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "A".into());
        self.canvas.draw_text(
            &ch,
            self.fonts.badge,
            x,
            y,
            sz,
            sz,
            Rgba::from_u32(0xFFFFFFF0),
            true,
            false,
            scale,
        );
    }

    fn hit_test_item(&self, lx: f32, ly: f32) -> Option<usize> {
        for r in &self.last_item_rects {
            if lx >= r.left - 3.0 && lx <= r.right + 3.0 && ly >= r.top - 4.0 && ly <= r.bottom + 6.0
            {
                return Some(r.idx);
            }
        }
        None
    }

    fn activate_item(&mut self, idx: usize, force_new: bool) {
        let Some(item) = self.items.get_mut(idx) else {
            return;
        };
        let path = item.path.clone();
        let args = item.args.clone();
        let running = item.running_hwnd;
        let is_fg = item.is_foreground;

        if path == "lightpie://app" {
            item.bounce_t = 0.75;
            self.start_anim();
            let msg = if force_new {
                self.open_monitor_msg
            } else {
                self.open_settings_msg
            };
            unsafe {
                let _ = PostMessageW(Some(self.bar_hwnd), msg, WPARAM(0), LPARAM(0));
            }
            return;
        }
        if path == "lightpie://files" {
            item.bounce_t = 0.75;
            self.start_anim();
            if force_new {
                actions::open_shell_target("explorer.exe");
            } else {
                unsafe {
                    let _ = PostMessageW(
                        Some(self.bar_hwnd),
                        self.open_files_msg,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            return;
        }
        if path == "lightpie://monitor" {
            item.bounce_t = 0.75;
            self.start_anim();
            unsafe {
                let _ = PostMessageW(
                    Some(self.bar_hwnd),
                    self.open_monitor_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            return;
        }
        if path == "lightpie://settings" {
            item.bounce_t = 0.75;
            self.start_anim();
            unsafe {
                let _ = PostMessageW(
                    Some(self.bar_hwnd),
                    self.open_settings_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            return;
        }

        if !force_new
            && let Some(h) = running
            && unsafe { IsWindow(Some(h)).as_bool() }
        {
            unsafe {
                if is_fg && !IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_MINIMIZE);
                } else {
                    if IsIconic(h).as_bool() {
                        let _ = ShowWindow(h, SW_RESTORE);
                    }
                    let _ = BringWindowToTop(h);
                    let _ = SetForegroundWindow(h);
                }
            }
            item.bounce_t = 0.55;
            self.start_anim();
            return;
        }

        item.bounce_t = 1.0;
        self.start_anim();
        if path.starts_with("shell:") {
            actions::open_shell_target_with_args("explorer.exe", &path);
        } else if args.is_empty() {
            actions::open_shell_target(&path);
        } else {
            actions::open_shell_target_with_args(&path, &args);
        }
    }

    fn close_item_window(&mut self, idx: usize) {
        if let Some(item) = self.items.get(idx)
            && let Some(h) = item.running_hwnd
            && unsafe { IsWindow(Some(h)).as_bool() }
        {
            unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe extern "system" fn dock_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut DockWinState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),

        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                unsafe {
                    SetCursor(Some(if state.hovered_idx.is_some() {
                        state.cursor_hand
                    } else {
                        state.cursor_arrow
                    }));
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_MOUSEMOVE => {
            if !state.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                state.tracking_mouse = true;
            }
            let (px, py) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            state.mouse_lx = px as f32 / scale;
            state.mouse_ly = py as f32 / scale;
            state.mouse_inside = true;
            state.hovered_idx = state.hit_test_item(state.mouse_lx, state.mouse_ly);
            state.start_anim();
            LRESULT(0)
        }

        WM_MOUSELEAVE => {
            state.tracking_mouse = false;
            state.mouse_inside = false;
            state.hovered_idx = None;
            state.start_anim();
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            let (px, py) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            if let Some(idx) = state.hit_test_item(px as f32 / scale, py as f32 / scale) {
                state.activate_item(idx, false);
            }
            LRESULT(0)
        }

        WM_MBUTTONUP => {
            let (px, py) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            if let Some(idx) = state.hit_test_item(px as f32 / scale, py as f32 / scale) {
                state.activate_item(idx, true);
            }
            LRESULT(0)
        }

        WM_RBUTTONUP => {
            let (px, py) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            let lx = px as f32 / scale;
            let ly = py as f32 / scale;
            if let Some(idx) = state.hit_test_item(lx, ly) {
                if state.items.get(idx).map(|i| i.path.as_str()) == Some("lightpie://app") {
                    unsafe {
                        let _ = PostMessageW(Some(state.bar_hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                } else if state.items.get(idx).and_then(|i| i.running_hwnd).is_some() {
                    state.close_item_window(idx);
                } else {
                    unsafe {
                        let _ = PostMessageW(
                            Some(state.bar_hwnd),
                            state.open_settings_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            } else if lx >= state.last_pill_l
                && lx <= state.last_pill_r
                && ly >= state.last_pill_t
                && ly <= state.last_pill_b
            {
                unsafe {
                    let _ = PostMessageW(
                        Some(state.bar_hwnd),
                        state.open_settings_msg,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            LRESULT(0)
        }

        WM_TIMER => {
            if wparam.0 == TIMER_DOCK_ANIM {
                state.step_animation();
            }
            LRESULT(0)
        }

        WM_DESTROY => unsafe {
            state.stop_anim();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            LRESULT(0)
        },

        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn unpack_xy(lp: LPARAM) -> (i32, i32) {
    let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

fn pin_key(pin: &DockPin) -> String {
    format!("pin:{}", pin.path.to_lowercase())
}

fn exe_file_lower(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase()
}

fn pin_matches_running(pin: &DockPin, app: &RunningApp) -> bool {
    if pin.path.starts_with("lightpie://") {
        return false;
    }
    let pin_exe = exe_file_lower(&pin.path);
    if !pin_exe.is_empty() && !app.exe_lower.is_empty() && pin_exe == app.exe_lower {
        return true;
    }
    if pin.path.starts_with("shell:") {
        let name_lo = pin.name.to_lowercase();
        if !name_lo.is_empty() && app.title.to_lowercase().contains(&name_lo) {
            return true;
        }
        if name_lo.contains("omen")
            && (app.exe_lower.contains("omen") || app.title.to_lowercase().contains("omen"))
        {
            return true;
        }
    }
    false
}

fn friendly_app_name(exe_path: &str, title: &str) -> String {
    let stem = Path::new(exe_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    if stem.eq_ignore_ascii_case("ApplicationFrameHost") || stem.is_empty() {
        let clean = title.trim();
        if clean.chars().count() > 24 {
            clean.chars().take(24).collect()
        } else {
            clean.to_string()
        }
    } else {
        let mut chars = stem.chars();
        match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => title.to_string(),
        }
    }
}

struct EnumCtx {
    fg: HWND,
    apps: Vec<RunningApp>,
}

fn enumerate_running_apps() -> Vec<RunningApp> {
    let mut ctx = EnumCtx {
        fg: unsafe { GetForegroundWindow() },
        apps: Vec::with_capacity(24),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_window_cb),
            LPARAM(&mut ctx as *mut EnumCtx as isize),
        );
    }
    ctx.apps
}

unsafe extern "system" fn enum_window_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx) };
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 && (ex & WS_EX_APPWINDOW.0) == 0 {
            return BOOL(1);
        }
        if GetWindow(hwnd, GW_OWNER).map(|o| !o.0.is_null()).unwrap_or(false)
            && (ex & WS_EX_APPWINDOW.0) == 0
        {
            return BOOL(1);
        }

        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }

        let mut cls_buf = [0u16; 64];
        let clen = GetClassNameW(hwnd, &mut cls_buf);
        if clen > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..clen as usize]);
            if matches!(
                cls.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
                    | "LightPieStatusBarClass"
                    | "LightPieDockClass"
                    | "LightPieDockBackdropClass"
                    | "LightPieLeftIslandClass"
                    | "LightPieLauncherClass"
                    | "LightPieFilesClass"
                    | "LightPieMonitorWidgetClass"
                    | "LightPieSettingsClass"
                    | "LightPieSystemMonitorClass"
            ) {
                return BOOL(1);
            }
        }

        let mut title_buf = [0u16; 160];
        let tlen = GetWindowTextW(hwnd, &mut title_buf);
        if tlen <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&title_buf[..tlen as usize])
            .trim()
            .to_string();
        if title.is_empty() {
            return BOOL(1);
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return BOOL(1);
        }

        let exe_path = query_exe_path(pid).unwrap_or_default();
        let exe_lower = exe_file_lower(&exe_path);

        ctx.apps.push(RunningApp {
            hwnd,
            title,
            exe_path,
            exe_lower,
            is_foreground: hwnd == ctx.fg,
        });
    }
    BOOL(1)
}

fn query_exe_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(h);
        if ok && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

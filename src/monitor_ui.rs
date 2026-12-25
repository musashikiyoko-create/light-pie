use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, DeleteObject, EndPaint, FW_LIGHT, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, HFONT,
    HGDIOBJ, InvalidateRect, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK,
    VK_DELETE, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GWLP_USERDATA, GetCursorPos, GetWindowLongPtrW, GetWindowRect, HCURSOR, HTCAPTION, HTCLIENT,
    HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW, MA_NOACTIVATE, PostMessageW,
    RegisterClassExW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WM_CHAR, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP,
    WM_SETCURSOR, WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::appbar::{apply_acrylic, primary_dpi, primary_monitor_rect};
use crate::canvas::{Canvas, make_font};
use crate::config::{MonitorConfig, Rgba};
use crate::privileges::is_process_elevated;
use crate::sysmon::{self, HardwareSnapshot, ProcessEntry};

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const WIDGET_CLASS: PCWSTR = w!("LightPieMonitorWidgetClass");
pub const SYSMON_CLASS: PCWSTR = w!("LightPieSystemMonitorClass");

// Exact Argus desktop monitor strip dimensions (ref_argus_scr_0.png)
const WIDGET_W: f32 = 286.0;
const WIDGET_H: f32 = 46.0;

// Exact Argus main monitor window dimensions (ref_argus_0.png)
const MON_W: f32 = 900.0;
const MON_H: f32 = 600.0;
const MON_TITLE_H: f32 = 38.0;
const MON_STRIP_H: f32 = 72.0;
const MON_HDR_H: f32 = 36.0;
const MON_STATUS_H: f32 = 28.0;
const ROW_H: f32 = 27.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Memory,
    Cpu,
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MonHit {
    Close,
    OpenSettings,
    Sort(SortBy),
    ClearSearch,
    Row(u32),
    EndSelected,
}

#[derive(Clone, Copy)]
struct HitBox {
    id: MonHit,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

impl HitBox {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }
}

pub fn register_monitor_classes() {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };

    let wc_widget = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(widget_wndproc),
        hInstance: hinst.into(),
        hCursor: cursor,
        lpszClassName: WIDGET_CLASS,
        ..Default::default()
    };
    let wc_mon = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(sysmon_wndproc),
        hInstance: hinst.into(),
        hCursor: cursor,
        lpszClassName: SYSMON_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc_widget);
        RegisterClassExW(&wc_mon);
    }
}

// ---------------------------------------------------------------------------
// 1. Argus-Style Desktop Monitor Strip (3 slim vertical gauges: CPU | Memory | GPU)
// ---------------------------------------------------------------------------

struct WidgetFonts {
    label: HFONT,
    value: HFONT,
}

impl WidgetFonts {
    fn create(dpi: u32) -> Self {
        let s = dpi.max(96) as f32 / 96.0;
        Self {
            label: make_font("Segoe UI Variable Text", 10.0, s, FW_NORMAL.0 as i32),
            value: make_font("Segoe UI Variable Text Semibold", 13.0, s, FW_SEMIBOLD.0 as i32),
        }
    }
}

impl Drop for WidgetFonts {
    fn drop(&mut self) {
        unsafe {
            for f in [self.label, self.value] {
                if !f.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
        }
    }
}

struct WidgetState {
    bar_hwnd: HWND,
    open_monitor_msg: u32,
    open_settings_msg: u32,
    pos_saved_msg: u32,
    dpi: u32,
    canvas: Canvas,
    fonts: WidgetFonts,
    snap: HardwareSnapshot,
    hovered: bool,
    tracking: bool,
    mouse_down: bool,
    dragging: bool,
    drag_start_pt: POINT,
    drag_start_rc: RECT,
    cursor_hand: HCURSOR,
}

pub struct MonitorWidget {
    hwnd: Option<HWND>,
    fullscreen_hidden: bool,
}

impl MonitorWidget {
    pub fn new() -> Self {
        Self {
            hwnd: None,
            fullscreen_hidden: false,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.hwnd.is_some() && !self.fullscreen_hidden
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        bar_hwnd: HWND,
        open_monitor_msg: u32,
        open_settings_msg: u32,
        pos_saved_msg: u32,
        cfg: &MonitorConfig,
        bar_height_dip: u32,
        snap: &HardwareSnapshot,
        fullscreen_hidden: bool,
    ) {
        self.fullscreen_hidden = fullscreen_hidden;
        if !cfg.show_widget {
            self.destroy();
            return;
        }
        if self.hwnd.is_none() {
            self.hwnd = create_widget_window(
                bar_hwnd,
                open_monitor_msg,
                open_settings_msg,
                pos_saved_msg,
                cfg,
                bar_height_dip,
                snap,
                fullscreen_hidden,
            );
        } else if let Some(h) = self.hwnd {
            unsafe {
                let _ = ShowWindow(h, if fullscreen_hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
            if !fullscreen_hidden {
                self.update(snap);
            }
        }
    }

    pub fn set_fullscreen_hidden(&mut self, hidden: bool) {
        self.fullscreen_hidden = hidden;
        if let Some(h) = self.hwnd {
            unsafe {
                let _ = ShowWindow(h, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
        }
    }

    pub fn update(&self, snap: &HardwareSnapshot) {
        let Some(h) = self.hwnd else { return };
        if self.fullscreen_hidden {
            return;
        }
        let ptr = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *mut WidgetState;
        if ptr.is_null() {
            return;
        }
        let st = unsafe { &mut *ptr };
        st.snap = snap.clone();
        st.render();
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }

    pub fn destroy(&mut self) {
        if let Some(h) = self.hwnd.take() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
    }
}

impl Drop for MonitorWidget {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[allow(clippy::too_many_arguments)]
fn create_widget_window(
    bar_hwnd: HWND,
    open_monitor_msg: u32,
    open_settings_msg: u32,
    pos_saved_msg: u32,
    cfg: &MonitorConfig,
    bar_height_dip: u32,
    snap: &HardwareSnapshot,
    fullscreen_hidden: bool,
) -> Option<HWND> {
    let dpi = primary_dpi().max(96);
    let scale = dpi as f32 / 96.0;
    let phys_w = (WIDGET_W * scale).round() as i32;
    let phys_h = (WIDGET_H * scale).round() as i32;
    let mon = primary_monitor_rect();

    let (x, y) = if cfg.widget_x >= 0 && cfg.widget_y >= 0 {
        let cx = cfg
            .widget_x
            .clamp(mon.left, (mon.right - phys_w).max(mon.left));
        let cy = cfg
            .widget_y
            .clamp(mon.top, (mon.bottom - phys_h).max(mon.top));
        (cx, cy)
    } else {
        let def_x = mon.right - phys_w - (14.0 * scale).round() as i32;
        let def_y = mon.top + ((bar_height_dip as f32 + 12.0) * scale).round() as i32;
        (def_x, def_y)
    };

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            WIDGET_CLASS,
            w!("Light Pie Monitor Widget"),
            WS_POPUP,
            x,
            y,
            phys_w,
            phys_h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .ok()?
    };

    apply_window_chrome(hwnd, true, 0xCC1B_1B1E);

    let Ok(mut canvas) = Canvas::new(260, 48) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return None;
    };
    if canvas.ensure_size(phys_w, phys_h).is_err() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return None;
    }

    let cursor_hand = unsafe { LoadCursorW(None, IDC_HAND).unwrap_or_default() };
    let mut state = WidgetState {
        bar_hwnd,
        open_monitor_msg,
        open_settings_msg,
        pos_saved_msg,
        dpi,
        canvas,
        fonts: WidgetFonts::create(dpi),
        snap: snap.clone(),
        hovered: false,
        tracking: false,
        mouse_down: false,
        dragging: false,
        drag_start_pt: POINT::default(),
        drag_start_rc: RECT::default(),
        cursor_hand,
    };
    state.render();

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(state)) as isize);
        if !fullscreen_hidden {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                phys_w,
                phys_h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
    Some(hwnd)
}

impl WidgetState {
    fn render(&mut self) {
        let scale = self.dpi.max(96) as f32 / 96.0;
        self.canvas.clear(0x0000_0000);

        if self.hovered {
            self.canvas.fill_rect(
                0.0,
                0.0,
                WIDGET_W,
                WIDGET_H,
                Rgba::from_u32(0xFFFFFF0A),
                scale,
            );
        }

        // Exact Argus desktop monitor strip colors (ref_argus_scr_0.png)
        let label_col = Rgba::from_u32(0x9A9AA2FF);
        let val_col = Rgba::from_u32(0xF2F2F5FF);
        let divider = Rgba::from_u32(0xFFFFFF12);
        let track = Rgba::from_u32(0xFFFFFF1C);

        let col_cpu = Rgba::from_u32(0x4DA6FFFF);
        let col_mem = Rgba::from_u32(0xE5A032FF);
        let col_gpu = Rgba::from_u32(0xE06C88FF);

        let col_w = WIDGET_W / 3.0;
        self.canvas
            .fill_rect(col_w, 9.0, col_w + 1.0, WIDGET_H - 9.0, divider, scale);
        self.canvas.fill_rect(
            col_w * 2.0,
            9.0,
            col_w * 2.0 + 1.0,
            WIDGET_H - 9.0,
            divider,
            scale,
        );

        let cpu_txt = format!("{:.0}%", self.snap.cpu_pct);
        self.draw_gauge_col(
            0.0,
            col_w,
            "CPU",
            &cpu_txt,
            self.snap.cpu_pct,
            col_cpu,
            track,
            label_col,
            val_col,
            scale,
        );

        let mem_txt = format!("{:.0}%", self.snap.ram_pct);
        self.draw_gauge_col(
            col_w,
            col_w,
            "Memory",
            &mem_txt,
            self.snap.ram_pct,
            col_mem,
            track,
            label_col,
            val_col,
            scale,
        );

        let (g_lbl, g_txt, g_pct) = if self.snap.gpu_available {
            ("GPU", format!("{:.0}%", self.snap.gpu_pct), self.snap.gpu_pct)
        } else {
            (
                "Used",
                format!("{:.1}G", self.snap.ram_used_gb),
                self.snap.ram_pct,
            )
        };
        self.draw_gauge_col(
            col_w * 2.0,
            col_w,
            g_lbl,
            &g_txt,
            g_pct,
            col_gpu,
            track,
            label_col,
            val_col,
            scale,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_gauge_col(
        &mut self,
        x0: f32,
        w: f32,
        label: &str,
        value: &str,
        pct: f32,
        fill_col: Rgba,
        track_col: Rgba,
        label_col: Rgba,
        val_col: Rgba,
        scale: f32,
    ) {
        let bar_x = x0 + 14.0;
        let bar_t = 9.0;
        let bar_h = WIDGET_H - 18.0;
        let bar_w = 3.5;

        // Vertical gauge track
        self.canvas.fill_rounded_rect(
            bar_x,
            bar_t,
            bar_x + bar_w,
            bar_t + bar_h,
            1.75,
            track_col,
            scale,
        );
        // Bottom-up filled level
        let fill_h = (bar_h * (pct / 100.0).clamp(0.14, 1.0)).max(5.0);
        self.canvas.fill_rounded_rect(
            bar_x,
            bar_t + bar_h - fill_h,
            bar_x + bar_w,
            bar_t + bar_h,
            1.75,
            fill_col,
            scale,
        );

        let tx = bar_x + 11.0;
        let tw = w - 28.0;
        self.canvas.draw_text(
            label,
            self.fonts.label,
            tx,
            7.0,
            tw,
            14.0,
            label_col,
            false,
            false,
            scale,
        );
        self.canvas.draw_text(
            value,
            self.fonts.value,
            tx,
            21.0,
            tw,
            18.0,
            val_col,
            false,
            false,
            scale,
        );
    }
}

unsafe extern "system" fn widget_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WidgetState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),

        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.0.is_null() {
                state.canvas.blit_to(hdc);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        },

        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                unsafe {
                    SetCursor(Some(state.cursor_hand));
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            let mut rc = RECT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
                let _ = GetWindowRect(hwnd, &mut rc);
                SetCapture(hwnd);
            }
            state.mouse_down = true;
            state.dragging = false;
            state.drag_start_pt = pt;
            state.drag_start_rc = rc;
            LRESULT(0)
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
            if state.mouse_down {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                }
                let dx = pt.x - state.drag_start_pt.x;
                let dy = pt.y - state.drag_start_pt.y;
                if state.dragging || dx.abs() > 4 || dy.abs() > 4 {
                    state.dragging = true;
                    let nx = state.drag_start_rc.left + dx;
                    let ny = state.drag_start_rc.top + dy;
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            nx,
                            ny,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
            } else if !state.hovered {
                state.hovered = true;
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            if state.mouse_down {
                state.mouse_down = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
                if state.dragging {
                    state.dragging = false;
                    let mut rc = RECT::default();
                    unsafe {
                        if GetWindowRect(hwnd, &mut rc).is_ok() {
                            let _ = PostMessageW(
                                Some(state.bar_hwnd),
                                state.pos_saved_msg,
                                WPARAM(rc.left.max(0) as usize),
                                LPARAM(rc.top.max(0) as isize),
                            );
                        }
                    }
                } else {
                    unsafe {
                        let _ = PostMessageW(
                            Some(state.bar_hwnd),
                            state.open_monitor_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
            LRESULT(0)
        }

        WM_RBUTTONUP => {
            unsafe {
                let _ = PostMessageW(
                    Some(state.bar_hwnd),
                    state.open_settings_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            LRESULT(0)
        }

        WM_MOUSELEAVE => {
            state.tracking = false;
            if state.hovered {
                state.hovered = false;
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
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
// 2. Argus-Style System Monitor Window (Ctrl+Shift+Esc / --monitor)
// ---------------------------------------------------------------------------

struct MonFonts {
    title: HFONT,
    metric_num: HFONT,
    ui_reg: HFONT,
    ui_med: HFONT,
    ui_sm: HFONT,
    ui_xs: HFONT,
    icon_sm: HFONT,
}

impl MonFonts {
    fn create(dpi: u32) -> Self {
        let s = dpi.max(96) as f32 / 96.0;
        Self {
            title: make_font("Segoe UI Variable Text", 12.5, s, FW_MEDIUM.0 as i32),
            metric_num: make_font("Segoe UI Variable Display", 22.0, s, FW_LIGHT.0 as i32),
            ui_reg: make_font("Segoe UI Variable Text", 12.0, s, FW_NORMAL.0 as i32),
            ui_med: make_font("Segoe UI Variable Text", 12.0, s, FW_MEDIUM.0 as i32),
            ui_sm: make_font("Segoe UI Variable Text", 11.0, s, FW_NORMAL.0 as i32),
            ui_xs: make_font("Segoe UI Variable Text", 10.5, s, FW_NORMAL.0 as i32),
            icon_sm: make_font("Segoe Fluent Icons", 12.0, s, FW_NORMAL.0 as i32),
        }
    }
}

impl Drop for MonFonts {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.title,
                self.metric_num,
                self.ui_reg,
                self.ui_med,
                self.ui_sm,
                self.ui_xs,
                self.icon_sm,
            ] {
                if !f.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
        }
    }
}

struct SysMonState {
    bar_hwnd: HWND,
    closed_msg: u32,
    open_settings_msg: u32,
    refresh_procs_msg: u32,
    dpi: u32,
    is_elevated: bool,
    canvas: Canvas,
    fonts: MonFonts,
    snap: HardwareSnapshot,
    processes: Vec<ProcessEntry>,
    sort_by: SortBy,
    search: String,
    scroll_row: usize,
    selected_pid: Option<u32>,
    hovered: Option<MonHit>,
    tracking: bool,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    hitboxes: Vec<HitBox>,
}

#[allow(clippy::too_many_arguments)]
pub fn open_or_focus_system_monitor(
    existing: &mut Option<HWND>,
    bar_hwnd: HWND,
    closed_msg: u32,
    open_settings_msg: u32,
    refresh_procs_msg: u32,
    snap: &HardwareSnapshot,
    processes: Vec<ProcessEntry>,
) {
    if let Some(h) = *existing {
        bring_to_front(h);
        update_system_monitor(*existing, snap, processes);
        return;
    }

    let dpi = primary_dpi().max(96);
    let scale = dpi as f32 / 96.0;
    let phys_w = (MON_W * scale).round() as i32;
    let phys_h = (MON_H * scale).round() as i32;
    let mon = primary_monitor_rect();
    let x = mon.left + ((mon.right - mon.left) - phys_w) / 2;
    let y = mon.top + ((mon.bottom - mon.top) - phys_h) / 2;

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            SYSMON_CLASS,
            w!("Light Pie System Monitor"),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            phys_w,
            phys_h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }) else {
        return;
    };

    // Matte dark charcoal matching Argus (ref_argus_0.png)
    apply_window_chrome(hwnd, false, 0);

    let Ok(mut canvas) = Canvas::new(640, 64) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    };
    if canvas.ensure_size(phys_w, phys_h).is_err() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    }

    let cursor_arrow = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let cursor_hand = unsafe { LoadCursorW(None, IDC_HAND).unwrap_or_default() };

    let mut state = SysMonState {
        bar_hwnd,
        closed_msg,
        open_settings_msg,
        refresh_procs_msg,
        dpi,
        is_elevated: is_process_elevated(),
        canvas,
        fonts: MonFonts::create(dpi),
        snap: snap.clone(),
        processes,
        sort_by: SortBy::Memory,
        search: String::new(),
        scroll_row: 0,
        selected_pid: None,
        hovered: None,
        tracking: false,
        cursor_arrow,
        cursor_hand,
        hitboxes: Vec::with_capacity(64),
    };
    state.render();

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(state)) as isize);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    bring_to_front(hwnd);
    *existing = Some(hwnd);
}

fn bring_to_front(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn update_system_monitor(
    hwnd_opt: Option<HWND>,
    snap: &HardwareSnapshot,
    processes: Vec<ProcessEntry>,
) {
    let Some(hwnd) = hwnd_opt else { return };
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SysMonState;
    if ptr.is_null() {
        return;
    }
    let st = unsafe { &mut *ptr };
    st.snap = snap.clone();
    st.processes = processes;
    st.render();
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

impl SysMonState {
    fn hit_test(&self, lx: f32, ly: f32) -> Option<MonHit> {
        self.hitboxes
            .iter()
            .rev()
            .find(|h| h.contains(lx, ly))
            .map(|h| h.id)
    }

    fn filtered_sorted(&self) -> Vec<ProcessEntry> {
        let needle = self.search.trim().to_lowercase();
        let mut list: Vec<ProcessEntry> = self
            .processes
            .iter()
            .filter(|p| {
                needle.is_empty()
                    || p.name.to_lowercase().contains(&needle)
                    || p.pid.to_string().contains(&needle)
            })
            .cloned()
            .collect();

        match self.sort_by {
            SortBy::Memory => list.sort_by(|a, b| {
                b.mem_mb
                    .partial_cmp(&a.mem_mb)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            SortBy::Cpu => list.sort_by(|a, b| {
                b.cpu_pct
                    .partial_cmp(&a.cpu_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        b.mem_mb
                            .partial_cmp(&a.mem_mb)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
            }),
            SortBy::Name => {
                list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            }
        }
        list
    }

    fn render(&mut self) {
        let scale = self.dpi.max(96) as f32 / 96.0;
        self.hitboxes.clear();

        // Exact Argus neutral matte charcoal palette (ref_argus_0.png)
        let bg_main = Rgba::from_u32(0x18181AFF);
        let bg_bar = Rgba::from_u32(0x1E1E21FF);
        let bg_input = Rgba::from_u32(0x252529FF);
        let bg_hover = Rgba::from_u32(0xFFFFFF0D);
        let bg_sel = Rgba::from_u32(0xFFFFFF16);
        let line = Rgba::from_u32(0x2B2B2FFF);
        let text = Rgba::from_u32(0xECECEFFF);
        let muted = Rgba::from_u32(0x8E8E95FF);
        let dim = Rgba::from_u32(0x64646BFF);

        let col_cpu = Rgba::from_u32(0x4DA6FFFF);
        let col_mem = Rgba::from_u32(0x8F8CF8FF);
        let col_gpu = Rgba::from_u32(0x48B884FF);

        self.canvas.clear(bg_main.premul_bgra());

        // --- Titlebar (38px, exact Argus layout: plain title left, centered search, controls right) ---
        self.canvas
            .fill_rect(0.0, 0.0, MON_W, MON_TITLE_H, bg_bar, scale);
        self.canvas
            .fill_rect(0.0, MON_TITLE_H, MON_W, MON_TITLE_H + 1.0, line, scale);

        self.canvas.draw_text(
            "Light Pie",
            self.fonts.title,
            14.0,
            0.0,
            120.0,
            MON_TITLE_H,
            text,
            false,
            false,
            scale,
        );

        // Centered search input (exact Argus ref_argus_0.png)
        let sw = 320.0;
        let sx = (MON_W - sw) * 0.5;
        let st = 6.0;
        let sh = MON_TITLE_H - 12.0;
        self.canvas
            .fill_rounded_rect(sx, st, sx + sw, st + sh, 5.0, bg_input, scale);
        self.canvas
            .stroke_rounded_rect(sx, st, sx + sw, st + sh, 5.0, 1.0, line, scale);
        self.canvas.draw_text(
            "\u{E721}",
            self.fonts.icon_sm,
            sx + 8.0,
            st,
            16.0,
            sh,
            dim,
            true,
            false,
            scale,
        );
        if self.search.is_empty() {
            self.canvas.draw_text(
                "Search name or PID",
                self.fonts.ui_sm,
                sx + 28.0,
                st,
                sw - 40.0,
                sh,
                dim,
                false,
                true,
                scale,
            );
        } else {
            self.canvas.draw_text(
                &self.search,
                self.fonts.ui_sm,
                sx + 28.0,
                st,
                sw - 54.0,
                sh,
                text,
                false,
                true,
                scale,
            );
            let cx = sx + sw - 24.0;
            self.canvas.draw_text(
                "\u{E711}",
                self.fonts.icon_sm,
                cx,
                st,
                20.0,
                sh,
                if self.hovered == Some(MonHit::ClearSearch) {
                    text
                } else {
                    muted
                },
                true,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: MonHit::ClearSearch,
                l: cx,
                t: st,
                r: sx + sw - 2.0,
                b: st + sh,
            });
        }

        // Right titlebar controls (Settings + Close)
        let close_l = MON_W - 40.0;
        if self.hovered == Some(MonHit::Close) {
            self.canvas.fill_rect(
                close_l,
                0.0,
                MON_W,
                MON_TITLE_H,
                Rgba::from_u32(0xC42B1CFF),
                scale,
            );
        }
        self.canvas.draw_text(
            "\u{E711}",
            self.fonts.icon_sm,
            close_l,
            0.0,
            40.0,
            MON_TITLE_H,
            text,
            true,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: MonHit::Close,
            l: close_l,
            t: 0.0,
            r: MON_W,
            b: MON_TITLE_H,
        });

        let set_l = close_l - 38.0;
        if self.hovered == Some(MonHit::OpenSettings) {
            self.canvas
                .fill_rect(set_l, 0.0, close_l, MON_TITLE_H, bg_hover, scale);
        }
        self.canvas.draw_text(
            "\u{E713}",
            self.fonts.icon_sm,
            set_l,
            0.0,
            38.0,
            MON_TITLE_H,
            muted,
            true,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: MonHit::OpenSettings,
            l: set_l,
            t: 0.0,
            r: close_l,
            b: MON_TITLE_H,
        });

        // --- Flat Top Metric Strip (ONE seamless horizontal strip, NO SaaS bento cards) ---
        let strip_y = MON_TITLE_H + 1.0;
        let strip_b = strip_y + MON_STRIP_H;
        self.canvas
            .fill_rect(0.0, strip_y, MON_W, strip_b, Rgba::from_u32(0x1B1B1EFF), scale);
        self.canvas
            .fill_rect(0.0, strip_b, MON_W, strip_b + 1.0, line, scale);

        let col_w = MON_W / 3.0;
        self.canvas
            .fill_rect(col_w, strip_y, col_w + 1.0, strip_b, line, scale);
        self.canvas
            .fill_rect(col_w * 2.0, strip_y, col_w * 2.0 + 1.0, strip_b, line, scale);

        self.draw_metric_lane(
            0.0,
            strip_y,
            col_w,
            MON_STRIP_H,
            "CPU",
            "100%",
            &format!("{:.0}%", self.snap.cpu_pct),
            "",
            &self.snap.cpu_hist.clone(),
            col_cpu,
            text,
            muted,
            dim,
            scale,
        );

        self.draw_metric_lane(
            col_w,
            strip_y,
            col_w,
            MON_STRIP_H,
            "Memory",
            &format!("{:.1} GB", self.snap.ram_total_gb),
            &format!("{:.1} / {:.1} GB", self.snap.ram_used_gb, self.snap.ram_total_gb),
            &format!("{:.0}%", self.snap.ram_pct),
            &self.snap.ram_hist.clone(),
            col_mem,
            text,
            muted,
            dim,
            scale,
        );

        let (g_lbl, g_cap, g_val, g_sub) = if self.snap.gpu_available {
            let sub = if self.snap.gpu_watts > 0.5 {
                format!(
                    "{} °C  {:.0} W  {:.1}/{:.0} GB",
                    self.snap.gpu_temp_c,
                    self.snap.gpu_watts,
                    self.snap.gpu_vram_used_gb,
                    self.snap.gpu_vram_total_gb
                )
            } else {
                format!(
                    "{} °C  {:.1}/{:.0} GB",
                    self.snap.gpu_temp_c,
                    self.snap.gpu_vram_used_gb,
                    self.snap.gpu_vram_total_gb
                )
            };
            (
                self.snap.gpu_name.clone(),
                "100%".to_string(),
                format!("{:.0}%", self.snap.gpu_pct),
                sub,
            )
        } else {
            ("GPU".into(), String::new(), "--".into(), String::new())
        };
        self.draw_metric_lane(
            col_w * 2.0,
            strip_y,
            col_w,
            MON_STRIP_H,
            &g_lbl,
            &g_cap,
            &g_val,
            &g_sub,
            &self.snap.gpu_hist.clone(),
            col_gpu,
            text,
            muted,
            dim,
            scale,
        );

        // --- Full-Bleed Process Table Header (Argus column totals above headers) ---
        let hdr_y = strip_b + 1.0;
        let hdr_b = hdr_y + MON_HDR_H;
        self.canvas
            .fill_rect(0.0, hdr_y, MON_W, hdr_b, Rgba::from_u32(0x1C1C1FFF), scale);
        self.canvas
            .fill_rect(0.0, hdr_b, MON_W, hdr_b + 1.0, line, scale);

        let col_name = 16.0;
        let col_pid = 520.0;
        let col_cpu_x = 610.0;
        let col_mem_x = 730.0;

        let proc_cnt_txt = format!("{} processes", self.processes.len());
        self.draw_col_header(
            col_name,
            hdr_y,
            240.0,
            &proc_cnt_txt,
            if self.sort_by == SortBy::Name {
                "Name v"
            } else {
                "Name"
            },
            SortBy::Name,
            text,
            muted,
            bg_hover,
            scale,
        );
        self.canvas.draw_text(
            "PID",
            self.fonts.ui_xs,
            col_pid,
            hdr_y + 18.0,
            70.0,
            16.0,
            muted,
            false,
            false,
            scale,
        );
        self.draw_col_header(
            col_cpu_x,
            hdr_y,
            110.0,
            &format!("{:.0}%", self.snap.cpu_pct),
            if self.sort_by == SortBy::Cpu {
                "CPU v"
            } else {
                "CPU"
            },
            SortBy::Cpu,
            text,
            muted,
            bg_hover,
            scale,
        );
        self.draw_col_header(
            col_mem_x,
            hdr_y,
            150.0,
            &format!("{:.0}%", self.snap.ram_pct),
            if self.sort_by == SortBy::Memory {
                "Memory v"
            } else {
                "Memory"
            },
            SortBy::Memory,
            text,
            muted,
            bg_hover,
            scale,
        );

        // --- Full-Bleed Dense Process Rows with Argus Warm Heatmap Shading ---
        let rows_top = hdr_b + 1.0;
        let status_y = MON_H - MON_STATUS_H;
        let visible_rows = (((status_y - rows_top) / ROW_H).floor() as usize).max(1);
        let list = self.filtered_sorted();
        let max_scroll = list.len().saturating_sub(visible_rows);
        if self.scroll_row > max_scroll {
            self.scroll_row = max_scroll;
        }

        for (i, proc) in list
            .iter()
            .skip(self.scroll_row)
            .take(visible_rows)
            .enumerate()
        {
            let ry = rows_top + i as f32 * ROW_H;
            let hit = MonHit::Row(proc.pid);
            let is_sel = self.selected_pid == Some(proc.pid);
            let is_hov = self.hovered == Some(hit);

            if is_sel {
                self.canvas
                    .fill_rect(0.0, ry, MON_W - 8.0, ry + ROW_H, bg_sel, scale);
            } else if is_hov {
                self.canvas
                    .fill_rect(0.0, ry, MON_W - 8.0, ry + ROW_H, bg_hover, scale);
            }

            // Argus warm ochre heatmap cell fills for active CPU and high Memory rows
            if let Some(heat) = cpu_heatmap_color(proc.cpu_pct) {
                self.canvas
                    .fill_rect(col_cpu_x - 6.0, ry + 1.0, col_mem_x - 8.0, ry + ROW_H - 1.0, heat, scale);
            }
            if let Some(heat) = mem_heatmap_color(proc.mem_mb) {
                self.canvas
                    .fill_rect(col_mem_x - 6.0, ry + 1.0, MON_W - 14.0, ry + ROW_H - 1.0, heat, scale);
            }

            self.canvas.draw_text(
                &proc.name,
                self.fonts.ui_reg,
                col_name,
                ry,
                col_pid - col_name - 16.0,
                ROW_H,
                text,
                false,
                true,
                scale,
            );
            self.canvas.draw_text(
                &proc.pid.to_string(),
                self.fonts.ui_sm,
                col_pid,
                ry,
                80.0,
                ROW_H,
                dim,
                false,
                false,
                scale,
            );
            self.canvas.draw_text(
                &format!("{:.1}%", proc.cpu_pct),
                self.fonts.ui_reg,
                col_cpu_x,
                ry,
                96.0,
                ROW_H,
                if proc.cpu_pct >= 0.5 { text } else { muted },
                false,
                false,
                scale,
            );

            let mem_txt = if proc.mem_mb >= 1024.0 {
                format!("{:.2} GB", proc.mem_mb / 1024.0)
            } else {
                format!("{:.1} MB", proc.mem_mb)
            };
            self.canvas.draw_text(
                &mem_txt,
                self.fonts.ui_reg,
                col_mem_x,
                ry,
                140.0,
                ROW_H,
                text,
                false,
                false,
                scale,
            );

            self.hitboxes.push(HitBox {
                id: hit,
                l: 0.0,
                t: ry,
                r: MON_W - 10.0,
                b: ry + ROW_H,
            });
        }

        // Scrollbar thumb
        if list.len() > visible_rows {
            let track_t = rows_top + 4.0;
            let track_h = (status_y - track_t - 4.0).max(20.0);
            let thumb_h = ((visible_rows as f32 / list.len() as f32) * track_h).max(24.0);
            let ratio = self.scroll_row as f32 / max_scroll.max(1) as f32;
            let thumb_y = track_t + ratio * (track_h - thumb_h);
            self.canvas.fill_rounded_rect(
                MON_W - 6.0,
                thumb_y,
                MON_W - 2.0,
                thumb_y + thumb_h,
                2.0,
                Rgba::from_u32(0xFFFFFF36),
                scale,
            );
        }

        // --- Bottom Status Bar (exact Argus ref_argus_0.png footer) ---
        self.canvas
            .fill_rect(0.0, status_y, MON_W, MON_H, bg_bar, scale);
        self.canvas
            .fill_rect(0.0, status_y, MON_W, status_y + 1.0, line, scale);

        let left_info = format!("{} processes    Updates every 1 s", self.processes.len());
        self.canvas.draw_text(
            &left_info,
            self.fonts.ui_xs,
            14.0,
            status_y,
            340.0,
            MON_STATUS_H,
            dim,
            false,
            false,
            scale,
        );

        let mut right_x = MON_W - 14.0;
        if self.is_elevated {
            let adm = "Administrator";
            let aw = self.canvas.measure_text(adm, self.fonts.ui_xs, scale);
            right_x -= aw + 6.0;
            self.canvas.draw_text(
                adm,
                self.fonts.ui_xs,
                right_x,
                status_y,
                aw + 6.0,
                MON_STATUS_H,
                muted,
                false,
                false,
                scale,
            );
            right_x -= 14.0;
        }

        // Clean quiet End task action in footer (enabled when a process row is selected)
        let end_w = 72.0;
        let end_x = right_x - end_w;
        let can_end = self.selected_pid.is_some();
        let end_hov = can_end && self.hovered == Some(MonHit::EndSelected);
        if can_end {
            self.canvas.fill_rounded_rect(
                end_x,
                status_y + 4.0,
                end_x + end_w,
                MON_H - 4.0,
                4.0,
                if end_hov {
                    Rgba::from_u32(0xC42B1CFF)
                } else {
                    Rgba::from_u32(0x2E2E33FF)
                },
                scale,
            );
        }
        self.canvas.draw_text(
            "End task",
            self.fonts.ui_xs,
            end_x,
            status_y,
            end_w,
            MON_STATUS_H,
            if can_end { text } else { dim },
            true,
            false,
            scale,
        );
        if can_end {
            self.hitboxes.push(HitBox {
                id: MonHit::EndSelected,
                l: end_x,
                t: status_y + 2.0,
                r: end_x + end_w,
                b: MON_H - 2.0,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_metric_lane(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        title: &str,
        cap: &str,
        big: &str,
        sub: &str,
        hist: &[f32],
        line_col: Rgba,
        text: Rgba,
        muted: Rgba,
        dim: Rgba,
        scale: f32,
    ) {
        let pad = 16.0;
        // Subtle background sparkline along the bottom half (no boxed card frame)
        self.canvas.draw_sparkline(
            x + 1.0,
            y + h * 0.44,
            w - 2.0,
            h * 0.55,
            hist,
            100.0,
            Rgba {
                r: line_col.r,
                g: line_col.g,
                b: line_col.b,
                a: 115,
            },
            scale,
        );

        self.canvas.draw_text(
            title,
            self.fonts.ui_xs,
            x + pad,
            y + 7.0,
            w - pad * 2.0 - 50.0,
            15.0,
            muted,
            false,
            true,
            scale,
        );
        if !cap.is_empty() {
            let cw = self.canvas.measure_text(cap, self.fonts.ui_xs, scale);
            self.canvas.draw_text(
                cap,
                self.fonts.ui_xs,
                x + w - pad - cw - 2.0,
                y + 7.0,
                cw + 4.0,
                15.0,
                dim,
                false,
                false,
                scale,
            );
        }
        self.canvas.draw_text(
            big,
            self.fonts.metric_num,
            x + pad,
            y + 22.0,
            w - pad * 2.0,
            28.0,
            text,
            false,
            true,
            scale,
        );
        if !sub.is_empty() {
            self.canvas.draw_text(
                sub,
                self.fonts.ui_xs,
                x + pad,
                y + 51.0,
                w - pad * 2.0,
                15.0,
                dim,
                false,
                true,
                scale,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_col_header(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        top_val: &str,
        label: &str,
        sort: SortBy,
        text: Rgba,
        muted: Rgba,
        bg_hover: Rgba,
        scale: f32,
    ) {
        let hit = MonHit::Sort(sort);
        if self.hovered == Some(hit) {
            self.canvas
                .fill_rect(x - 6.0, y, x + w - 6.0, y + MON_HDR_H, bg_hover, scale);
        }
        self.canvas.draw_text(
            top_val,
            self.fonts.ui_med,
            x,
            y + 3.0,
            w - 8.0,
            15.0,
            text,
            false,
            false,
            scale,
        );
        self.canvas.draw_text(
            label,
            self.fonts.ui_xs,
            x,
            y + 18.0,
            w - 8.0,
            16.0,
            if self.sort_by == sort { text } else { muted },
            false,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: hit,
            l: x - 6.0,
            t: y,
            r: x + w - 6.0,
            b: y + MON_HDR_H,
        });
    }

    fn kill_pid(&mut self, pid: u32, hwnd: HWND) {
        if sysmon::terminate_process(pid) {
            self.processes.retain(|p| p.pid != pid);
            if self.selected_pid == Some(pid) {
                self.selected_pid = None;
            }
            self.render();
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
                let _ = PostMessageW(
                    Some(self.bar_hwnd),
                    self.refresh_procs_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

fn cpu_heatmap_color(cpu_pct: f32) -> Option<Rgba> {
    if cpu_pct >= 20.0 {
        Some(Rgba::from_u32(0xA65A2466))
    } else if cpu_pct >= 5.0 {
        Some(Rgba::from_u32(0x8C64224A))
    } else if cpu_pct >= 1.0 {
        Some(Rgba::from_u32(0x6E522830))
    } else {
        None
    }
}

fn mem_heatmap_color(mem_mb: f32) -> Option<Rgba> {
    if mem_mb >= 800.0 {
        Some(Rgba::from_u32(0x9C65265E))
    } else if mem_mb >= 250.0 {
        Some(Rgba::from_u32(0x7E592442))
    } else if mem_mb >= 100.0 {
        Some(Rgba::from_u32(0x644B242A))
    } else {
        None
    }
}

unsafe extern "system" fn sysmon_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SysMonState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_ERASEBKGND => LRESULT(1),

        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.0.is_null() {
                state.canvas.blit_to(hdc);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        },

        WM_NCHITTEST => {
            let (sx, sy) = unpack_xy(lparam);
            let mut pt = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut pt);
            }
            let scale = state.dpi.max(96) as f32 / 96.0;
            let lx = pt.x as f32 / scale;
            let ly = pt.y as f32 / scale;
            if ly >= 0.0 && ly <= MON_TITLE_H && state.hit_test(lx, ly).is_none() {
                return LRESULT(HTCAPTION as isize);
            }
            LRESULT(HTCLIENT as isize)
        }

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
            let (x, y) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            let next = state.hit_test(x as f32 / scale, y as f32 / scale);
            if next != state.hovered {
                state.hovered = next;
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }

        WM_MOUSELEAVE => {
            state.tracking = false;
            if state.hovered.is_some() {
                state.hovered = None;
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }

        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            if delta > 0 {
                state.scroll_row = state.scroll_row.saturating_sub(3);
            } else {
                state.scroll_row = state.scroll_row.saturating_add(3);
            }
            state.render();
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            let (x, y) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            if let Some(hit) = state.hit_test(x as f32 / scale, y as f32 / scale) {
                match hit {
                    MonHit::Close => unsafe {
                        let _ = DestroyWindow(hwnd);
                    },
                    MonHit::OpenSettings => unsafe {
                        let _ = PostMessageW(
                            Some(state.bar_hwnd),
                            state.open_settings_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    },
                    MonHit::Sort(sb) => {
                        state.sort_by = sb;
                        state.scroll_row = 0;
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    MonHit::ClearSearch => {
                        state.search.clear();
                        state.scroll_row = 0;
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    MonHit::Row(pid) => {
                        state.selected_pid = Some(pid);
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    MonHit::EndSelected => {
                        if let Some(pid) = state.selected_pid {
                            state.kill_pid(pid, hwnd);
                        }
                    }
                }
            }
            LRESULT(0)
        }

        WM_RBUTTONUP => {
            let (x, y) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            if let Some(MonHit::Row(pid)) = state.hit_test(x as f32 / scale, y as f32 / scale) {
                state.selected_pid = Some(pid);
                state.kill_pid(pid, hwnd);
            }
            LRESULT(0)
        }

        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32)
                && !ch.is_control()
                && state.search.len() < 40
            {
                state.search.push(ch);
                state.scroll_row = 0;
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }

        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wparam.0 as u16);
            if vk == VK_ESCAPE {
                if !state.search.is_empty() {
                    state.search.clear();
                    state.scroll_row = 0;
                    state.render();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                } else {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
            } else if vk == VK_BACK && !state.search.is_empty() {
                state.search.pop();
                state.scroll_row = 0;
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if vk == VK_DELETE
                && let Some(pid) = state.selected_pid
            {
                state.kill_pid(pid, hwnd);
            }
            LRESULT(0)
        }

        WM_DESTROY => unsafe {
            let bar = state.bar_hwnd;
            let cmsg = state.closed_msg;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            let _ = PostMessageW(Some(bar), cmsg, WPARAM(0), LPARAM(0));
            LRESULT(0)
        },

        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn apply_window_chrome(hwnd: HWND, acrylic: bool, abgr: u32) {
    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let border_bgr: u32 = 0x002E_2E32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_bgr as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        if acrylic {
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        }
    }
    if acrylic {
        apply_acrylic(hwnd, true, abgr);
    }
}

fn unpack_xy(lp: LPARAM) -> (i32, i32) {
    let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

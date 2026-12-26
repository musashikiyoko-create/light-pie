use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, DeleteObject, EndPaint, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, HFONT, HGDIOBJ,
    InvalidateRect, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_ESCAPE,
    VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_CLOSE,
    BringWindowToTop, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GWLP_USERDATA, GetWindowLongPtrW, HCURSOR, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    LoadCursorW, PostMessageW, RegisterClassExW, SW_SHOW, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_CHAR, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::appbar::{apply_acrylic, primary_dpi, primary_monitor_rect};
use crate::canvas::{Canvas, make_font};
use crate::config::{DockPin, Rgba};
use crate::icons::IconCache;
use crate::widgets::actions;

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const LAUNCHER_CLASS: PCWSTR = w!("LightPieLauncherClass");

const POPUP_W: f32 = 604.0;
const POPUP_H: f32 = 616.0;
const TOPBAR_H: f32 = 48.0;
const SEARCHBAR_H: f32 = 54.0;

#[derive(Clone)]
struct AppEntry {
    name: String,
    path: String,
    args: String,
    kind: &'static str,
}

#[derive(Clone)]
struct RecentEntry {
    name: String,
    path: String,
    age: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Settings,
    PowerToggle,
    PowerLock,
    PowerSleep,
    AllAppsToggle,
    PinnedApp(usize),
    RecentItem(usize),
    SearchResult(usize),
    ClearSearch,
}

#[derive(Clone, Copy)]
struct HitBox {
    id: Hit,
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

struct Fonts {
    ui_med: HFONT,
    ui_semi: HFONT,
    ui_sm: HFONT,
    ui_xs: HFONT,
    icon: HFONT,
    icon_sm: HFONT,
    badge: HFONT,
}

impl Fonts {
    fn create(dpi: u32) -> Self {
        let s = dpi.max(96) as f32 / 96.0;
        Self {
            ui_med: make_font("Segoe UI Variable Text", 12.5, s, FW_MEDIUM.0 as i32),
            ui_semi: make_font("Segoe UI Variable Text Semibold", 13.0, s, FW_SEMIBOLD.0 as i32),
            ui_sm: make_font("Segoe UI Variable Text", 11.5, s, FW_NORMAL.0 as i32),
            ui_xs: make_font("Segoe UI Variable Text", 10.5, s, FW_NORMAL.0 as i32),
            icon: make_font("Segoe Fluent Icons", 15.0, s, FW_NORMAL.0 as i32),
            icon_sm: make_font("Segoe Fluent Icons", 12.5, s, FW_NORMAL.0 as i32),
            badge: make_font("Segoe UI Variable Text Semibold", 14.0, s, FW_SEMIBOLD.0 as i32),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.ui_med,
                self.ui_semi,
                self.ui_sm,
                self.ui_xs,
                self.icon,
                self.icon_sm,
                self.badge,
            ] {
                if !f.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
        }
    }
}

struct LauncherState {
    bar_hwnd: HWND,
    closed_msg: u32,
    open_settings_msg: u32,
    open_monitor_msg: u32,
    open_files_msg: u32,
    dpi: u32,
    user_name: String,
    pinned: Vec<AppEntry>,
    all_apps: Vec<AppEntry>,
    recent: Vec<RecentEntry>,
    show_all_apps: bool,
    power_open: bool,
    query: String,
    selected_idx: usize,
    scroll_row: usize,
    hovered: Option<Hit>,
    tracking: bool,
    icons: IconCache,
    canvas: Canvas,
    fonts: Fonts,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    hitboxes: Vec<HitBox>,
    cached_results: Vec<AppEntry>,
}

pub fn register_launcher_class() {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(launcher_wndproc),
        hInstance: hinst.into(),
        hCursor: cursor,
        lpszClassName: LAUNCHER_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn toggle_or_open_launcher(
    existing: &mut Option<HWND>,
    bar_hwnd: HWND,
    closed_msg: u32,
    open_settings_msg: u32,
    open_monitor_msg: u32,
    open_files_msg: u32,
    pins: &[DockPin],
    focus_search: bool,
) {
    if let Some(h) = existing.take() {
        unsafe {
            let _ = DestroyWindow(h);
        }
        return;
    }

    let dpi = primary_dpi().max(96);
    let scale = dpi as f32 / 96.0;
    let phys_w = (POPUP_W * scale).round() as i32;
    let phys_h = (POPUP_H * scale).round() as i32;
    let mon = primary_monitor_rect();

    // Positioned cleanly above the bottom-left Start & Search island (matches RustyFiles)
    let x = mon.left + (10.0 * scale).round() as i32;
    let y = (mon.bottom - phys_h - (68.0 * scale).round() as i32).max(mon.top + 48);

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            LAUNCHER_CLASS,
            w!("Light Pie Launcher"),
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
        let border_bgr: u32 = 0x002C_2C2C;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_bgr as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
    // Dark frosted acrylic matching RustyFiles Start/QuickSearch overlay
    apply_acrylic(hwnd, true, 0xCC14_1414);

    let Ok(mut canvas) = Canvas::new(560, 64) else {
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

    let pinned: Vec<AppEntry> = pins
        .iter()
        .filter(|p| !p.path.starts_with("lightpie://") || p.path == "lightpie://files")
        .map(|p| AppEntry {
            name: p.name.clone(),
            path: p.path.clone(),
            args: p.args.clone(),
            kind: "App",
        })
        .collect();
    let all_apps = scan_installed_apps(&pinned);
    let recent = scan_recent_files(6);
    let user_name = query_display_user_name();

    let cursor_arrow = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let cursor_hand = unsafe { LoadCursorW(None, IDC_HAND).unwrap_or_default() };

    let mut state = LauncherState {
        bar_hwnd,
        closed_msg,
        open_settings_msg,
        open_monitor_msg,
        open_files_msg,
        dpi,
        user_name,
        pinned,
        all_apps,
        recent,
        show_all_apps: false,
        power_open: false,
        query: String::new(),
        selected_idx: 0,
        scroll_row: 0,
        hovered: None,
        tracking: false,
        icons: IconCache::new(),
        canvas,
        fonts: Fonts::create(dpi),
        cursor_arrow,
        cursor_hand,
        hitboxes: Vec::with_capacity(48),
        cached_results: Vec::new(),
    };
    let _ = focus_search;
    state.render();

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(state)) as isize);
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
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    *existing = Some(hwnd);
}

impl LauncherState {
    fn hit_test(&self, lx: f32, ly: f32) -> Option<Hit> {
        self.hitboxes
            .iter()
            .rev()
            .find(|h| h.contains(lx, ly))
            .map(|h| h.id)
    }

    fn recompute_results(&mut self) {
        self.cached_results.clear();
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            return;
        }

        // Inline calculator (e.g. "24 * 60" or "1024 / 8")
        if let Some(val) = eval_simple_math(&q) {
            self.cached_results.push(AppEntry {
                name: format!("= {val}"),
                path: String::new(),
                args: String::new(),
                kind: "Calculator",
            });
        }

        // Built-in quick actions
        let builtins = [
            ("Files", "lightpie://files", "Light Pie"),
            ("System Monitor", "lightpie://monitor", "Light Pie"),
            ("Light Pie Settings", "lightpie://settings", "Light Pie"),
            ("Windows Settings", "ms-settings:", "System"),
        ];
        for (name, path, kind) in builtins {
            if name.to_lowercase().contains(&q) {
                self.cached_results.push(AppEntry {
                    name: name.into(),
                    path: path.into(),
                    args: String::new(),
                    kind,
                });
            }
        }

        // Rank installed & pinned apps (prefix matches first, then substring)
        let mut prefix_hits = Vec::new();
        let mut sub_hits = Vec::new();
        for app in &self.all_apps {
            let nl = app.name.to_lowercase();
            if nl.starts_with(&q) {
                prefix_hits.push(app.clone());
            } else if nl.contains(&q) {
                sub_hits.push(app.clone());
            }
        }
        self.cached_results.extend(prefix_hits);
        self.cached_results.extend(sub_hits);

        // Recent files
        for rec in &self.recent {
            if rec.name.to_lowercase().contains(&q) {
                self.cached_results.push(AppEntry {
                    name: rec.name.clone(),
                    path: rec.path.clone(),
                    args: String::new(),
                    kind: "File",
                });
            }
        }

        if self.selected_idx >= self.cached_results.len() {
            self.selected_idx = 0;
        }
    }

    fn render(&mut self) {
        let scale = self.dpi.max(96) as f32 / 96.0;
        self.hitboxes.clear();

        // Exact RustyFiles look.json dark glass palette (zero AI slop colors/dots/badges)
        let text = Rgba::from_u32(0xFFFFFFF0);
        let text_sec = Rgba::from_u32(0xFFFFFFB3);
        let text_dim = Rgba::from_u32(0xFFFFFF75);
        let divider = Rgba::from_u32(0xFFFFFF12);
        let border = Rgba::from_u32(0xFFFFFF18);
        let hover_bg = Rgba::from_u32(0xFFFFFF10);
        let sel_bg = Rgba::from_u32(0xFFFFFF18);
        let search_bg = Rgba::from_u32(0xFFFFFF12);

        self.canvas.clear(0x0000_0000);

        // Top user header bar (matches RustyFiles Start popup)
        self.canvas
            .fill_rect(0.0, TOPBAR_H, POPUP_W, TOPBAR_H + 1.0, divider, scale);

        // User avatar circle + username
        self.canvas.fill_rounded_rect(
            20.0,
            11.0,
            46.0,
            37.0,
            13.0,
            Rgba::from_u32(0xFFFFFF24),
            scale,
        );
        self.canvas.draw_text(
            "\u{E77B}",
            self.fonts.icon_sm,
            20.0,
            11.0,
            26.0,
            26.0,
            text,
            true,
            false,
            scale,
        );
        self.canvas.draw_text(
            &self.user_name,
            self.fonts.ui_med,
            56.0,
            0.0,
            240.0,
            TOPBAR_H,
            text,
            false,
            true,
            scale,
        );

        // Right topbar icons: Settings gear & Power button
        let pwr_l = POPUP_W - 44.0;
        if self.hovered == Some(Hit::PowerToggle) || self.power_open {
            self.canvas.fill_rounded_rect(
                pwr_l,
                10.0,
                pwr_l + 30.0,
                38.0,
                6.0,
                hover_bg,
                scale,
            );
        }
        self.canvas.draw_text(
            "\u{E7E8}",
            self.fonts.icon,
            pwr_l,
            10.0,
            30.0,
            28.0,
            text_sec,
            true,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: Hit::PowerToggle,
            l: pwr_l,
            t: 10.0,
            r: pwr_l + 30.0,
            b: 38.0,
        });

        let set_l = pwr_l - 38.0;
        if self.hovered == Some(Hit::Settings) {
            self.canvas.fill_rounded_rect(
                set_l,
                10.0,
                set_l + 30.0,
                38.0,
                6.0,
                hover_bg,
                scale,
            );
        }
        self.canvas.draw_text(
            "\u{E713}",
            self.fonts.icon,
            set_l,
            10.0,
            30.0,
            28.0,
            text_sec,
            true,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: Hit::Settings,
            l: set_l,
            t: 10.0,
            r: set_l + 30.0,
            b: 38.0,
        });

        // Inline Lock / Sleep strip when Power icon clicked
        if self.power_open {
            let sleep_x = set_l - 66.0;
            let lock_x = sleep_x - 62.0;
            for (x, w, lbl, hit) in [
                (lock_x, 56.0, "Lock", Hit::PowerLock),
                (sleep_x, 58.0, "Sleep", Hit::PowerSleep),
            ] {
                let bg = if self.hovered == Some(hit) {
                    sel_bg
                } else {
                    hover_bg
                };
                self.canvas
                    .fill_rounded_rect(x, 11.0, x + w, 37.0, 6.0, bg, scale);
                self.canvas.draw_text(
                    lbl,
                    self.fonts.ui_sm,
                    x,
                    11.0,
                    w,
                    26.0,
                    text,
                    true,
                    false,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: hit,
                    l: x,
                    t: 11.0,
                    r: x + w,
                    b: 37.0,
                });
            }
        }

        // Body content area
        let body_t = TOPBAR_H + 14.0;
        let body_b = POPUP_H - SEARCHBAR_H - 8.0;

        if !self.query.trim().is_empty() {
            self.render_search_results(body_t, body_b, text, text_dim, hover_bg, sel_bg, scale);
        } else if self.show_all_apps {
            self.render_all_apps(body_t, body_b, text, text_sec, text_dim, hover_bg, scale);
        } else {
            self.render_start_home(body_t, body_b, text, text_sec, text_dim, hover_bg, scale);
        }

        // Bottom docked pill Search bar (exact RustyFiles QuickSearch bottom bar)
        let sb_t = POPUP_H - SEARCHBAR_H;
        self.canvas
            .fill_rect(0.0, sb_t, POPUP_W, sb_t + 1.0, divider, scale);
        let inp_l = 16.0;
        let inp_r = POPUP_W - 16.0;
        let inp_t = sb_t + 10.0;
        let inp_b = POPUP_H - 10.0;
        let inp_h = inp_b - inp_t;
        self.canvas.fill_rounded_rect(
            inp_l,
            inp_t,
            inp_r,
            inp_b,
            inp_h * 0.5,
            search_bg,
            scale,
        );
        self.canvas.stroke_rounded_rect(
            inp_l,
            inp_t,
            inp_r,
            inp_b,
            inp_h * 0.5,
            1.0,
            border,
            scale,
        );
        self.canvas.draw_text(
            "\u{E721}",
            self.fonts.icon_sm,
            inp_l + 14.0,
            inp_t,
            18.0,
            inp_h,
            text_dim,
            true,
            false,
            scale,
        );

        if self.query.is_empty() {
            self.canvas.draw_text(
                "Search",
                self.fonts.ui_med,
                inp_l + 38.0,
                inp_t,
                inp_r - inp_l - 54.0,
                inp_h,
                text_dim,
                false,
                false,
                scale,
            );
        } else {
            self.canvas.draw_text(
                &self.query,
                self.fonts.ui_med,
                inp_l + 38.0,
                inp_t,
                inp_r - inp_l - 76.0,
                inp_h,
                text,
                false,
                true,
                scale,
            );
            let cx = inp_r - 32.0;
            self.canvas.draw_text(
                "\u{E711}",
                self.fonts.icon_sm,
                cx,
                inp_t,
                22.0,
                inp_h,
                if self.hovered == Some(Hit::ClearSearch) {
                    text
                } else {
                    text_dim
                },
                true,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: Hit::ClearSearch,
                l: cx,
                t: inp_t,
                r: inp_r - 6.0,
                b: inp_b,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_start_home(
        &mut self,
        body_t: f32,
        body_b: f32,
        text: Rgba,
        text_sec: Rgba,
        text_dim: Rgba,
        hover_bg: Rgba,
        scale: f32,
    ) {
        let pad = 26.0;
        self.canvas.draw_text(
            "Pinned",
            self.fonts.ui_semi,
            pad,
            body_t,
            120.0,
            24.0,
            text,
            false,
            false,
            scale,
        );

        let all_l = POPUP_W - pad - 54.0;
        if self.hovered == Some(Hit::AllAppsToggle) {
            self.canvas.fill_rounded_rect(
                all_l,
                body_t,
                POPUP_W - pad,
                body_t + 24.0,
                5.0,
                hover_bg,
                scale,
            );
        }
        self.canvas.draw_text(
            "All  >",
            self.fonts.ui_sm,
            all_l,
            body_t,
            54.0,
            24.0,
            text_sec,
            true,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: Hit::AllAppsToggle,
            l: all_l,
            t: body_t,
            r: POPUP_W - pad,
            b: body_t + 24.0,
        });

        // Pinned icon grid (5 per row, exact RustyFiles Start spacing)
        let grid_t = body_t + 34.0;
        let cols = 5usize;
        let cell_w = (POPUP_W - pad * 2.0) / cols as f32;
        let cell_h = 84.0;
        let pin_count = self.pinned.len().min(10);

        for i in 0..pin_count {
            let col = i % cols;
            let row = i / cols;
            let x = pad + col as f32 * cell_w;
            let y = grid_t + row as f32 * cell_h;
            let hit = Hit::PinnedApp(i);
            if self.hovered == Some(hit) {
                self.canvas.fill_rounded_rect(
                    x + 2.0,
                    y,
                    x + cell_w - 2.0,
                    y + cell_h - 4.0,
                    8.0,
                    hover_bg,
                    scale,
                );
            }

            let app_name = self.pinned[i].name.clone();
            let app_path = self.pinned[i].path.clone();
            let icon_sz = 36.0;
            let ix = x + (cell_w - icon_sz) * 0.5;
            let iy = y + 10.0;
            self.draw_entry_icon(ix, iy, icon_sz, &app_name, &app_path, scale);

            self.canvas.draw_text(
                &app_name,
                self.fonts.ui_xs,
                x + 4.0,
                iy + icon_sz + 6.0,
                cell_w - 8.0,
                22.0,
                text_sec,
                true,
                true,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: hit,
                l: x + 2.0,
                t: y,
                r: x + cell_w - 2.0,
                b: y + cell_h - 4.0,
            });
        }

        // Recommended (Recent files) in 2 columns near the lower half
        let rec_t = (body_b - 208.0).max(grid_t + ((pin_count.div_ceil(cols)) as f32) * cell_h + 18.0);
        self.canvas.draw_text(
            "Recommended",
            self.fonts.ui_semi,
            pad,
            rec_t,
            160.0,
            24.0,
            text,
            false,
            false,
            scale,
        );

        let rec_grid_t = rec_t + 32.0;
        let col_w = (POPUP_W - pad * 2.0 - 16.0) * 0.5;
        let row_h = 52.0;
        let rec_len = self.recent.len().min(6);
        for i in 0..rec_len {
            let col = i % 2;
            let row = i / 2;
            let x = pad + col as f32 * (col_w + 16.0);
            let y = rec_grid_t + row as f32 * row_h;
            if y + row_h > body_b {
                break;
            }
            let hit = Hit::RecentItem(i);
            if self.hovered == Some(hit) {
                self.canvas
                    .fill_rounded_rect(x, y, x + col_w, y + row_h - 4.0, 7.0, hover_bg, scale);
            }
            let rname = self.recent[i].name.clone();
            let rpath = self.recent[i].path.clone();
            let rage = self.recent[i].age.clone();
            self.draw_entry_icon(x + 8.0, y + 10.0, 28.0, &rname, &rpath, scale);
            self.canvas.draw_text(
                &rname,
                self.fonts.ui_sm,
                x + 44.0,
                y + 7.0,
                col_w - 52.0,
                18.0,
                text,
                false,
                true,
                scale,
            );
            self.canvas.draw_text(
                &rage,
                self.fonts.ui_xs,
                x + 44.0,
                y + 26.0,
                col_w - 52.0,
                16.0,
                text_dim,
                false,
                true,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: hit,
                l: x,
                t: y,
                r: x + col_w,
                b: y + row_h - 4.0,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_all_apps(
        &mut self,
        body_t: f32,
        body_b: f32,
        text: Rgba,
        text_sec: Rgba,
        text_dim: Rgba,
        hover_bg: Rgba,
        scale: f32,
    ) {
        let pad = 26.0;
        self.canvas.draw_text(
            "All apps",
            self.fonts.ui_semi,
            pad,
            body_t,
            140.0,
            24.0,
            text,
            false,
            false,
            scale,
        );
        let back_l = POPUP_W - pad - 64.0;
        if self.hovered == Some(Hit::AllAppsToggle) {
            self.canvas.fill_rounded_rect(
                back_l,
                body_t,
                POPUP_W - pad,
                body_t + 24.0,
                5.0,
                hover_bg,
                scale,
            );
        }
        self.canvas.draw_text(
            "<  Back",
            self.fonts.ui_sm,
            back_l,
            body_t,
            64.0,
            24.0,
            text_sec,
            true,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: Hit::AllAppsToggle,
            l: back_l,
            t: body_t,
            r: POPUP_W - pad,
            b: body_t + 24.0,
        });

        let list_t = body_t + 32.0;
        let row_h = 38.0;
        let visible = (((body_b - list_t) / row_h).floor() as usize).max(1);
        let max_scroll = self.all_apps.len().saturating_sub(visible);
        if self.scroll_row > max_scroll {
            self.scroll_row = max_scroll;
        }

        let end = (self.scroll_row + visible).min(self.all_apps.len());
        for (vis_i, idx) in (self.scroll_row..end).enumerate() {
            let y = list_t + vis_i as f32 * row_h;
            let hit = Hit::SearchResult(idx);
            if self.hovered == Some(hit) {
                self.canvas.fill_rounded_rect(
                    pad,
                    y,
                    POPUP_W - pad,
                    y + row_h - 2.0,
                    6.0,
                    hover_bg,
                    scale,
                );
            }
            let name = self.all_apps[idx].name.clone();
            let path = self.all_apps[idx].path.clone();
            self.draw_entry_icon(pad + 8.0, y + 6.0, 24.0, &name, &path, scale);
            self.canvas.draw_text(
                &name,
                self.fonts.ui_med,
                pad + 42.0,
                y,
                POPUP_W - pad * 2.0 - 90.0,
                row_h,
                text,
                false,
                true,
                scale,
            );
            self.canvas.draw_text(
                "App",
                self.fonts.ui_xs,
                POPUP_W - pad - 44.0,
                y,
                38.0,
                row_h,
                text_dim,
                false,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: hit,
                l: pad,
                t: y,
                r: POPUP_W - pad,
                b: y + row_h - 2.0,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_search_results(
        &mut self,
        body_t: f32,
        body_b: f32,
        text: Rgba,
        text_dim: Rgba,
        hover_bg: Rgba,
        sel_bg: Rgba,
        scale: f32,
    ) {
        let pad = 20.0;
        let row_h = 44.0;
        let max_rows = (((body_b - body_t) / row_h).floor() as usize).max(1);

        if self.cached_results.is_empty() {
            self.canvas.draw_text(
                "No matches",
                self.fonts.ui_med,
                pad + 8.0,
                body_t + 16.0,
                200.0,
                24.0,
                text_dim,
                false,
                false,
                scale,
            );
            return;
        }

        let count = self.cached_results.len().min(max_rows);
        for i in 0..count {
            let y = body_t + i as f32 * row_h;
            let hit = Hit::SearchResult(i);
            let is_sel = i == self.selected_idx;
            if is_sel || self.hovered == Some(hit) {
                self.canvas.fill_rounded_rect(
                    pad,
                    y,
                    POPUP_W - pad,
                    y + row_h - 4.0,
                    7.0,
                    if is_sel { sel_bg } else { hover_bg },
                    scale,
                );
            }
            let name = self.cached_results[i].name.clone();
            let path = self.cached_results[i].path.clone();
            let kind = self.cached_results[i].kind;
            self.draw_entry_icon(pad + 10.0, y + 7.0, 26.0, &name, &path, scale);
            self.canvas.draw_text(
                &name,
                self.fonts.ui_med,
                pad + 46.0,
                y,
                POPUP_W - pad * 2.0 - 130.0,
                row_h - 4.0,
                text,
                false,
                true,
                scale,
            );
            self.canvas.draw_text(
                kind,
                self.fonts.ui_xs,
                POPUP_W - pad - 76.0,
                y,
                68.0,
                row_h - 4.0,
                text_dim,
                false,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: hit,
                l: pad,
                t: y,
                r: POPUP_W - pad,
                b: y + row_h - 4.0,
            });
        }
    }

    fn draw_entry_icon(&mut self, x: f32, y: f32, sz: f32, name: &str, path: &str, scale: f32) {
        if path.starts_with("shell:") && name.to_lowercase().contains("omen") {
            let steps = ((sz * scale).round() as i32).clamp(20, 64);
            let cx = x + sz * 0.5;
            let cy = y + sz * 0.5;
            let half = sz * 0.44;
            for i in 0..steps {
                let t0 = i as f32 / steps as f32;
                let t1 = (i + 1) as f32 / steps as f32;
                let tm = (t0 + t1) * 0.5;
                let span = (1.0 - (tm * 2.0 - 1.0).abs()) * half;
                if span <= 0.3 {
                    continue;
                }
                let r = (242.0 + tm * 13.0).min(255.0) as u8;
                let g = (18.0 + tm * 124.0).min(255.0) as u8;
                let b = (118.0 * (1.0 - tm)).max(6.0) as u8;
                self.canvas.fill_rect(
                    cx - half + t0 * half * 2.0,
                    cy - span,
                    cx - half + t1 * half * 2.0 + (0.6 / scale),
                    cy + span,
                    Rgba { r, g, b, a: 255 },
                    scale,
                );
            }
            return;
        }
        let lookup = if path == "lightpie://files" {
            "explorer.exe"
        } else {
            path
        };
        let key = format!("ln:{}", lookup.to_lowercase());
        if !lookup.is_empty()
            && !lookup.starts_with("lightpie://")
            && !lookup.starts_with("ms-settings:")
            && let Some(bmp) = self.icons.get_for_path(&key, lookup, None)
        {
            self.canvas
                .draw_bgra_scaled(&bmp.pixels, bmp.w, bmp.h, x, y, sz, sz, scale);
            return;
        }

        // Clean neutral fallback glyph
        self.canvas.fill_rounded_rect(
            x,
            y,
            x + sz,
            y + sz,
            6.0,
            Rgba::from_u32(0xFFFFFF18),
            scale,
        );
        let glyph = if path == "lightpie://monitor" {
            "\u{E9D9}"
        } else if path == "lightpie://settings" || path.starts_with("ms-settings:") {
            "\u{E713}"
        } else {
            ""
        };
        if !glyph.is_empty() {
            self.canvas.draw_text(
                glyph,
                self.fonts.icon_sm,
                x,
                y,
                sz,
                sz,
                Rgba::from_u32(0xFFFFFFE8),
                true,
                false,
                scale,
            );
        } else {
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
                Rgba::from_u32(0xFFFFFFE8),
                true,
                false,
                scale,
            );
        }
    }

    fn launch_entry(&self, entry: &AppEntry, hwnd: HWND) {
        if entry.path.is_empty() {
            return;
        }
        if entry.path == "lightpie://files" {
            unsafe {
                let _ = PostMessageW(
                    Some(self.bar_hwnd),
                    self.open_files_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        if entry.path == "lightpie://monitor" {
            unsafe {
                let _ = PostMessageW(
                    Some(self.bar_hwnd),
                    self.open_monitor_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        if entry.path == "lightpie://on" {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        if entry.path == "lightpie://off" {
            unsafe {
                let _ = PostMessageW(
                    Some(self.bar_hwnd),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        if entry.path == "lightpie://settings" {
            unsafe {
                let _ = PostMessageW(
                    Some(self.bar_hwnd),
                    self.open_settings_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        if entry.path.starts_with("shell:") {
            actions::open_shell_target_with_args("explorer.exe", &entry.path);
        } else if entry.args.is_empty() {
            actions::open_shell_target(&entry.path);
        } else {
            actions::open_shell_target_with_args(&entry.path, &entry.args);
        }
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn launcher_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut LauncherState;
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

        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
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
            if state.show_all_apps && state.query.trim().is_empty() {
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
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            let (x, y) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            if let Some(hit) = state.hit_test(x as f32 / scale, y as f32 / scale) {
                match hit {
                    Hit::Settings => unsafe {
                        let _ = PostMessageW(
                            Some(state.bar_hwnd),
                            state.open_settings_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                        let _ = DestroyWindow(hwnd);
                    },
                    Hit::PowerToggle => {
                        state.power_open = !state.power_open;
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    Hit::PowerLock => {
                        actions::lock_workstation();
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    Hit::PowerSleep => {
                        actions::sleep_pc();
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    Hit::AllAppsToggle => {
                        state.show_all_apps = !state.show_all_apps;
                        state.scroll_row = 0;
                        state.hovered = None;
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    Hit::PinnedApp(i) => {
                        if let Some(entry) = state.pinned.get(i).cloned() {
                            state.launch_entry(&entry, hwnd);
                        }
                    }
                    Hit::RecentItem(i) => {
                        if let Some(rec) = state.recent.get(i).cloned() {
                            actions::open_shell_target(&rec.path);
                            unsafe {
                                let _ = DestroyWindow(hwnd);
                            }
                        }
                    }
                    Hit::SearchResult(i) => {
                        let entry = if !state.query.trim().is_empty() {
                            state.cached_results.get(i).cloned()
                        } else {
                            state.all_apps.get(i).cloned()
                        };
                        if let Some(e) = entry {
                            state.launch_entry(&e, hwnd);
                        }
                    }
                    Hit::ClearSearch => {
                        state.query.clear();
                        state.cached_results.clear();
                        state.selected_idx = 0;
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }
            LRESULT(0)
        }

        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32)
                && !ch.is_control()
                && state.query.len() < 64
            {
                state.query.push(ch);
                state.selected_idx = 0;
                state.recompute_results();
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
                if !state.query.is_empty() {
                    state.query.clear();
                    state.cached_results.clear();
                    state.selected_idx = 0;
                    state.render();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                } else {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
            } else if vk == VK_BACK && !state.query.is_empty() {
                state.query.pop();
                state.selected_idx = 0;
                state.recompute_results();
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if vk == VK_DOWN && !state.cached_results.is_empty() {
                state.selected_idx = (state.selected_idx + 1).min(state.cached_results.len() - 1);
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if vk == VK_UP && !state.cached_results.is_empty() {
                state.selected_idx = state.selected_idx.saturating_sub(1);
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if vk == VK_RETURN && !state.cached_results.is_empty() {
                if let Some(e) = state.cached_results.get(state.selected_idx).cloned() {
                    state.launch_entry(&e, hwnd);
                }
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

fn scan_installed_apps(pinned: &[AppEntry]) -> Vec<AppEntry> {
    let mut apps = pinned.to_vec();
    let mut seen: Vec<String> = apps.iter().map(|a| a.name.to_lowercase()).collect();

    // Always include built-in Light Pie commands first so typing `pieoff`, `pieon`,
    // `Task Manager`, `System Monitor`, or `Settings` works immediately.
    for (name, path, kind) in [
        ("pieoff", "lightpie://off", "Command"),
        ("pieon", "lightpie://on", "Command"),
        ("Task Manager", "lightpie://monitor", "Light Pie"),
        ("System Monitor", "lightpie://monitor", "Light Pie"),
        ("Light Pie Settings", "lightpie://settings", "Light Pie"),
        ("Light Pie Files", "lightpie://files", "Light Pie"),
    ] {
        let lo = name.to_lowercase();
        if !seen.contains(&lo) {
            seen.push(lo);
            apps.push(AppEntry {
                name: name.to_string(),
                path: path.to_string(),
                args: String::new(),
                kind,
            });
        }
    }

    let mut roots = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ap) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(ap).join(r"Microsoft\Windows\Start Menu\Programs"));
    }

    for root in roots {
        collect_lnk_apps(&root, 0, &mut apps, &mut seen);
    }

    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

fn collect_lnk_apps(dir: &Path, depth: u8, out: &mut Vec<AppEntry>, seen: &mut Vec<String>) {
    if depth > 2 || out.len() > 260 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for ent in entries.flatten() {
        let p = ent.path();
        if p.is_dir() {
            collect_lnk_apps(&p, depth + 1, out, seen);
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if ext != "lnk" {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lo = stem.to_lowercase();
        if lo.contains("uninstall") || lo.contains("readme") || lo.contains("help") {
            continue;
        }
        if seen.contains(&lo) {
            continue;
        }
        seen.push(lo);
        out.push(AppEntry {
            name: stem.to_string(),
            path: p.display().to_string(),
            args: String::new(),
            kind: "App",
        });
    }
}

fn scan_recent_files(limit: usize) -> Vec<RecentEntry> {
    let Ok(ap) = std::env::var("APPDATA") else {
        return Vec::new();
    };
    let dir = PathBuf::from(ap).join(r"Microsoft\Windows\Recent");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let now = SystemTime::now();
    let mut items: Vec<(SystemTime, String, String)> = Vec::new();

    for ent in entries.flatten() {
        let p = ent.path();
        if p.is_dir() {
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if ext != "lnk" {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lo = stem.to_lowercase();
        if lo.is_empty()
            || lo.starts_with("desktop")
            || lo.starts_with("ms-")
            || lo.contains("filename=")
            || lo.contains("photosviewer")
            || lo.starts_with("http")
        {
            continue;
        }
        let mtime = ent
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        items.push((mtime, stem.to_string(), p.display().to_string()));
    }

    items.sort_by(|a, b| b.0.cmp(&a.0));
    items
        .into_iter()
        .take(limit)
        .map(|(t, name, path)| RecentEntry {
            name,
            path,
            age: format_age(now, t),
        })
        .collect()
}

fn format_age(now: SystemTime, then: SystemTime) -> String {
    let secs = now.duration_since(then).map(|d| d.as_secs()).unwrap_or(0);
    if secs < 60 {
        "Just now".into()
    } else if secs < 3600 {
        format!("{} m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{} h ago", secs / 3600)
    } else {
        format!("{} d ago", secs / 86_400)
    }
}

fn eval_simple_math(expr: &str) -> Option<String> {
    let clean: String = expr.chars().filter(|c| !c.is_whitespace()).collect();
    for op in ['+', '-', '*', '/'] {
        if let Some(pos) = clean[1..].find(op).map(|p| p + 1) {
            let a: f64 = clean[..pos].parse().ok()?;
            let b: f64 = clean[pos + 1..].parse().ok()?;
            let res = match op {
                '+' => a + b,
                '-' => a - b,
                '*' => a * b,
                '/' if b.abs() > 1e-12 => a / b,
                _ => return None,
            };
            if res.fract().abs() < 1e-9 {
                return Some(format!("{}", res.round() as i64));
            }
            return Some(format!("{res:.4}").trim_end_matches('0').trim_end_matches('.').to_string());
        }
    }
    None
}

fn query_display_user_name() -> String {
    unsafe {
        if let Ok(sec) = LoadLibraryW(w!("secur32.dll"))
            && let Some(p) = GetProcAddress(
                sec,
                windows::core::PCSTR::from_raw(c"GetUserNameExW".as_ptr() as *const u8),
            )
        {
            type GetUserNameExFn = unsafe extern "system" fn(i32, *mut u16, *mut u32) -> u8;
            let f: GetUserNameExFn = std::mem::transmute(p);
            let mut buf = [0u16; 128];
            let mut len = buf.len() as u32;
            // NameDisplay = 3
            if f(3, buf.as_mut_ptr(), &mut len) != 0 && len > 0 {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(len as usize);
                let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    std::env::var("USERNAME").unwrap_or_else(|_| "User".into())
}

fn unpack_xy(lp: LPARAM) -> (i32, i32) {
    let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

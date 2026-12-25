use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, DeleteObject, EndPaint, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, HFONT, HGDIOBJ,
    InvalidateRect, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetWindowLongPtrW, HCURSOR, HTCAPTION, HTCLIENT, IDC_ARROW, IDC_HAND, LoadCursorW,
    PostMessageW, RegisterClassExW, SW_SHOW, SetCursor, SetForegroundWindow, SetWindowLongPtrW,
    ShowWindow, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_PAINT, WM_SETCURSOR, WNDCLASSEXW, WS_EX_APPWINDOW, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, Result as WinResult, w};

use crate::appbar::{apply_acrylic, primary_dpi, primary_monitor_rect};
use crate::canvas::{Canvas, make_font};
use crate::config::{Config, Rgba};
use crate::privileges::SystemStatus;

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const SETTINGS_CLASS: PCWSTR = w!("LightPieSettingsClass");

const LOGICAL_W: f32 = 664.0;
const LOGICAL_H: f32 = 476.0;
const TITLEBAR_H: f32 = 44.0;
const SIDEBAR_W: f32 = 166.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Bar,
    Items,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum SettingAction {
    EnableAdminNow = 1,
    ToggleStartAtBoot = 2,
    ToggleAdminAtBoot = 3,
    ToggleAlwaysOnTop = 4,
    ToggleBlur = 5,
    SetHeight30 = 6,
    SetHeight34 = 7,
    SetHeight38 = 8,
    SetHeight42 = 9,
    Toggle24h = 10,
    ToggleWidgetHome = 11,
    ToggleWidgetActiveWindow = 12,
    ToggleWidgetClock = 13,
    ToggleWidgetMedia = 14,
    ToggleWidgetBluetooth = 15,
    SetBtMax2 = 16,
    SetBtMax4 = 17,
    SetBtMax6 = 18,
    ToggleWidgetWifi = 19,
    ToggleWidgetVolume = 20,
    ToggleWidgetPower = 21,
    ToggleWidgetWorkspaces = 22,
    OpenConfigFile = 23,
    ReloadConfig = 24,
    QuitApp = 25,
}

impl SettingAction {
    pub fn from_usize(v: usize) -> Option<Self> {
        Some(match v {
            1 => Self::EnableAdminNow,
            2 => Self::ToggleStartAtBoot,
            3 => Self::ToggleAdminAtBoot,
            4 => Self::ToggleAlwaysOnTop,
            5 => Self::ToggleBlur,
            6 => Self::SetHeight30,
            7 => Self::SetHeight34,
            8 => Self::SetHeight38,
            9 => Self::SetHeight42,
            10 => Self::Toggle24h,
            11 => Self::ToggleWidgetHome,
            12 => Self::ToggleWidgetActiveWindow,
            13 => Self::ToggleWidgetClock,
            14 => Self::ToggleWidgetMedia,
            15 => Self::ToggleWidgetBluetooth,
            16 => Self::SetBtMax2,
            17 => Self::SetBtMax4,
            18 => Self::SetBtMax6,
            19 => Self::ToggleWidgetWifi,
            20 => Self::ToggleWidgetVolume,
            21 => Self::ToggleWidgetPower,
            22 => Self::ToggleWidgetWorkspaces,
            23 => Self::OpenConfigFile,
            24 => Self::ReloadConfig,
            25 => Self::QuitApp,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Close,
    Tab(SettingsTab),
    Action(SettingAction),
}

#[derive(Debug, Clone, Copy)]
struct HitBox {
    id: Hit,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl HitBox {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

struct FontSet {
    brand: HFONT,
    heading: HFONT,
    section: HFONT,
    ui_med: HFONT,
    ui_semi: HFONT,
    ui_sm: HFONT,
    icon: HFONT,
    icon_sm: HFONT,
    icon_lg: HFONT,
}

impl FontSet {
    fn create(dpi: u32) -> Self {
        let s = dpi.max(96) as f32 / 96.0;
        Self {
            brand: make_font("Segoe UI Variable Text Semibold", 14.0, s, FW_SEMIBOLD.0 as i32),
            heading: make_font("Segoe UI Variable Text Semibold", 17.5, s, FW_SEMIBOLD.0 as i32),
            section: make_font("Segoe UI Variable Text Semibold", 10.5, s, FW_SEMIBOLD.0 as i32),
            ui_med: make_font("Segoe UI Variable Text", 12.0, s, FW_MEDIUM.0 as i32),
            ui_semi: make_font("Segoe UI Variable Text Semibold", 12.0, s, FW_SEMIBOLD.0 as i32),
            ui_sm: make_font("Segoe UI Variable Text", 11.0, s, FW_NORMAL.0 as i32),
            icon: make_font("Segoe Fluent Icons", 14.0, s, FW_NORMAL.0 as i32),
            icon_sm: make_font("Segoe Fluent Icons", 11.5, s, FW_NORMAL.0 as i32),
            icon_lg: make_font("Segoe Fluent Icons", 19.0, s, FW_NORMAL.0 as i32),
        }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.brand,
                self.heading,
                self.section,
                self.ui_med,
                self.ui_semi,
                self.ui_sm,
                self.icon,
                self.icon_sm,
                self.icon_lg,
            ] {
                if !f.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
        }
    }
}

struct SettingsWinState {
    bar_hwnd: HWND,
    action_msg: u32,
    closed_msg: u32,
    cfg: Config,
    sys: SystemStatus,
    tab: SettingsTab,
    hovered: Option<Hit>,
    tracking_mouse: bool,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    canvas: Canvas,
    fonts: FontSet,
    dpi: u32,
    hitboxes: Vec<HitBox>,
}

pub fn register_settings_class() {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(settings_wndproc),
        hInstance: hinst.into(),
        hCursor: cursor,
        lpszClassName: SETTINGS_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
}

pub fn open_or_focus_settings(
    existing: &mut Option<HWND>,
    bar_hwnd: HWND,
    action_msg: u32,
    closed_msg: u32,
    cfg: &Config,
    sys: SystemStatus,
) {
    if let Some(h) = *existing {
        unsafe {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
        }
        sync_settings_window(*existing, cfg, sys);
        return;
    }

    let dpi = primary_dpi().max(96);
    let scale = dpi as f32 / 96.0;
    let phys_w = (LOGICAL_W * scale).round() as i32;
    let phys_h = (LOGICAL_H * scale).round() as i32;
    let mon = primary_monitor_rect();
    let x = mon.left + ((mon.right - mon.left) - phys_w) / 2;
    let y = mon.top + ((mon.bottom - mon.top) - phys_h) / 2;

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            SETTINGS_CLASS,
            w!("Light Pie Settings"),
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

    // Translucent dark glass backdrop matching the status bar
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
        let border_bgr: u32 = 0x003A_3532;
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
    // ABGR 0xBA181514 -> dark frosted translucent glass (#141518BA)
    apply_acrylic(hwnd, true, 0xBA18_1514);

    let Ok(mut state) = SettingsWinState::new(
        bar_hwnd,
        action_msg,
        closed_msg,
        cfg.clone(),
        sys,
        phys_w,
        phys_h,
        dpi,
    ) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    };
    state.render();

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(state)) as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    *existing = Some(hwnd);
}

pub fn sync_settings_window(hwnd_opt: Option<HWND>, cfg: &Config, sys: SystemStatus) {
    let Some(hwnd) = hwnd_opt else { return };
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SettingsWinState;
    if ptr.is_null() {
        return;
    }
    let state = unsafe { &mut *ptr };
    state.cfg = cfg.clone();
    state.sys = sys;
    state.render();
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

impl SettingsWinState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        bar_hwnd: HWND,
        action_msg: u32,
        closed_msg: u32,
        cfg: Config,
        sys: SystemStatus,
        phys_w: i32,
        phys_h: i32,
        dpi: u32,
    ) -> WinResult<Self> {
        let mut canvas = Canvas::new(560, 64)?;
        canvas.ensure_size(phys_w, phys_h)?;
        let cursor_arrow = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let cursor_hand = unsafe { LoadCursorW(None, IDC_HAND).unwrap_or_default() };

        Ok(Self {
            bar_hwnd,
            action_msg,
            closed_msg,
            cfg,
            sys,
            tab: SettingsTab::General,
            hovered: None,
            tracking_mouse: false,
            cursor_arrow,
            cursor_hand,
            canvas,
            fonts: FontSet::create(dpi),
            dpi,
            hitboxes: Vec::with_capacity(48),
        })
    }

    fn hit_test(&self, lx: f32, ly: f32) -> Option<Hit> {
        self.hitboxes
            .iter()
            .rev()
            .find(|h| h.contains(lx, ly))
            .map(|h| h.id)
    }

    fn render(&mut self) {
        let scale = self.dpi.max(96) as f32 / 96.0;
        self.hitboxes.clear();

        // Translucent glass palette over native DWM acrylic blur
        let bg_side = Rgba::from_u32(0x0A0C1258);
        let bg_card = Rgba::from_u32(0xFFFFFF0D);
        let bg_hover = Rgba::from_u32(0xFFFFFF16);
        let border = Rgba::from_u32(0xFFFFFF18);
        let text = Rgba::from_u32(0xF5F7FAFF);
        let muted = Rgba::from_u32(0xA6AEBDFF);
        let accent = Rgba::from_u32(0x4CC2FFFF);
        let accent_txt = Rgba::from_u32(0x080A0FFF);
        let emerald = Rgba::from_u32(0x3CCB7FFF);
        let amber = Rgba::from_u32(0xF5B74FFF);
        let danger = Rgba::from_u32(0xFF6B6BFF);

        // Clear to transparent so DWM acrylic blur fills the window
        self.canvas.clear(0x0000_0000);

        // Translucent sidebar + subtle glass dividers
        self.canvas.fill_rect(0.0, 0.0, SIDEBAR_W, LOGICAL_H, bg_side, scale);
        self.canvas
            .fill_rect(SIDEBAR_W, 0.0, SIDEBAR_W + 1.0, LOGICAL_H, border, scale);
        self.canvas
            .fill_rect(0.0, TITLEBAR_H, LOGICAL_W, TITLEBAR_H + 1.0, border, scale);

        // Titlebar
        self.canvas
            .fill_rounded_rect(18.0, 17.0, 28.0, 27.0, 5.0, accent, scale);
        self.canvas.draw_text(
            "Light Pie",
            self.fonts.brand,
            36.0,
            0.0,
            110.0,
            TITLEBAR_H,
            text,
            false,
            false,
            scale,
        );

        let close_l = LOGICAL_W - 42.0;
        if self.hovered == Some(Hit::Close) {
            self.canvas.fill_rounded_rect(
                close_l,
                8.0,
                LOGICAL_W - 10.0,
                36.0,
                6.0,
                Rgba::from_u32(0xE81123CC),
                scale,
            );
        }
        self.canvas.draw_text(
            "\u{E711}",
            self.fonts.icon_sm,
            close_l,
            8.0,
            32.0,
            28.0,
            text,
            true,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: Hit::Close,
            left: close_l,
            top: 8.0,
            right: LOGICAL_W - 10.0,
            bottom: 36.0,
        });

        let (badge_txt, badge_fg, badge_bg) = if self.sys.is_elevated {
            ("ADMIN", emerald, Rgba::from_u32(0x3CCB7F26))
        } else {
            ("STANDARD", amber, Rgba::from_u32(0xF5B74F26))
        };
        let bw = self.canvas.measure_text(badge_txt, self.fonts.section, scale) + 24.0;
        let bx0 = close_l - bw - 10.0;
        self.canvas
            .fill_rounded_rect(bx0, 12.0, bx0 + bw, 32.0, 10.0, badge_bg, scale);
        self.canvas
            .fill_rounded_rect(bx0 + 8.0, 19.0, bx0 + 14.0, 25.0, 3.0, badge_fg, scale);
        self.canvas.draw_text(
            badge_txt,
            self.fonts.section,
            bx0 + 16.0,
            12.0,
            bw - 20.0,
            20.0,
            badge_fg,
            true,
            false,
            scale,
        );

        // Sidebar tabs
        let tabs = [
            (SettingsTab::General, "\u{E713}", "General"),
            (SettingsTab::Bar, "\u{E771}", "Bar"),
            (SettingsTab::Items, "\u{E74C}", "Items"),
        ];
        let mut ty = TITLEBAR_H + 16.0;
        for (t, icon, label) in tabs {
            let active = self.tab == t;
            let hov = self.hovered == Some(Hit::Tab(t));
            let row_l = 10.0;
            let row_r = SIDEBAR_W - 10.0;
            if active {
                self.canvas.fill_rounded_rect(
                    row_l,
                    ty,
                    row_r,
                    ty + 36.0,
                    7.0,
                    Rgba::from_u32(0xFFFFFF18),
                    scale,
                );
                self.canvas
                    .fill_rounded_rect(row_l + 2.0, ty + 8.0, row_l + 5.0, ty + 28.0, 1.5, accent, scale);
            } else if hov {
                self.canvas
                    .fill_rounded_rect(row_l, ty, row_r, ty + 36.0, 7.0, bg_hover, scale);
            }
            self.canvas.draw_text(
                icon,
                self.fonts.icon,
                row_l + 12.0,
                ty,
                20.0,
                36.0,
                if active { accent } else { muted },
                true,
                false,
                scale,
            );
            self.canvas.draw_text(
                label,
                if active {
                    self.fonts.ui_semi
                } else {
                    self.fonts.ui_med
                },
                row_l + 38.0,
                ty,
                100.0,
                36.0,
                if active { text } else { muted },
                false,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: Hit::Tab(t),
                left: row_l,
                top: ty,
                right: row_r,
                bottom: ty + 36.0,
            });
            ty += 42.0;
        }

        // Bottom sidebar actions
        let foot_y = LOGICAL_H - 86.0;
        self.canvas
            .fill_rect(14.0, foot_y, SIDEBAR_W - 14.0, foot_y + 1.0, border, scale);
        self.draw_button(
            12.0,
            foot_y + 10.0,
            SIDEBAR_W - 12.0,
            foot_y + 38.0,
            Some("\u{E8E5}"),
            "Edit config",
            Hit::Action(SettingAction::OpenConfigFile),
            bg_card,
            border,
            text,
            scale,
        );
        self.draw_button(
            12.0,
            foot_y + 44.0,
            SIDEBAR_W - 12.0,
            foot_y + 72.0,
            Some("\u{E7E8}"),
            "Quit",
            Hit::Action(SettingAction::QuitApp),
            Rgba::from_u32(0xFF6B6B1E),
            Rgba::from_u32(0xFF6B6B44),
            danger,
            scale,
        );

        // Content area
        let cx = SIDEBAR_W + 24.0;
        let cw = LOGICAL_W - SIDEBAR_W - 48.0;
        let cy = TITLEBAR_H + 18.0;

        match self.tab {
            SettingsTab::General => {
                self.canvas.draw_text(
                    "General",
                    self.fonts.heading,
                    cx,
                    cy,
                    cw,
                    24.0,
                    text,
                    false,
                    false,
                    scale,
                );
                self.canvas.draw_text(
                    "Startup, permissions, and fullscreen behavior.",
                    self.fonts.ui_sm,
                    cx,
                    cy + 25.0,
                    cw,
                    16.0,
                    muted,
                    false,
                    false,
                    scale,
                );

                // Admin card
                let c1_y = cy + 54.0;
                let c1_h = 78.0;
                let bcol = if self.sys.is_elevated {
                    Rgba::from_u32(0x3CCB7F50)
                } else {
                    Rgba::from_u32(0xF5B74F50)
                };
                self.canvas
                    .fill_rounded_rect(cx, c1_y, cx + cw, c1_y + c1_h, 9.0, bg_card, scale);
                self.canvas
                    .stroke_rounded_rect(cx, c1_y, cx + cw, c1_y + c1_h, 9.0, 1.0, bcol, scale);

                let (sh_bg, sh_fg) = if self.sys.is_elevated {
                    (Rgba::from_u32(0x3CCB7F28), emerald)
                } else {
                    (Rgba::from_u32(0xF5B74F28), amber)
                };
                self.canvas
                    .fill_rounded_rect(cx + 14.0, c1_y + 18.0, cx + 54.0, c1_y + 58.0, 20.0, sh_bg, scale);
                self.canvas.draw_text(
                    "\u{E83D}",
                    self.fonts.icon_lg,
                    cx + 14.0,
                    c1_y + 18.0,
                    40.0,
                    40.0,
                    sh_fg,
                    true,
                    false,
                    scale,
                );

                let (p_title, p_line1, p_line2) = if self.sys.is_elevated {
                    (
                        "Running as administrator",
                        "Can read elevated window titles and send",
                        "media or system actions over admin apps.",
                    )
                } else {
                    (
                        "Standard permissions",
                        "Allow admin access so Light Pie works over",
                        "elevated apps and starts without UAC.",
                    )
                };
                self.canvas.draw_text(
                    p_title,
                    self.fonts.ui_semi,
                    cx + 66.0,
                    c1_y + 13.0,
                    cw - 205.0,
                    18.0,
                    text,
                    false,
                    true,
                    scale,
                );
                self.canvas.draw_text(
                    p_line1,
                    self.fonts.ui_sm,
                    cx + 66.0,
                    c1_y + 34.0,
                    cw - 205.0,
                    16.0,
                    muted,
                    false,
                    true,
                    scale,
                );
                self.canvas.draw_text(
                    p_line2,
                    self.fonts.ui_sm,
                    cx + 66.0,
                    c1_y + 49.0,
                    cw - 205.0,
                    16.0,
                    muted,
                    false,
                    true,
                    scale,
                );

                if self.sys.is_elevated {
                    self.canvas.fill_rounded_rect(
                        cx + cw - 108.0,
                        c1_y + 24.0,
                        cx + cw - 14.0,
                        c1_y + 54.0,
                        7.0,
                        Rgba::from_u32(0x3CCB7F26),
                        scale,
                    );
                    self.canvas.draw_text(
                        "\u{E73E}",
                        self.fonts.icon_sm,
                        cx + cw - 100.0,
                        c1_y + 24.0,
                        16.0,
                        30.0,
                        emerald,
                        true,
                        false,
                        scale,
                    );
                    self.canvas.draw_text(
                        "Enabled",
                        self.fonts.ui_semi,
                        cx + cw - 80.0,
                        c1_y + 24.0,
                        60.0,
                        30.0,
                        emerald,
                        false,
                        false,
                        scale,
                    );
                } else {
                    self.draw_button(
                        cx + cw - 126.0,
                        c1_y + 23.0,
                        cx + cw - 14.0,
                        c1_y + 55.0,
                        Some("\u{E83D}"),
                        "Run as admin",
                        Hit::Action(SettingAction::EnableAdminNow),
                        accent,
                        accent,
                        accent_txt,
                        scale,
                    );
                }

                // Startup & behavior card
                let list_y = c1_y + c1_h + 18.0;
                let row_h = 56.0;
                self.canvas.fill_rounded_rect(
                    cx,
                    list_y,
                    cx + cw,
                    list_y + row_h * 3.0,
                    9.0,
                    bg_card,
                    scale,
                );
                self.canvas.stroke_rounded_rect(
                    cx,
                    list_y,
                    cx + cw,
                    list_y + row_h * 3.0,
                    9.0,
                    1.0,
                    border,
                    scale,
                );

                self.draw_toggle_row(
                    cx,
                    list_y,
                    cw,
                    row_h,
                    "Start with Windows",
                    "Launch Light Pie automatically when you sign in",
                    self.sys.start_at_boot,
                    Hit::Action(SettingAction::ToggleStartAtBoot),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.canvas.fill_rect(
                    cx + 14.0,
                    list_y + row_h,
                    cx + cw - 14.0,
                    list_y + row_h + 1.0,
                    border,
                    scale,
                );
                self.draw_toggle_row(
                    cx,
                    list_y + row_h,
                    cw,
                    row_h,
                    "Start as administrator",
                    "Launches elevated on login without a UAC prompt",
                    self.sys.admin_at_boot,
                    Hit::Action(SettingAction::ToggleAdminAtBoot),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.canvas.fill_rect(
                    cx + 14.0,
                    list_y + row_h * 2.0,
                    cx + cw - 14.0,
                    list_y + row_h * 2.0 + 1.0,
                    border,
                    scale,
                );
                self.draw_toggle_row(
                    cx,
                    list_y + row_h * 2.0,
                    cw,
                    row_h,
                    "Keep bar on top",
                    "Hides during fullscreen video and games, then returns automatically",
                    self.cfg.bar.always_on_top,
                    Hit::Action(SettingAction::ToggleAlwaysOnTop),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );

                let reload_y = list_y + row_h * 3.0 + 16.0;
                self.draw_button(
                    cx,
                    reload_y,
                    cx + 140.0,
                    reload_y + 34.0,
                    Some("\u{E72C}"),
                    "Reload config",
                    Hit::Action(SettingAction::ReloadConfig),
                    bg_card,
                    border,
                    text,
                    scale,
                );
            }

            SettingsTab::Bar => {
                self.canvas.draw_text(
                    "Bar",
                    self.fonts.heading,
                    cx,
                    cy,
                    cw,
                    24.0,
                    text,
                    false,
                    false,
                    scale,
                );
                self.canvas.draw_text(
                    "Glass blur, size, and clock format.",
                    self.fonts.ui_sm,
                    cx,
                    cy + 25.0,
                    cw,
                    16.0,
                    muted,
                    false,
                    false,
                    scale,
                );

                let list_y = cy + 56.0;
                let row_h = 56.0;
                self.canvas.fill_rounded_rect(
                    cx,
                    list_y,
                    cx + cw,
                    list_y + row_h * 3.0,
                    9.0,
                    bg_card,
                    scale,
                );
                self.canvas.stroke_rounded_rect(
                    cx,
                    list_y,
                    cx + cw,
                    list_y + row_h * 3.0,
                    9.0,
                    1.0,
                    border,
                    scale,
                );

                self.draw_toggle_row(
                    cx,
                    list_y,
                    cw,
                    row_h,
                    "Glass blur",
                    "Translucent backdrop behind the status bar",
                    self.cfg.bar.blur,
                    Hit::Action(SettingAction::ToggleBlur),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.canvas.fill_rect(
                    cx + 14.0,
                    list_y + row_h,
                    cx + cw - 14.0,
                    list_y + row_h + 1.0,
                    border,
                    scale,
                );

                // Bar height selector
                let hy = list_y + row_h;
                self.canvas.draw_text(
                    "Bar height",
                    self.fonts.ui_med,
                    cx + 16.0,
                    hy + 10.0,
                    200.0,
                    18.0,
                    text,
                    false,
                    false,
                    scale,
                );
                self.canvas.draw_text(
                    "Scales automatically with your display DPI",
                    self.fonts.ui_sm,
                    cx + 16.0,
                    hy + 30.0,
                    240.0,
                    16.0,
                    muted,
                    false,
                    false,
                    scale,
                );
                let heights = [
                    (30u32, "30", SettingAction::SetHeight30),
                    (34u32, "34", SettingAction::SetHeight34),
                    (38u32, "38", SettingAction::SetHeight38),
                    (42u32, "42", SettingAction::SetHeight42),
                ];
                let mut sx = cx + cw - 16.0 - 4.0 * 38.0 - 3.0 * 6.0;
                for (val, lbl, act) in heights {
                    let active = self.cfg.bar.height == val;
                    let hit = Hit::Action(act);
                    let bg = if active {
                        accent
                    } else if self.hovered == Some(hit) {
                        Rgba::from_u32(0xFFFFFF22)
                    } else {
                        Rgba::from_u32(0xFFFFFF10)
                    };
                    self.canvas
                        .fill_rounded_rect(sx, hy + 14.0, sx + 38.0, hy + 42.0, 6.0, bg, scale);
                    self.canvas.draw_text(
                        lbl,
                        if active {
                            self.fonts.ui_semi
                        } else {
                            self.fonts.ui_med
                        },
                        sx,
                        hy + 14.0,
                        38.0,
                        28.0,
                        if active { accent_txt } else { text },
                        true,
                        false,
                        scale,
                    );
                    self.hitboxes.push(HitBox {
                        id: hit,
                        left: sx,
                        top: hy + 14.0,
                        right: sx + 38.0,
                        bottom: hy + 42.0,
                    });
                    sx += 44.0;
                }

                self.canvas.fill_rect(
                    cx + 14.0,
                    list_y + row_h * 2.0,
                    cx + cw - 14.0,
                    list_y + row_h * 2.0 + 1.0,
                    border,
                    scale,
                );
                self.draw_toggle_row(
                    cx,
                    list_y + row_h * 2.0,
                    cw,
                    row_h,
                    "24-hour clock",
                    "Click the clock on the bar to toggle the full date",
                    self.cfg.clock.use_24h,
                    Hit::Action(SettingAction::Toggle24h),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
            }

            SettingsTab::Items => {
                self.canvas.draw_text(
                    "Bar Items",
                    self.fonts.heading,
                    cx,
                    cy,
                    cw,
                    24.0,
                    text,
                    false,
                    false,
                    scale,
                );
                self.canvas.draw_text(
                    "Choose what shows on the top bar.",
                    self.fonts.ui_sm,
                    cx,
                    cy + 25.0,
                    cw,
                    16.0,
                    muted,
                    false,
                    false,
                    scale,
                );

                let rows: [(&str, bool, SettingAction); 8] = [
                    ("Start button", self.cfg.widgets.home, SettingAction::ToggleWidgetHome),
                    ("Active window title", self.cfg.widgets.active_window, SettingAction::ToggleWidgetActiveWindow),
                    ("Clock", self.cfg.widgets.clock, SettingAction::ToggleWidgetClock),
                    ("Media controls", self.cfg.widgets.media, SettingAction::ToggleWidgetMedia),
                    ("Bluetooth devices", self.cfg.widgets.bluetooth, SettingAction::ToggleWidgetBluetooth),
                    ("Wi-Fi", self.cfg.widgets.wifi, SettingAction::ToggleWidgetWifi),
                    ("Volume", self.cfg.widgets.volume, SettingAction::ToggleWidgetVolume),
                    ("Workspace switcher", self.cfg.widgets.virtual_desktops, SettingAction::ToggleWidgetWorkspaces),
                ];

                let list_y = cy + 50.0;
                let row_h = 36.0;
                let total_h = row_h * rows.len() as f32;
                self.canvas.fill_rounded_rect(
                    cx,
                    list_y,
                    cx + cw,
                    list_y + total_h,
                    9.0,
                    bg_card,
                    scale,
                );
                self.canvas.stroke_rounded_rect(
                    cx,
                    list_y,
                    cx + cw,
                    list_y + total_h,
                    9.0,
                    1.0,
                    border,
                    scale,
                );

                for (i, (label, on, act)) in rows.into_iter().enumerate() {
                    let ry = list_y + i as f32 * row_h;
                    if i > 0 {
                        self.canvas
                            .fill_rect(cx + 14.0, ry, cx + cw - 14.0, ry + 1.0, border, scale);
                    }
                    let hit = Hit::Action(act);
                    if self.hovered == Some(hit) {
                        self.canvas.fill_rounded_rect(
                            cx + 3.0,
                            ry + 2.0,
                            cx + cw - 3.0,
                            ry + row_h - 2.0,
                            6.0,
                            bg_hover,
                            scale,
                        );
                    }
                    self.canvas.draw_text(
                        label,
                        self.fonts.ui_med,
                        cx + 16.0,
                        ry,
                        cw - 90.0,
                        row_h,
                        text,
                        false,
                        true,
                        scale,
                    );
                    self.draw_switch(cx + cw - 54.0, ry + (row_h - 20.0) * 0.5, on, accent, scale);
                    self.hitboxes.push(HitBox {
                        id: hit,
                        left: cx,
                        top: ry,
                        right: cx + cw,
                        bottom: ry + row_h,
                    });
                }

                // Max Bluetooth icons
                let bt_y = list_y + total_h + 12.0;
                self.canvas
                    .fill_rounded_rect(cx, bt_y, cx + cw, bt_y + 42.0, 9.0, bg_card, scale);
                self.canvas
                    .stroke_rounded_rect(cx, bt_y, cx + cw, bt_y + 42.0, 9.0, 1.0, border, scale);
                self.canvas.draw_text(
                    "Max Bluetooth icons",
                    self.fonts.ui_med,
                    cx + 16.0,
                    bt_y,
                    220.0,
                    42.0,
                    text,
                    false,
                    false,
                    scale,
                );
                let opts = [
                    (2usize, "2", SettingAction::SetBtMax2),
                    (4usize, "4", SettingAction::SetBtMax4),
                    (6usize, "6", SettingAction::SetBtMax6),
                ];
                let mut bx = cx + cw - 16.0 - 3.0 * 36.0 - 2.0 * 6.0;
                for (val, lbl, act) in opts {
                    let active = self.cfg.widgets.bluetooth_max_icons == val;
                    let hit = Hit::Action(act);
                    let bg = if active {
                        accent
                    } else if self.hovered == Some(hit) {
                        Rgba::from_u32(0xFFFFFF22)
                    } else {
                        Rgba::from_u32(0xFFFFFF10)
                    };
                    self.canvas
                        .fill_rounded_rect(bx, bt_y + 8.0, bx + 36.0, bt_y + 34.0, 6.0, bg, scale);
                    self.canvas.draw_text(
                        lbl,
                        if active {
                            self.fonts.ui_semi
                        } else {
                            self.fonts.ui_med
                        },
                        bx,
                        bt_y + 8.0,
                        36.0,
                        26.0,
                        if active { accent_txt } else { text },
                        true,
                        false,
                        scale,
                    );
                    self.hitboxes.push(HitBox {
                        id: hit,
                        left: bx,
                        top: bt_y + 8.0,
                        right: bx + 36.0,
                        bottom: bt_y + 34.0,
                    });
                    bx += 42.0;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_toggle_row(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        title: &str,
        desc: &str,
        on: bool,
        hit: Hit,
        text: Rgba,
        muted: Rgba,
        accent: Rgba,
        bg_hover: Rgba,
        scale: f32,
    ) {
        if self.hovered == Some(hit) {
            self.canvas
                .fill_rounded_rect(x + 3.0, y + 3.0, x + w - 3.0, y + h - 3.0, 6.0, bg_hover, scale);
        }
        self.canvas.draw_text(
            title,
            self.fonts.ui_med,
            x + 16.0,
            y + 10.0,
            w - 84.0,
            18.0,
            text,
            false,
            true,
            scale,
        );
        self.canvas.draw_text(
            desc,
            self.fonts.ui_sm,
            x + 16.0,
            y + 30.0,
            w - 84.0,
            16.0,
            muted,
            false,
            true,
            scale,
        );
        self.draw_switch(x + w - 54.0, y + (h - 20.0) * 0.5, on, accent, scale);
        self.hitboxes.push(HitBox {
            id: hit,
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        });
    }

    fn draw_switch(&mut self, x: f32, y: f32, on: bool, accent: Rgba, scale: f32) {
        let w = 38.0;
        let h = 20.0;
        let track = if on {
            accent
        } else {
            Rgba::from_u32(0xFFFFFF26)
        };
        self.canvas
            .fill_rounded_rect(x, y, x + w, y + h, 10.0, track, scale);
        let knob_x = if on { x + w - 17.0 } else { x + 3.0 };
        let knob_col = if on {
            Rgba::from_u32(0x080A0FFF)
        } else {
            Rgba::from_u32(0xDCE0EAFF)
        };
        self.canvas
            .fill_rounded_rect(knob_x, y + 3.0, knob_x + 14.0, y + 17.0, 7.0, knob_col, scale);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_button(
        &mut self,
        l: f32,
        t: f32,
        r: f32,
        b: f32,
        icon: Option<&str>,
        label: &str,
        hit: Hit,
        bg: Rgba,
        border: Rgba,
        fg: Rgba,
        scale: f32,
    ) {
        let hov = self.hovered == Some(hit);
        let fill = if hov {
            Rgba {
                r: bg.r.saturating_add(16),
                g: bg.g.saturating_add(16),
                b: bg.b.saturating_add(16),
                a: bg.a.saturating_add(24),
            }
        } else {
            bg
        };
        self.canvas
            .fill_rounded_rect(l, t, r, b, 7.0, fill, scale);
        if border != bg {
            self.canvas
                .stroke_rounded_rect(l, t, r, b, 7.0, 1.0, border, scale);
        }
        let bw = r - l;
        let bh = b - t;
        if let Some(ic) = icon {
            let tw = self.canvas.measure_text(label, self.fonts.ui_semi, scale);
            let content_w = 14.0 + 6.0 + tw;
            let sx = l + ((bw - content_w) * 0.5).max(8.0);
            self.canvas
                .draw_text(ic, self.fonts.icon_sm, sx, t, 14.0, bh, fg, true, false, scale);
            self.canvas.draw_text(
                label,
                self.fonts.ui_semi,
                sx + 20.0,
                t,
                tw + 4.0,
                bh,
                fg,
                false,
                false,
                scale,
            );
        } else {
            self.canvas
                .draw_text(label, self.fonts.ui_semi, l, t, bw, bh, fg, true, false, scale);
        }
        self.hitboxes.push(HitBox {
            id: hit,
            left: l,
            top: t,
            right: r,
            bottom: b,
        });
    }
}

unsafe extern "system" fn settings_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SettingsWinState;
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
            if ly >= 0.0 && ly <= TITLEBAR_H && state.hit_test(lx, ly).is_none() {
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
            state.tracking_mouse = false;
            if state.hovered.is_some() {
                state.hovered = None;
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
                    Hit::Close => unsafe {
                        let _ = DestroyWindow(hwnd);
                    },
                    Hit::Tab(t) => {
                        if state.tab != t {
                            state.tab = t;
                            state.hovered = None;
                            state.render();
                            unsafe {
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                        }
                    }
                    Hit::Action(act) => unsafe {
                        let _ = PostMessageW(
                            Some(state.bar_hwnd),
                            state.action_msg,
                            WPARAM(act as usize),
                            LPARAM(0),
                        );
                    },
                }
            }
            LRESULT(0)
        }

        WM_KEYDOWN => {
            if VIRTUAL_KEY(wparam.0 as u16) == VK_ESCAPE {
                unsafe {
                    let _ = DestroyWindow(hwnd);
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

fn unpack_xy(lp: LPARAM) -> (i32, i32) {
    let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

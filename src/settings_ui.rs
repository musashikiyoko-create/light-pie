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
    BringWindowToTop, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GWLP_USERDATA, GetWindowLongPtrW, HCURSOR, HTCAPTION, HTCLIENT, HWND_NOTOPMOST, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, LoadCursorW, LoadIconW, PostMessageW, RegisterClassExW, SW_SHOW, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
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
const LOGICAL_H: f32 = 486.0;
const TITLEBAR_H: f32 = 40.0;
const SIDEBAR_W: f32 = 164.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Bar,
    Dock,
    Monitor,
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
    ToggleWidgetBattery = 39,
    OpenConfigFile = 23,
    ReloadConfig = 24,
    QuitApp = 25,
    ToggleDockEnabled = 26,
    ToggleDockMagnify = 27,
    ToggleDockAutoHide = 28,
    ToggleHideTaskbar = 29,
    SetDockSize36 = 30,
    SetDockSize40 = 31,
    SetDockSize46 = 32,
    ToggleMonitorWidget = 33,
    ToggleReplaceTaskmgr = 34,
    OpenSystemMonitor = 35,
    ResetWidgetPosition = 36,
    ToggleDockLeftIsland = 37,
    ToggleDefaultFiles = 38,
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
            39 => Self::ToggleWidgetBattery,
            23 => Self::OpenConfigFile,
            24 => Self::ReloadConfig,
            25 => Self::QuitApp,
            26 => Self::ToggleDockEnabled,
            27 => Self::ToggleDockMagnify,
            28 => Self::ToggleDockAutoHide,
            29 => Self::ToggleHideTaskbar,
            30 => Self::SetDockSize36,
            31 => Self::SetDockSize40,
            32 => Self::SetDockSize46,
            33 => Self::ToggleMonitorWidget,
            34 => Self::ToggleReplaceTaskmgr,
            35 => Self::OpenSystemMonitor,
            36 => Self::ResetWidgetPosition,
            37 => Self::ToggleDockLeftIsland,
            38 => Self::ToggleDefaultFiles,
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
    title: HFONT,
    heading: HFONT,
    ui_med: HFONT,
    ui_semi: HFONT,
    ui_sm: HFONT,
    icon: HFONT,
    icon_sm: HFONT,
}

impl FontSet {
    fn create(dpi: u32) -> Self {
        let s = dpi.max(96) as f32 / 96.0;
        Self {
            title: make_font("Segoe UI Variable Text", 13.0, s, FW_MEDIUM.0 as i32),
            heading: make_font("Segoe UI Variable Text Semibold", 16.5, s, FW_SEMIBOLD.0 as i32),
            ui_med: make_font("Segoe UI Variable Text", 12.0, s, FW_MEDIUM.0 as i32),
            ui_semi: make_font("Segoe UI Variable Text Semibold", 12.0, s, FW_SEMIBOLD.0 as i32),
            ui_sm: make_font("Segoe UI Variable Text", 11.0, s, FW_NORMAL.0 as i32),
            icon: make_font("Segoe Fluent Icons", 14.0, s, FW_NORMAL.0 as i32),
            icon_sm: make_font("Segoe Fluent Icons", 11.5, s, FW_NORMAL.0 as i32),
        }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.title,
                self.heading,
                self.ui_med,
                self.ui_semi,
                self.ui_sm,
                self.icon,
                self.icon_sm,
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
    let app_icon = unsafe { LoadIconW(Some(hinst.into()), PCWSTR(1 as *const u16)).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(settings_wndproc),
        hInstance: hinst.into(),
        hIcon: app_icon,
        hIconSm: app_icon,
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
        bring_settings_to_front(h);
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
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
    // Matches RustyFiles look.json dark neutral frosted glass
    apply_acrylic(hwnd, true, 0xCC18_181A);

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
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    bring_settings_to_front(hwnd);
    *existing = Some(hwnd);
}

fn bring_settings_to_front(hwnd: HWND) {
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

        // Neutral dark glass palette matching RustyFiles look.json + Argus (no dots, no badges)
        let bg_side = Rgba::from_u32(0x14141664);
        let bg_row = Rgba::from_u32(0xFFFFFF0A);
        let bg_hover = Rgba::from_u32(0xFFFFFF12);
        let bg_sel = Rgba::from_u32(0xFFFFFF18);
        let divider = Rgba::from_u32(0xFFFFFF14);
        let text = Rgba::from_u32(0xFFFFFFF0);
        let muted = Rgba::from_u32(0xFFFFFF9E);
        let accent = Rgba::from_u32(0x4CC2FFFF);
        let accent_txt = Rgba::from_u32(0x000000E6);
        let danger = Rgba::from_u32(0xFF99A4FF);

        self.canvas.clear(0x0000_0000);

        self.canvas
            .fill_rect(0.0, 0.0, SIDEBAR_W, LOGICAL_H, bg_side, scale);
        self.canvas
            .fill_rect(SIDEBAR_W, 0.0, SIDEBAR_W + 1.0, LOGICAL_H, divider, scale);
        self.canvas
            .fill_rect(0.0, TITLEBAR_H, LOGICAL_W, TITLEBAR_H + 1.0, divider, scale);

        // Plain titlebar (no colored dot, no status pill badge)
        self.canvas.draw_text(
            "Light Pie",
            self.fonts.title,
            16.0,
            0.0,
            140.0,
            TITLEBAR_H,
            text,
            false,
            false,
            scale,
        );

        let close_l = LOGICAL_W - 42.0;
        if self.hovered == Some(Hit::Close) {
            self.canvas.fill_rect(
                close_l,
                0.0,
                LOGICAL_W,
                TITLEBAR_H,
                Rgba::from_u32(0xC42B1CFF),
                scale,
            );
        }
        self.canvas.draw_text(
            "\u{E711}",
            self.fonts.icon_sm,
            close_l,
            0.0,
            42.0,
            TITLEBAR_H,
            text,
            true,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: Hit::Close,
            left: close_l,
            top: 0.0,
            right: LOGICAL_W,
            bottom: TITLEBAR_H,
        });

        // Clean sidebar navigation (subtle selection fill, no vertical colored stripe)
        let tabs = [
            (SettingsTab::General, "\u{E713}", "General"),
            (SettingsTab::Bar, "\u{E771}", "Bar"),
            (SettingsTab::Dock, "\u{E737}", "Dock"),
            (SettingsTab::Monitor, "\u{E9D9}", "Monitor"),
            (SettingsTab::Items, "\u{E74C}", "Bar Items"),
        ];
        let mut ty = TITLEBAR_H + 12.0;
        for (t, icon, label) in tabs {
            let active = self.tab == t;
            let hov = self.hovered == Some(Hit::Tab(t));
            let row_l = 8.0;
            let row_r = SIDEBAR_W - 8.0;
            if active {
                self.canvas
                    .fill_rounded_rect(row_l, ty, row_r, ty + 34.0, 6.0, bg_sel, scale);
            } else if hov {
                self.canvas
                    .fill_rounded_rect(row_l, ty, row_r, ty + 34.0, 6.0, bg_hover, scale);
            }
            self.canvas.draw_text(
                icon,
                self.fonts.icon,
                row_l + 10.0,
                ty,
                20.0,
                34.0,
                if active { text } else { muted },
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
                row_l + 36.0,
                ty,
                104.0,
                34.0,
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
                bottom: ty + 34.0,
            });
            ty += 38.0;
        }

        // Bottom sidebar utilities
        let foot_y = LOGICAL_H - 82.0;
        self.canvas
            .fill_rect(12.0, foot_y, SIDEBAR_W - 12.0, foot_y + 1.0, divider, scale);
        self.draw_button(
            10.0,
            foot_y + 10.0,
            SIDEBAR_W - 10.0,
            foot_y + 36.0,
            "Open config",
            Hit::Action(SettingAction::OpenConfigFile),
            bg_row,
            divider,
            text,
            scale,
        );
        self.draw_button(
            10.0,
            foot_y + 42.0,
            SIDEBAR_W - 10.0,
            foot_y + 68.0,
            "Quit",
            Hit::Action(SettingAction::QuitApp),
            bg_row,
            divider,
            danger,
            scale,
        );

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

                let list_y = cy + 34.0;
                let row_h = 52.0;
                self.draw_list_frame(cx, list_y, cw, row_h * 5.0, bg_row, divider, scale);

                // Row 0: Administrator privileges (plain row, no shield hero card)
                self.canvas.draw_text(
                    "Administrator",
                    self.fonts.ui_med,
                    cx + 14.0,
                    list_y + 10.0,
                    220.0,
                    18.0,
                    text,
                    false,
                    false,
                    scale,
                );
                self.canvas.draw_text(
                    if self.sys.is_elevated {
                        "Running elevated"
                    } else {
                        "Needed for admin windows and Task Manager hook"
                    },
                    self.fonts.ui_sm,
                    cx + 14.0,
                    list_y + 29.0,
                    cw - 140.0,
                    16.0,
                    muted,
                    false,
                    true,
                    scale,
                );
                if self.sys.is_elevated {
                    self.canvas.draw_text(
                        "Active",
                        self.fonts.ui_sm,
                        cx + cw - 70.0,
                        list_y,
                        56.0,
                        row_h,
                        muted,
                        true,
                        false,
                        scale,
                    );
                } else {
                    self.draw_button(
                        cx + cw - 122.0,
                        list_y + 13.0,
                        cx + cw - 14.0,
                        list_y + 41.0,
                        "Restart admin",
                        Hit::Action(SettingAction::EnableAdminNow),
                        bg_sel,
                        divider,
                        text,
                        scale,
                    );
                }

                self.draw_divider(cx, list_y + row_h, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h,
                    cw,
                    row_h,
                    "Start with Windows",
                    "Launch automatically at sign-in",
                    self.sys.start_at_boot,
                    Hit::Action(SettingAction::ToggleStartAtBoot),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.draw_divider(cx, list_y + row_h * 2.0, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h * 2.0,
                    cw,
                    row_h,
                    "Start elevated",
                    "Skip the UAC prompt on login",
                    self.sys.admin_at_boot,
                    Hit::Action(SettingAction::ToggleAdminAtBoot),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.draw_divider(cx, list_y + row_h * 3.0, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h * 3.0,
                    cw,
                    row_h,
                    "Default file manager (Win+E)",
                    "Open folders in Light Pie Files instead of Explorer",
                    self.sys.files_default,
                    Hit::Action(SettingAction::ToggleDefaultFiles),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.draw_divider(cx, list_y + row_h * 4.0, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h * 4.0,
                    cw,
                    row_h,
                    "Keep bar on top",
                    "Auto-hides in fullscreen",
                    self.cfg.bar.always_on_top,
                    Hit::Action(SettingAction::ToggleAlwaysOnTop),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );

                let reload_y = list_y + row_h * 5.0 + 14.0;
                self.draw_button(
                    cx,
                    reload_y,
                    cx + 124.0,
                    reload_y + 32.0,
                    "Reload config",
                    Hit::Action(SettingAction::ReloadConfig),
                    bg_row,
                    divider,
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

                let list_y = cy + 36.0;
                let row_h = 54.0;
                self.draw_list_frame(cx, list_y, cw, row_h * 3.0, bg_row, divider, scale);

                self.draw_toggle_row(
                    cx,
                    list_y,
                    cw,
                    row_h,
                    "Translucent blur",
                    "Acrylic backdrop behind the top bar",
                    self.cfg.bar.blur,
                    Hit::Action(SettingAction::ToggleBlur),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.draw_divider(cx, list_y + row_h, cw, divider, scale);

                let hy = list_y + row_h;
                self.canvas.draw_text(
                    "Height",
                    self.fonts.ui_med,
                    cx + 14.0,
                    hy,
                    140.0,
                    row_h,
                    text,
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
                let mut sx = cx + cw - 14.0 - 4.0 * 38.0 - 3.0 * 6.0;
                for (val, lbl, act) in heights {
                    self.draw_segment_btn(
                        sx,
                        hy + 13.0,
                        38.0,
                        28.0,
                        lbl,
                        self.cfg.bar.height == val,
                        Hit::Action(act),
                        accent,
                        accent_txt,
                        text,
                        scale,
                    );
                    sx += 44.0;
                }

                self.draw_divider(cx, list_y + row_h * 2.0, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h * 2.0,
                    cw,
                    row_h,
                    "24-hour clock",
                    "Click clock to show date",
                    self.cfg.clock.use_24h,
                    Hit::Action(SettingAction::Toggle24h),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
            }

            SettingsTab::Dock => {
                self.canvas.draw_text(
                    "Dock",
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

                let list_y = cy + 36.0;
                let row_h = 52.0;
                self.draw_list_frame(cx, list_y, cw, row_h * 5.0, bg_row, divider, scale);

                self.draw_toggle_row(
                    cx,
                    list_y,
                    cw,
                    row_h,
                    "Show bottom dock",
                    "Pinned and open apps at the bottom",
                    self.cfg.dock.enabled,
                    Hit::Action(SettingAction::ToggleDockEnabled),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.draw_divider(cx, list_y + row_h, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h,
                    cw,
                    row_h,
                    "Start and search island",
                    "Bottom-left Start button and search launcher",
                    self.cfg.dock.show_left_island,
                    Hit::Action(SettingAction::ToggleDockLeftIsland),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.draw_divider(cx, list_y + row_h * 2.0, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h * 2.0,
                    cw,
                    row_h,
                    "Magnify on hover",
                    "Scale icons under the cursor",
                    self.cfg.dock.magnify,
                    Hit::Action(SettingAction::ToggleDockMagnify),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.draw_divider(cx, list_y + row_h * 3.0, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h * 3.0,
                    cw,
                    row_h,
                    "Auto-hide dock",
                    "Reveal when touching the bottom edge",
                    self.cfg.dock.auto_hide,
                    Hit::Action(SettingAction::ToggleDockAutoHide),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.draw_divider(cx, list_y + row_h * 4.0, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h * 4.0,
                    cw,
                    row_h,
                    "Hide Windows taskbar",
                    "Restored automatically on exit",
                    self.cfg.dock.hide_windows_taskbar,
                    Hit::Action(SettingAction::ToggleHideTaskbar),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );

                let sz_y = list_y + row_h * 5.0 + 12.0;
                self.draw_list_frame(cx, sz_y, cw, 44.0, bg_row, divider, scale);
                self.canvas.draw_text(
                    "Icon size",
                    self.fonts.ui_med,
                    cx + 14.0,
                    sz_y,
                    160.0,
                    44.0,
                    text,
                    false,
                    false,
                    scale,
                );
                let sizes = [
                    (36u32, "Small", SettingAction::SetDockSize36),
                    (40u32, "Medium", SettingAction::SetDockSize40),
                    (46u32, "Large", SettingAction::SetDockSize46),
                ];
                let mut sx = cx + cw - 14.0 - 3.0 * 64.0 - 2.0 * 6.0;
                for (val, lbl, act) in sizes {
                    self.draw_segment_btn(
                        sx,
                        sz_y + 8.0,
                        64.0,
                        28.0,
                        lbl,
                        self.cfg.dock.icon_size == val,
                        Hit::Action(act),
                        accent,
                        accent_txt,
                        text,
                        scale,
                    );
                    sx += 70.0;
                }
            }

            SettingsTab::Monitor => {
                self.canvas.draw_text(
                    "Monitor",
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

                let list_y = cy + 36.0;
                let row_h = 54.0;
                self.draw_list_frame(cx, list_y, cw, row_h * 2.0, bg_row, divider, scale);

                self.draw_toggle_row(
                    cx,
                    list_y,
                    cw,
                    row_h,
                    "Desktop monitor strip",
                    "CPU, memory, and GPU gauges; hides in fullscreen",
                    self.cfg.monitor.show_widget,
                    Hit::Action(SettingAction::ToggleMonitorWidget),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );
                self.draw_divider(cx, list_y + row_h, cw, divider, scale);
                self.draw_toggle_row(
                    cx,
                    list_y + row_h,
                    cw,
                    row_h,
                    "Replace Task Manager",
                    "Intercept Ctrl+Shift+Esc",
                    self.sys.taskmgr_replaced,
                    Hit::Action(SettingAction::ToggleReplaceTaskmgr),
                    text,
                    muted,
                    accent,
                    bg_hover,
                    scale,
                );

                let btn_y = list_y + row_h * 2.0 + 16.0;
                self.draw_button(
                    cx,
                    btn_y,
                    cx + 156.0,
                    btn_y + 32.0,
                    "Open System Monitor",
                    Hit::Action(SettingAction::OpenSystemMonitor),
                    bg_sel,
                    divider,
                    text,
                    scale,
                );
                self.draw_button(
                    cx + 166.0,
                    btn_y,
                    cx + 312.0,
                    btn_y + 32.0,
                    "Reset strip position",
                    Hit::Action(SettingAction::ResetWidgetPosition),
                    bg_row,
                    divider,
                    text,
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

                let rows: [(&str, bool, SettingAction); 9] = [
                    ("Start button", self.cfg.widgets.home, SettingAction::ToggleWidgetHome),
                    ("Active window", self.cfg.widgets.active_window, SettingAction::ToggleWidgetActiveWindow),
                    ("Clock", self.cfg.widgets.clock, SettingAction::ToggleWidgetClock),
                    ("Media controls", self.cfg.widgets.media, SettingAction::ToggleWidgetMedia),
                    ("Bluetooth devices", self.cfg.widgets.bluetooth, SettingAction::ToggleWidgetBluetooth),
                    ("Wi-Fi", self.cfg.widgets.wifi, SettingAction::ToggleWidgetWifi),
                    ("Volume", self.cfg.widgets.volume, SettingAction::ToggleWidgetVolume),
                    ("Battery", self.cfg.widgets.battery, SettingAction::ToggleWidgetBattery),
                    ("Workspaces", self.cfg.widgets.virtual_desktops, SettingAction::ToggleWidgetWorkspaces),
                ];

                let list_y = cy + 36.0;
                let row_h = 37.0;
                let total_h = row_h * rows.len() as f32;
                self.draw_list_frame(cx, list_y, cw, total_h, bg_row, divider, scale);

                for (i, (label, on, act)) in rows.into_iter().enumerate() {
                    let ry = list_y + i as f32 * row_h;
                    if i > 0 {
                        self.draw_divider(cx, ry, cw, divider, scale);
                    }
                    let hit = Hit::Action(act);
                    if self.hovered == Some(hit) {
                        self.canvas.fill_rounded_rect(
                            cx + 2.0,
                            ry + 2.0,
                            cx + cw - 2.0,
                            ry + row_h - 2.0,
                            5.0,
                            bg_hover,
                            scale,
                        );
                    }
                    self.canvas.draw_text(
                        label,
                        self.fonts.ui_med,
                        cx + 14.0,
                        ry,
                        cw - 84.0,
                        row_h,
                        text,
                        false,
                        true,
                        scale,
                    );
                    self.draw_switch(cx + cw - 52.0, ry + (row_h - 19.0) * 0.5, on, accent, scale);
                    self.hitboxes.push(HitBox {
                        id: hit,
                        left: cx,
                        top: ry,
                        right: cx + cw,
                        bottom: ry + row_h,
                    });
                }

                let bt_y = list_y + total_h + 12.0;
                self.draw_list_frame(cx, bt_y, cw, 42.0, bg_row, divider, scale);
                self.canvas.draw_text(
                    "Max Bluetooth icons",
                    self.fonts.ui_med,
                    cx + 14.0,
                    bt_y,
                    200.0,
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
                let mut bx = cx + cw - 14.0 - 3.0 * 36.0 - 2.0 * 6.0;
                for (val, lbl, act) in opts {
                    self.draw_segment_btn(
                        bx,
                        bt_y + 8.0,
                        36.0,
                        26.0,
                        lbl,
                        self.cfg.widgets.bluetooth_max_icons == val,
                        Hit::Action(act),
                        accent,
                        accent_txt,
                        text,
                        scale,
                    );
                    bx += 42.0;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_list_frame(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        bg: Rgba,
        border: Rgba,
        scale: f32,
    ) {
        self.canvas
            .fill_rounded_rect(x, y, x + w, y + h, 7.0, bg, scale);
        self.canvas
            .stroke_rounded_rect(x, y, x + w, y + h, 7.0, 1.0, border, scale);
    }

    fn draw_divider(&mut self, x: f32, y: f32, w: f32, col: Rgba, scale: f32) {
        self.canvas
            .fill_rect(x + 12.0, y, x + w - 12.0, y + 1.0, col, scale);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_segment_btn(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        lbl: &str,
        active: bool,
        hit: Hit,
        accent: Rgba,
        accent_txt: Rgba,
        text: Rgba,
        scale: f32,
    ) {
        let bg = if active {
            accent
        } else if self.hovered == Some(hit) {
            Rgba::from_u32(0xFFFFFF20)
        } else {
            Rgba::from_u32(0xFFFFFF0E)
        };
        self.canvas
            .fill_rounded_rect(x, y, x + w, y + h, 5.0, bg, scale);
        self.canvas.draw_text(
            lbl,
            if active {
                self.fonts.ui_semi
            } else {
                self.fonts.ui_med
            },
            x,
            y,
            w,
            h,
            if active { accent_txt } else { text },
            true,
            false,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: hit,
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        });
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
            self.canvas.fill_rounded_rect(
                x + 2.0,
                y + 2.0,
                x + w - 2.0,
                y + h - 2.0,
                5.0,
                bg_hover,
                scale,
            );
        }
        self.canvas.draw_text(
            title,
            self.fonts.ui_med,
            x + 14.0,
            y + 9.0,
            w - 80.0,
            18.0,
            text,
            false,
            true,
            scale,
        );
        self.canvas.draw_text(
            desc,
            self.fonts.ui_sm,
            x + 14.0,
            y + 28.0,
            w - 80.0,
            16.0,
            muted,
            false,
            true,
            scale,
        );
        self.draw_switch(x + w - 52.0, y + (h - 19.0) * 0.5, on, accent, scale);
        self.hitboxes.push(HitBox {
            id: hit,
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        });
    }

    fn draw_switch(&mut self, x: f32, y: f32, on: bool, accent: Rgba, scale: f32) {
        let w = 36.0;
        let h = 19.0;
        let track = if on {
            accent
        } else {
            Rgba::from_u32(0xFFFFFF26)
        };
        self.canvas
            .fill_rounded_rect(x, y, x + w, y + h, 9.5, track, scale);
        let knob_x = if on { x + w - 16.0 } else { x + 3.0 };
        let knob_col = if on {
            Rgba::from_u32(0x0A0A0CFF)
        } else {
            Rgba::from_u32(0xE0E0E5FF)
        };
        self.canvas
            .fill_rounded_rect(knob_x, y + 3.0, knob_x + 13.0, y + 16.0, 6.5, knob_col, scale);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_button(
        &mut self,
        l: f32,
        t: f32,
        r: f32,
        b: f32,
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
                a: bg.a.saturating_add(20),
            }
        } else {
            bg
        };
        self.canvas
            .fill_rounded_rect(l, t, r, b, 5.0, fill, scale);
        if border != bg {
            self.canvas
                .stroke_rounded_rect(l, t, r, b, 5.0, 1.0, border, scale);
        }
        self.canvas.draw_text(
            label,
            self.fonts.ui_med,
            l,
            t,
            r - l,
            b - t,
            fg,
            true,
            false,
            scale,
        );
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

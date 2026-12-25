#![windows_subsystem = "windows"]

mod appbar;
mod canvas;
mod config;
mod privileges;
mod settings_ui;
mod ui;
mod widgets;

use std::io::Write;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::{ABN_FULLSCREENAPP, ABN_POSCHANGED};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DBT_DEVTYP_DEVICEINTERFACE,
    DEV_BROADCAST_DEVICEINTERFACE_W, DEVICE_NOTIFY_ALL_INTERFACE_CLASSES,
    DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EVENT_OBJECT_NAMECHANGE, EVENT_SYSTEM_FOREGROUND, FindWindowW, GWLP_USERDATA,
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, HCURSOR, HDEVNOTIFY, HTCLIENT,
    IDC_ARROW, IDC_HAND, IsWindowVisible, KillTimer, LoadCursorW, MA_NOACTIVATE, MSG,
    OBJID_WINDOW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterDeviceNotificationW,
    SetCursor, SetTimer, SetWindowLongPtrW, TranslateMessage, UnregisterDeviceNotification,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST,
    WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::w;

use crate::appbar::{APPBAR_CALLBACK_MSG, AppBarState, primary_monitor_rect};
use crate::config::{Config, ResolvedTheme, config_path, load_config, save_config};
use crate::privileges::SystemStatus;
use crate::settings_ui::{
    SettingAction, open_or_focus_settings, register_settings_class, sync_settings_window,
};
use crate::ui::{BarModel, HitId, Renderer};
use crate::widgets::media::{MediaCommand, MediaController};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_LP_ACTIVE_WINDOW: u32 = WM_APP + 1;
const WM_LP_DESKTOPS: u32 = WM_APP + 2;
const WM_LP_VOLUME: u32 = WM_APP + 3;
const WM_LP_MEDIA: u32 = WM_APP + 4;
const WM_LP_NETWORK: u32 = WM_APP + 5;
const WM_LP_OPEN_SETTINGS: u32 = WM_APP + 6;
const WM_LP_SETTING_ACTION: u32 = WM_APP + 7;
const WM_LP_SETTINGS_CLOSED: u32 = WM_APP + 8;

const TIMER_CLOCK: usize = 1;
const TIMER_TRIM_WS: usize = 2;
const TIMER_BT_REFRESH: usize = 3;
const TIMER_FULLSCREEN_WATCH: usize = 4;

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

struct AppState {
    hwnd: HWND,
    cfg: Config,
    theme: ResolvedTheme,
    sys: SystemStatus,
    appbar: AppBarState,
    renderer: Renderer,
    model: BarModel,
    media_ctrl: MediaController,
    settings_hwnd: Option<HWND>,
    tracking_mouse: bool,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    hook_fg: HWINEVENTHOOK,
    hook_name: HWINEVENTHOOK,
    dev_notify: HDEVNOTIFY,
}

impl AppState {
    fn redraw(&mut self) {
        let _ = self
            .renderer
            .ensure_surface(self.appbar.width, self.appbar.height, self.appbar.dpi);
        self.renderer.render(&self.cfg, &self.theme, &self.model);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn schedule_clock_timer(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CLOCK);
            SetTimer(
                Some(self.hwnd),
                TIMER_CLOCK,
                self.model.clock.ms_until_next_minute,
                None,
            );
        }
    }

    fn enter_fullscreen_hide(&mut self) {
        if !self.appbar.fullscreen_hidden {
            self.appbar.reposition(true);
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_FULLSCREEN_WATCH, 350, None);
            }
        }
    }

    fn exit_fullscreen_restore(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_FULLSCREEN_WATCH);
        }
        if self.appbar.fullscreen_hidden {
            self.appbar.reposition(false);
            self.appbar
                .apply_blur(self.cfg.bar.blur, self.theme.background_abgr);
            self.redraw();
        }
    }

    fn open_settings(&mut self) {
        self.sys = SystemStatus::query();
        open_or_focus_settings(
            &mut self.settings_hwnd,
            self.hwnd,
            WM_LP_SETTING_ACTION,
            WM_LP_SETTINGS_CLOSED,
            &self.cfg,
            self.sys,
        );
    }

    fn apply_setting_action(&mut self, act: SettingAction) {
        let mut cfg_changed = false;
        match act {
            SettingAction::EnableAdminNow => {
                if !self.sys.is_elevated && privileges::request_uac_relaunch("--elevate-only") {
                    unsafe {
                        self.appbar.unregister();
                        let _ = DestroyWindow(self.hwnd);
                    }
                    return;
                }
            }
            SettingAction::ToggleStartAtBoot => {
                if self.sys.start_at_boot {
                    privileges::set_standard_boot(false);
                    if self.sys.admin_at_boot {
                        if self.sys.is_elevated {
                            let _ = privileges::remove_elevated_boot_task();
                        } else if privileges::request_uac_relaunch("--remove-admin-boot") {
                            unsafe {
                                self.appbar.unregister();
                                let _ = DestroyWindow(self.hwnd);
                            }
                            return;
                        }
                    }
                } else if self.sys.is_elevated {
                    let _ = privileges::install_elevated_boot_task();
                } else {
                    privileges::set_standard_boot(true);
                }
                self.sys = SystemStatus::query();
            }
            SettingAction::ToggleAdminAtBoot => {
                if self.sys.admin_at_boot {
                    if self.sys.is_elevated {
                        let _ = privileges::remove_elevated_boot_task();
                        privileges::set_standard_boot(true);
                        self.sys = SystemStatus::query();
                    } else if privileges::request_uac_relaunch("--disable-admin-boot") {
                        unsafe {
                            self.appbar.unregister();
                            let _ = DestroyWindow(self.hwnd);
                        }
                        return;
                    }
                } else if self.sys.is_elevated {
                    let _ = privileges::install_elevated_boot_task();
                    self.sys = SystemStatus::query();
                } else if privileges::request_uac_relaunch("--elevate-setup") {
                    unsafe {
                        self.appbar.unregister();
                        let _ = DestroyWindow(self.hwnd);
                    }
                    return;
                }
            }
            SettingAction::ToggleAlwaysOnTop => {
                self.cfg.bar.always_on_top = !self.cfg.bar.always_on_top;
                self.appbar.always_on_top = self.cfg.bar.always_on_top;
                self.appbar.reposition(self.appbar.fullscreen_hidden);
                cfg_changed = true;
            }
            SettingAction::ToggleBlur => {
                self.cfg.bar.blur = !self.cfg.bar.blur;
                self.appbar
                    .apply_blur(self.cfg.bar.blur, self.theme.background_abgr);
                cfg_changed = true;
            }
            SettingAction::SetHeight30
            | SettingAction::SetHeight34
            | SettingAction::SetHeight38
            | SettingAction::SetHeight42 => {
                let h = match act {
                    SettingAction::SetHeight30 => 30,
                    SettingAction::SetHeight34 => 34,
                    SettingAction::SetHeight38 => 38,
                    _ => 42,
                };
                self.cfg.bar.height = h;
                self.appbar.logical_height = h;
                self.appbar.reposition(self.appbar.fullscreen_hidden);
                cfg_changed = true;
            }
            SettingAction::Toggle24h => {
                self.cfg.clock.use_24h = !self.cfg.clock.use_24h;
                self.model.clock = widgets::query_clock(self.cfg.clock.use_24h);
                self.schedule_clock_timer();
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetHome => {
                self.cfg.widgets.home = !self.cfg.widgets.home;
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetWorkspaces => {
                self.cfg.widgets.virtual_desktops = !self.cfg.widgets.virtual_desktops;
                if self.cfg.widgets.virtual_desktops {
                    self.model.desktops = widgets::desktops::query_desktops();
                }
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetActiveWindow => {
                self.cfg.widgets.active_window = !self.cfg.widgets.active_window;
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetClock => {
                self.cfg.widgets.clock = !self.cfg.widgets.clock;
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetMedia => {
                self.cfg.widgets.media = !self.cfg.widgets.media;
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetBluetooth => {
                self.cfg.widgets.bluetooth = !self.cfg.widgets.bluetooth;
                if self.cfg.widgets.bluetooth {
                    self.model.bluetooth = widgets::bluetooth::query_bluetooth();
                }
                cfg_changed = true;
            }
            SettingAction::SetBtMax2 | SettingAction::SetBtMax4 | SettingAction::SetBtMax6 => {
                self.cfg.widgets.bluetooth_max_icons = match act {
                    SettingAction::SetBtMax2 => 2,
                    SettingAction::SetBtMax4 => 4,
                    _ => 6,
                };
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetWifi => {
                self.cfg.widgets.wifi = !self.cfg.widgets.wifi;
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetVolume => {
                self.cfg.widgets.volume = !self.cfg.widgets.volume;
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetPower => {
                self.cfg.widgets.power_menu = !self.cfg.widgets.power_menu;
                cfg_changed = true;
            }
            SettingAction::OpenConfigFile => {
                widgets::actions::open_shell_target(&config_path().display().to_string());
            }
            SettingAction::ReloadConfig => {
                self.reload_config();
            }
            SettingAction::QuitApp => unsafe {
                if let Some(sh) = self.settings_hwnd.take() {
                    let _ = DestroyWindow(sh);
                }
                self.appbar.unregister();
                let _ = DestroyWindow(self.hwnd);
                return;
            },
        }

        if cfg_changed {
            save_config(&self.cfg);
            self.redraw();
        }
        sync_settings_window(self.settings_hwnd, &self.cfg, self.sys);
    }

    fn client_to_logical(&self, x_px: i32, y_px: i32) -> (f32, f32) {
        let scale = self.appbar.dpi.max(96) as f32 / 96.0;
        (x_px as f32 / scale, y_px as f32 / scale)
    }

    fn handle_left_click(&mut self, id: HitId) {
        if !matches!(
            id,
            HitId::PowerToggle
                | HitId::PowerSettings
                | HitId::PowerLock
                | HitId::PowerSleep
                | HitId::PowerReload
                | HitId::PowerQuit
        ) && self.model.power_open
        {
            self.model.power_open = false;
        }

        match id {
            HitId::Home => widgets::actions::open_start_menu(),
            HitId::Desktop(idx) => {
                let delta = idx as isize - self.model.desktops.active_index as isize;
                if delta != 0 {
                    widgets::desktops::switch_desktop_by_delta(delta);
                } else {
                    widgets::actions::open_task_view();
                }
            }
            HitId::ActiveWindow => widgets::actions::open_task_view(),
            HitId::Clock => {
                if self.cfg.clock.show_date_on_click {
                    self.model.show_full_date = !self.model.show_full_date;
                    self.redraw();
                } else {
                    widgets::actions::open_notifications();
                }
            }
            HitId::MediaPrev => self.media_ctrl.send(MediaCommand::Previous),
            HitId::MediaPlay => self.media_ctrl.send(MediaCommand::TogglePlayPause),
            HitId::MediaNext => self.media_ctrl.send(MediaCommand::Next),
            HitId::BluetoothDevice(idx) => {
                if let Some(dev) = self.model.bluetooth.devices.get(idx).cloned() {
                    if dev.kind.is_audio() {
                        if let Some(now_muted) =
                            widgets::volume::toggle_device_mute(&dev.name, dev.kind.is_capture())
                        {
                            if let Some(slot) = self.model.bluetooth.devices.get_mut(idx) {
                                slot.muted = now_muted;
                            }
                            self.model.volume = widgets::volume::query_volume();
                            self.redraw();
                        }
                    } else {
                        widgets::bluetooth::disconnect_device_async(dev.addr);
                        unsafe {
                            SetTimer(Some(self.hwnd), TIMER_BT_REFRESH, 450, None);
                        }
                    }
                }
            }
            HitId::BluetoothOverflow => widgets::actions::open_bluetooth_settings(),
            HitId::Wifi => widgets::actions::open_quick_settings(),
            HitId::Volume => {
                if let Some(next) = widgets::volume::toggle_mute() {
                    self.model.volume = next;
                    for d in &mut self.model.bluetooth.devices {
                        if d.kind.is_audio() {
                            d.muted =
                                widgets::volume::query_device_muted(&d.name, d.kind.is_capture());
                        }
                    }
                    self.redraw();
                }
            }
            HitId::Notifications => widgets::actions::open_notifications(),
            HitId::PowerToggle => {
                self.model.power_open = !self.model.power_open;
                self.redraw();
            }
            HitId::PowerSettings => {
                self.model.power_open = false;
                self.redraw();
                self.open_settings();
            }
            HitId::PowerLock => {
                self.model.power_open = false;
                self.redraw();
                widgets::actions::lock_workstation();
            }
            HitId::PowerSleep => {
                self.model.power_open = false;
                self.redraw();
                widgets::actions::sleep_pc();
            }
            HitId::PowerReload => {
                self.model.power_open = false;
                self.reload_config();
            }
            HitId::PowerQuit => unsafe {
                if let Some(sh) = self.settings_hwnd.take() {
                    let _ = DestroyWindow(sh);
                }
                self.appbar.unregister();
                let _ = DestroyWindow(self.hwnd);
            },
        }
    }

    fn handle_right_click(&mut self, id: Option<HitId>) {
        let Some(hit) = id else {
            self.open_settings();
            return;
        };
        match hit {
            HitId::Home => {
                if !self.cfg.widgets.file_manager_path.is_empty() {
                    widgets::actions::open_shell_target(&self.cfg.widgets.file_manager_path);
                }
            }
            HitId::Desktop(_) | HitId::ActiveWindow => widgets::actions::open_task_view(),
            HitId::Clock | HitId::Notifications => widgets::actions::open_notifications(),
            HitId::BluetoothDevice(_) | HitId::BluetoothOverflow => {
                widgets::actions::open_bluetooth_settings();
            }
            HitId::Wifi => {
                self.model.show_wifi_label = !self.model.show_wifi_label;
                self.redraw();
            }
            HitId::Volume => widgets::actions::open_quick_settings(),
            HitId::PowerToggle => self.open_settings(),
            _ => {}
        }
    }

    fn handle_middle_click(&mut self, id: HitId) {
        match id {
            HitId::BluetoothDevice(idx) => {
                if let Some(dev) = self.model.bluetooth.devices.get(idx).cloned() {
                    widgets::bluetooth::disconnect_device_async(dev.addr);
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_BT_REFRESH, 450, None);
                    }
                }
            }
            HitId::BluetoothOverflow => widgets::actions::open_quick_settings(),
            HitId::Wifi => widgets::actions::open_network_settings(),
            HitId::Volume => widgets::actions::open_sound_mixer(),
            _ => {}
        }
    }

    fn handle_wheel(&mut self, lx: f32, ly: f32, wheel_delta: i16) {
        let Some(hit) = self.renderer.hit_test(lx, ly) else {
            return;
        };
        let step: i32 = if wheel_delta > 0 { 1 } else { -1 };
        match hit {
            HitId::Volume => {
                if let Some(next) = widgets::volume::adjust_volume(step * 4) {
                    self.model.volume = next;
                    self.redraw();
                }
            }
            HitId::Desktop(_) => {
                let delta = if wheel_delta > 0 { -1 } else { 1 };
                widgets::desktops::switch_desktop_by_delta(delta);
            }
            _ => {}
        }
    }

    fn reload_config(&mut self) {
        let new_cfg = load_config();
        let new_theme = new_cfg.theme.resolve();
        self.appbar.logical_height = new_cfg.bar.height;
        self.appbar.always_on_top = new_cfg.bar.always_on_top;
        self.appbar.set_reserve_space(new_cfg.bar.reserve_space);
        self.appbar
            .apply_blur(new_cfg.bar.blur, new_theme.background_abgr);
        self.appbar.reposition(self.appbar.fullscreen_hidden);
        self.renderer.reload_fonts(&new_theme);

        self.cfg = new_cfg;
        self.theme = new_theme;
        self.sys = SystemStatus::query();
        self.model.clock = widgets::query_clock(self.cfg.clock.use_24h);
        self.model.desktops = widgets::desktops::query_desktops();
        self.model.volume = widgets::volume::query_volume();
        self.model.network = widgets::network::query_network();
        self.model.bluetooth = widgets::bluetooth::query_bluetooth();
        self.model.media = self.media_ctrl.current();
        self.schedule_clock_timer();
        self.redraw();
        sync_settings_window(self.settings_hwnd, &self.cfg, self.sys);
        trim_working_set();
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    let target_raw = MAIN_HWND.load(Ordering::Relaxed);
    if target_raw == 0 {
        return;
    }
    let should_notify = if event == EVENT_SYSTEM_FOREGROUND {
        true
    } else if event == EVENT_OBJECT_NAMECHANGE {
        id_object == OBJID_WINDOW.0
            && id_child == 0
            && !hwnd.0.is_null()
            && unsafe { GetForegroundWindow() } == hwnd
    } else {
        false
    };
    if should_notify {
        let target = HWND(target_raw as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(Some(target), WM_LP_ACTIVE_WINDOW, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_ERASEBKGND => LRESULT(1),

        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.0.is_null() {
                state.renderer.blit_to(hdc);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        },

        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                unsafe {
                    SetCursor(Some(if state.model.hovered.is_some() {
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
            let (x_px, y_px) = unpack_lparam_xy(lparam);
            let (lx, ly) = state.client_to_logical(x_px, y_px);
            let next_hover = state.renderer.hit_test(lx, ly);
            if next_hover != state.model.hovered {
                state.model.hovered = next_hover;
                state.redraw();
            }
            LRESULT(0)
        }

        WM_MOUSELEAVE => {
            state.tracking_mouse = false;
            if state.model.hovered.is_some() || state.model.pressed.is_some() {
                state.model.hovered = None;
                state.model.pressed = None;
                state.redraw();
            }
            LRESULT(0)
        }

        WM_LBUTTONDOWN => {
            let (x_px, y_px) = unpack_lparam_xy(lparam);
            let (lx, ly) = state.client_to_logical(x_px, y_px);
            let hit = state.renderer.hit_test(lx, ly);
            state.model.hovered = hit;
            state.model.pressed = hit;
            if hit.is_some() {
                unsafe {
                    SetCapture(hwnd);
                }
            }
            state.redraw();
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            let (x_px, y_px) = unpack_lparam_xy(lparam);
            let (lx, ly) = state.client_to_logical(x_px, y_px);
            let hit = state.renderer.hit_test(lx, ly);
            let was_pressed = state.model.pressed.take();
            state.model.hovered = hit;
            state.redraw();

            if let (Some(p), Some(h)) = (was_pressed, hit)
                && p == h
            {
                state.handle_left_click(h);
            }
            LRESULT(0)
        }

        WM_RBUTTONUP => {
            let (x_px, y_px) = unpack_lparam_xy(lparam);
            let (lx, ly) = state.client_to_logical(x_px, y_px);
            let hit = state.renderer.hit_test(lx, ly);
            state.handle_right_click(hit);
            LRESULT(0)
        }

        WM_MBUTTONUP => {
            let (x_px, y_px) = unpack_lparam_xy(lparam);
            let (lx, ly) = state.client_to_logical(x_px, y_px);
            if let Some(hit) = state.renderer.hit_test(lx, ly) {
                state.handle_middle_click(hit);
            }
            LRESULT(0)
        }

        WM_MOUSEWHEEL => {
            let (sx, sy) = unpack_lparam_xy(lparam);
            let mut pt = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut pt);
            }
            let (lx, ly) = state.client_to_logical(pt.x, pt.y);
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            state.handle_wheel(lx, ly, delta);
            LRESULT(0)
        }

        WM_TIMER => {
            match wparam.0 {
                TIMER_CLOCK => {
                    let next = widgets::query_clock(state.cfg.clock.use_24h);
                    let changed = next.short != state.model.clock.short
                        || next.full != state.model.clock.full;
                    state.model.clock = next;
                    state.schedule_clock_timer();
                    if changed {
                        state.redraw();
                    }
                }
                TIMER_TRIM_WS => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_TRIM_WS);
                    }
                    trim_working_set();
                }
                TIMER_BT_REFRESH => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_BT_REFRESH);
                    }
                    if state.cfg.widgets.bluetooth {
                        let next = widgets::bluetooth::query_bluetooth();
                        if next != state.model.bluetooth {
                            state.model.bluetooth = next;
                            state.redraw();
                        }
                    }
                }
                TIMER_FULLSCREEN_WATCH => {
                    if state.appbar.fullscreen_hidden && !state.appbar.is_foreground_fullscreen() {
                        state.exit_fullscreen_restore();
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }

        WM_LP_ACTIVE_WINDOW => {
            if state.appbar.fullscreen_hidden && !state.appbar.is_foreground_fullscreen() {
                state.exit_fullscreen_restore();
            }
            if state.cfg.widgets.active_window
                && let Some(info) = widgets::active_window::query_active_window(
                    hwnd.0 as isize,
                    state.cfg.widgets.active_window_max_len,
                )
                && info != state.model.active_window
            {
                state.model.active_window = info;
                state.redraw();
            }
            LRESULT(0)
        }

        WM_LP_DESKTOPS => {
            if state.cfg.widgets.virtual_desktops {
                let next = widgets::desktops::query_desktops();
                if next != state.model.desktops {
                    state.model.desktops = next;
                    state.redraw();
                }
            }
            LRESULT(0)
        }

        WM_LP_VOLUME => {
            if state.cfg.widgets.volume {
                let next = widgets::volume::query_volume();
                let mut changed = next != state.model.volume;
                state.model.volume = next;
                for d in &mut state.model.bluetooth.devices {
                    if d.kind.is_audio() {
                        let m = widgets::volume::query_device_muted(&d.name, d.kind.is_capture());
                        if d.muted != m {
                            d.muted = m;
                            changed = true;
                        }
                    }
                }
                if changed {
                    state.redraw();
                }
            }
            if state.cfg.widgets.bluetooth {
                unsafe {
                    SetTimer(Some(hwnd), TIMER_BT_REFRESH, 450, None);
                }
            }
            LRESULT(0)
        }

        WM_DEVICECHANGE => {
            if state.cfg.widgets.bluetooth {
                unsafe {
                    SetTimer(Some(hwnd), TIMER_BT_REFRESH, 450, None);
                }
            }
            LRESULT(0)
        }

        WM_LP_MEDIA => {
            if state.cfg.widgets.media {
                let next = state.media_ctrl.current();
                if next != state.model.media {
                    state.model.media = next;
                    state.redraw();
                }
            }
            LRESULT(0)
        }

        WM_LP_NETWORK => {
            if state.cfg.widgets.wifi {
                let next = widgets::network::query_network();
                if next != state.model.network {
                    state.model.network = next;
                    state.redraw();
                }
            }
            LRESULT(0)
        }

        WM_LP_OPEN_SETTINGS => {
            state.open_settings();
            LRESULT(0)
        }

        WM_LP_SETTING_ACTION => {
            if let Some(act) = SettingAction::from_usize(wparam.0) {
                state.apply_setting_action(act);
            }
            LRESULT(0)
        }

        WM_LP_SETTINGS_CLOSED => {
            state.settings_hwnd = None;
            trim_working_set();
            LRESULT(0)
        }

        APPBAR_CALLBACK_MSG => {
            let code = wparam.0 as u32;
            if code == ABN_POSCHANGED {
                state.appbar.reposition(state.appbar.fullscreen_hidden);
                state.redraw();
            } else if code == ABN_FULLSCREENAPP {
                if lparam.0 != 0 {
                    state.enter_fullscreen_hide();
                } else {
                    state.exit_fullscreen_restore();
                }
            }
            LRESULT(0)
        }

        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            state.appbar.reposition(state.appbar.fullscreen_hidden);
            state.redraw();
            LRESULT(0)
        }

        WM_CLOSE => unsafe {
            if let Some(sh) = state.settings_hwnd.take() {
                let _ = DestroyWindow(sh);
            }
            state.appbar.unregister();
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        },

        WM_DESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_CLOCK);
            let _ = KillTimer(Some(hwnd), TIMER_TRIM_WS);
            let _ = KillTimer(Some(hwnd), TIMER_BT_REFRESH);
            let _ = KillTimer(Some(hwnd), TIMER_FULLSCREEN_WATCH);
            if !state.dev_notify.0.is_null() {
                let _ = UnregisterDeviceNotification(state.dev_notify);
            }
            if !state.hook_fg.0.is_null() {
                let _ = UnhookWinEvent(state.hook_fg);
            }
            if !state.hook_name.0.is_null() {
                let _ = UnhookWinEvent(state.hook_name);
            }
            state.appbar.unregister();
            MAIN_HWND.store(0, Ordering::Relaxed);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            PostQuitMessage(0);
            LRESULT(0)
        },

        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn unpack_lparam_xy(lp: LPARAM) -> (i32, i32) {
    let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

fn trim_working_set() {
    unsafe {
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

fn log_path() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("lightpie.log")))
        .unwrap_or_else(|| std::path::PathBuf::from("lightpie.log"))
}

fn reset_log() {
    let _ = std::fs::write(log_path(), "");
}

fn log_line(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        let _ = writeln!(f, "{msg}");
    }
}

fn close_previous_instance_and_wait() {
    unsafe {
        if let Ok(prev) = FindWindowW(w!("LightPieStatusBarClass"), w!("Light Pie"))
            && !prev.0.is_null()
        {
            let _ = PostMessageW(Some(prev), WM_CLOSE, WPARAM(0), LPARAM(0));
            for _ in 0..25 {
                std::thread::sleep(std::time::Duration::from_millis(60));
                if FindWindowW(w!("LightPieStatusBarClass"), w!("Light Pie")).is_err() {
                    break;
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag_settings = args.iter().any(|a| a == "--settings");
    let flag_elevate_setup = args.iter().any(|a| a == "--elevate-setup");
    let flag_elevate_only = args.iter().any(|a| a == "--elevate-only");
    let flag_disable_admin_boot = args.iter().any(|a| a == "--disable-admin-boot");
    let flag_remove_admin_boot = args.iter().any(|a| a == "--remove-admin-boot");
    let is_handoff = flag_elevate_setup
        || flag_elevate_only
        || flag_disable_admin_boot
        || flag_remove_admin_boot;

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    if is_handoff {
        if flag_elevate_setup {
            let _ = privileges::install_elevated_boot_task();
        } else if flag_disable_admin_boot {
            let _ = privileges::remove_elevated_boot_task();
            privileges::set_standard_boot(true);
        } else if flag_remove_admin_boot {
            let _ = privileges::remove_elevated_boot_task();
            privileges::set_standard_boot(false);
        }
        close_previous_instance_and_wait();
    }

    unsafe {
        let _mutex = CreateMutexW(None, false, w!("Local\\LightPieSingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if flag_settings
                && let Ok(existing) = FindWindowW(w!("LightPieStatusBarClass"), w!("Light Pie"))
                && !existing.0.is_null()
            {
                let _ = PostMessageW(Some(existing), WM_LP_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
            }
            CoUninitialize();
            return;
        }
    }

    reset_log();
    let cfg = load_config();
    let theme = cfg.theme.resolve();
    let sys = SystemStatus::query();

    register_settings_class();

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cursor_arrow = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let cursor_hand = unsafe { LoadCursorW(None, IDC_HAND).unwrap_or_default() };

    let class_name = w!("LightPieStatusBarClass");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst.into(),
        hCursor: cursor_arrow,
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let mon = primary_monitor_rect();
    let init_w = (mon.right - mon.left).max(800);
    let init_h = cfg.bar.height.max(24) as i32;

    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name,
            w!("Light Pie"),
            WS_POPUP | WS_VISIBLE,
            mon.left,
            mon.top,
            init_w,
            init_h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }) else {
        log_line("CreateWindowExW failed");
        unsafe { CoUninitialize() };
        return;
    };

    MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

    let appbar = AppBarState::new(
        hwnd,
        cfg.bar.height,
        cfg.bar.reserve_space,
        cfg.bar.always_on_top,
    );
    appbar.apply_blur(cfg.bar.blur, theme.background_abgr);

    let Ok(renderer) = Renderer::new(&theme) else {
        log_line("Renderer::new failed");
        unsafe {
            let _ = DestroyWindow(hwnd);
            CoUninitialize();
        }
        return;
    };

    let hwnd_raw = hwnd.0 as isize;
    let media_ctrl = MediaController::spawn(hwnd_raw, WM_LP_MEDIA);
    widgets::desktops::spawn_watcher(hwnd_raw, WM_LP_DESKTOPS);
    widgets::volume::spawn_volume_watcher(hwnd_raw, WM_LP_VOLUME);
    widgets::network::spawn_network_watcher(hwnd_raw, WM_LP_NETWORK);

    let (hook_fg, hook_name) = unsafe {
        let h1 = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        let h2 = SetWinEventHook(
            EVENT_OBJECT_NAMECHANGE,
            EVENT_OBJECT_NAMECHANGE,
            None,
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        (h1, h2)
    };

    let mut model = BarModel::default();
    model.clock = widgets::query_clock(cfg.clock.use_24h);
    if cfg.widgets.virtual_desktops {
        model.desktops = widgets::desktops::query_desktops();
    }
    if cfg.widgets.active_window
        && let Some(info) =
            widgets::active_window::query_active_window(hwnd_raw, cfg.widgets.active_window_max_len)
    {
        model.active_window = info;
    }
    if cfg.widgets.volume {
        model.volume = widgets::volume::query_volume();
    }
    if cfg.widgets.wifi {
        model.network = widgets::network::query_network();
    }
    if cfg.widgets.bluetooth {
        model.bluetooth = widgets::bluetooth::query_bluetooth();
    }
    if cfg.widgets.media {
        model.media = media_ctrl.current();
    }

    let dev_notify = {
        let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            ..Default::default()
        };
        unsafe {
            RegisterDeviceNotificationW(
                windows::Win32::Foundation::HANDLE(hwnd.0),
                &filter as *const _ as *const _,
                DEVICE_NOTIFY_WINDOW_HANDLE | DEVICE_NOTIFY_ALL_INTERFACE_CLASSES,
            )
            .unwrap_or_default()
        }
    };

    let mut state = Box::new(AppState {
        hwnd,
        cfg,
        theme,
        sys,
        appbar,
        renderer,
        model,
        media_ctrl,
        settings_hwnd: None,
        tracking_mouse: false,
        cursor_arrow,
        cursor_hand,
        hook_fg,
        hook_name,
        dev_notify,
    });

    state.redraw();
    state.schedule_clock_timer();

    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    log_line(&format!(
        "ready pid={} elevated={} boot={} admin_boot={} hwnd=0x{:X} visible={} size={}x{} dpi={}",
        std::process::id(),
        state.sys.is_elevated,
        state.sys.start_at_boot,
        state.sys.admin_at_boot,
        hwnd.0 as usize,
        visible,
        state.appbar.width,
        state.appbar.height,
        state.appbar.dpi,
    ));

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        SetTimer(Some(hwnd), TIMER_TRIM_WS, 1800, None);

        if flag_settings || is_handoff {
            let _ = PostMessageW(Some(hwnd), WM_LP_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        CoUninitialize();
    }
}

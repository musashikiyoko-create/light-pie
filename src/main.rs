#![windows_subsystem = "windows"]

mod appbar;
mod canvas;
mod config;
mod dock;
mod files_ui;
mod icons;
mod launcher;
mod monitor_ui;
mod privileges;
mod settings_ui;
mod sysmon;
mod ui;
mod widgets;

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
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
    AllowSetForegroundWindow, CS_HREDRAW, CS_VREDRAW, ChangeWindowMessageFilterEx, CreateWindowExW,
    DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_DEVICEINTERFACE_W,
    DEVICE_NOTIFY_ALL_INTERFACE_CLASSES, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW,
    DestroyWindow, DispatchMessageW, EVENT_OBJECT_NAMECHANGE, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, FindWindowW, GWLP_USERDATA,
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, HCURSOR, HDEVNOTIFY, HTCLIENT, IDC_ARROW,
    IDC_HAND, IsWindowVisible, KillTimer, LoadCursorW, LoadIconW, MA_NOACTIVATE, MSG, MSGFLT_ALLOW,
    OBJID_WINDOW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterDeviceNotificationW,
    SendMessageW, SetCursor, SetTimer, SetWindowLongPtrW, TranslateMessage,
    UnregisterDeviceNotification, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
    WM_CLOSE, WM_COPYDATA, WM_DESTROY, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};
use windows::core::w;

use crate::appbar::{APPBAR_CALLBACK_MSG, AppBarState, primary_monitor_rect};
use crate::config::{Config, ResolvedTheme, config_path, load_config, save_config};
use crate::dock::{DockController, register_dock_classes};
use crate::files_ui::{open_or_focus_files, register_files_class};
use crate::launcher::{register_launcher_class, toggle_or_open_launcher};
use crate::monitor_ui::{
    MonitorWidget, open_or_focus_system_monitor, register_monitor_classes, update_system_monitor,
};
use crate::privileges::SystemStatus;
use crate::settings_ui::{
    SettingAction, open_or_focus_settings, register_settings_class, sync_settings_window,
};
use crate::sysmon::SystemSampler;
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
const WM_LP_OPEN_MONITOR: u32 = WM_APP + 9;
const WM_LP_MONITOR_CLOSED: u32 = WM_APP + 10;
const WM_LP_WIDGET_POS_SAVED: u32 = WM_APP + 11;
const WM_LP_REFRESH_PROCS: u32 = WM_APP + 12;
const WM_LP_DOCK_SYNC: u32 = WM_APP + 13;
const WM_LP_OPEN_LAUNCHER: u32 = WM_APP + 14;
const WM_LP_LAUNCHER_CLOSED: u32 = WM_APP + 15;
const WM_LP_OPEN_FILES: u32 = WM_APP + 16;
const WM_LP_FILES_CLOSED: u32 = WM_APP + 17;
const WM_LP_HANDOFF_EXIT: u32 = WM_APP + 19;
const WM_POWERBROADCAST: u32 = 0x0218;

const COPYDATA_OPEN_FILES: usize = 0x4C50_0001;

#[repr(C)]
struct CopyDataStruct {
    dw_data: usize,
    cb_data: u32,
    lp_data: *const u8,
}

const TIMER_CLOCK: usize = 1;
const TIMER_TRIM_WS: usize = 2;
const TIMER_BT_REFRESH: usize = 3;
const TIMER_FULLSCREEN_WATCH: usize = 4;
const TIMER_SYSMON: usize = 5;
const TIMER_DOCK_DEBOUNCE: usize = 6;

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
    dock: DockController,
    widget: MonitorWidget,
    sampler: SystemSampler,
    sysmon_timer_active: bool,
    settings_hwnd: Option<HWND>,
    sysmon_hwnd: Option<HWND>,
    launcher_hwnd: Option<HWND>,
    files_hwnd: Option<HWND>,
    tracking_mouse: bool,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    hook_fg: HWINEVENTHOOK,
    hook_name: HWINEVENTHOOK,
    hook_min: HWINEVENTHOOK,
    dock_tick: u32,
    dev_notify: HDEVNOTIFY,
    handoff_exit: bool,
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

    fn sync_sysmon_timer(&mut self) {
        let need_timer =
            !self.appbar.fullscreen_hidden && (self.widget.is_visible() || self.sysmon_hwnd.is_some());
        if need_timer && !self.sysmon_timer_active {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_SYSMON, 1000, None);
            }
            self.sysmon_timer_active = true;
        } else if !need_timer && self.sysmon_timer_active {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_SYSMON);
            }
            self.sysmon_timer_active = false;
        }
    }

    fn enter_fullscreen_hide(&mut self) {
        if !self.appbar.fullscreen_hidden {
            self.appbar.reposition(true);
            self.dock.set_fullscreen_hidden(true);
            self.widget.set_fullscreen_hidden(true);
            self.sync_sysmon_timer();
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
            self.dock.set_fullscreen_hidden(false);
            self.dock.refresh_running();
            self.widget.set_fullscreen_hidden(false);
            self.sync_sysmon_timer();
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

    fn open_monitor(&mut self) {
        self.sampler.sample_hardware(true);
        let procs = self.sampler.sample_processes();
        open_or_focus_system_monitor(
            &mut self.sysmon_hwnd,
            self.hwnd,
            WM_LP_MONITOR_CLOSED,
            WM_LP_OPEN_SETTINGS,
            WM_LP_REFRESH_PROCS,
            &self.sampler.snapshot,
            procs,
        );
        self.sync_sysmon_timer();
    }

    fn open_launcher(&mut self, focus_search: bool) {
        toggle_or_open_launcher(
            &mut self.launcher_hwnd,
            self.hwnd,
            WM_LP_LAUNCHER_CLOSED,
            WM_LP_OPEN_SETTINGS,
            WM_LP_OPEN_MONITOR,
            WM_LP_OPEN_FILES,
            &self.cfg.dock.pins,
            focus_search,
        );
    }

    fn open_files(&mut self, initial_path: Option<PathBuf>) {
        open_or_focus_files(
            &mut self.files_hwnd,
            self.hwnd,
            WM_LP_FILES_CLOSED,
            WM_LP_OPEN_SETTINGS,
            initial_path,
        );
    }

    fn teardown_child_windows(&mut self) {
        unsafe {
            if let Some(sh) = self.settings_hwnd.take() {
                let _ = DestroyWindow(sh);
            }
            if let Some(mh) = self.sysmon_hwnd.take() {
                let _ = DestroyWindow(mh);
            }
            if let Some(lh) = self.launcher_hwnd.take() {
                let _ = DestroyWindow(lh);
            }
            if let Some(fh) = self.files_hwnd.take() {
                let _ = DestroyWindow(fh);
            }
        }
        self.widget.destroy();
        self.dock.destroy();
        self.appbar.unregister();
    }

    /// Restores all original Windows defaults when the user quits Light Pie:
    /// - Windows Taskbar (Start + Search bar + System Tray)
    /// - Windows File Explorer (`Win+E` and Folder shell handlers)
    /// - Windows Task Manager (`Ctrl+Shift+Esc` IFEO hook)
    /// Config preferences remain saved in `lightpie.toml` so Light Pie reconnects them
    /// automatically the next time it launches.
    fn restore_windows_defaults_on_quit(&mut self) {
        if self.handoff_exit {
            return;
        }
        // 1. Restore Windows taskbar (Start + Search box + Tray)
        dock::set_windows_taskbar_hidden(false);

        // 2. Restore Windows File Explorer (`Win+E` and folder open)
        if privileges::is_files_default() {
            let _ = privileges::set_files_default(false);
        }

        // 3. Restore original Windows Task Manager (`Ctrl+Shift+Esc`)
        if privileges::is_taskmgr_replaced() && !privileges::set_taskmgr_replaced(false) {
            // Non-elevated instance cannot clear HKLM directly; invoke minimal elevated helper
            let _ = privileges::request_uac_relaunch("--restore-taskmgr-only");
        }
    }

    fn apply_setting_action(&mut self, act: SettingAction) {
        let mut cfg_changed = false;
        let mut sync_dock = false;
        let mut sync_widget = false;

        match act {
            SettingAction::EnableAdminNow => {
                if !self.sys.is_elevated && privileges::request_uac_relaunch("--elevate-only") {
                    self.handoff_exit = true;
                    self.teardown_child_windows();
                    unsafe {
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
                            self.handoff_exit = true;
                            self.teardown_child_windows();
                            unsafe {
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
                        self.handoff_exit = true;
                        self.teardown_child_windows();
                        unsafe {
                            let _ = DestroyWindow(self.hwnd);
                        }
                        return;
                    }
                } else if self.sys.is_elevated {
                    let _ = privileges::install_elevated_boot_task();
                    self.sys = SystemStatus::query();
                } else if privileges::request_uac_relaunch("--elevate-setup") {
                    self.handoff_exit = true;
                    self.teardown_child_windows();
                    unsafe {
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
            SettingAction::ToggleWidgetBattery => {
                self.cfg.widgets.battery = !self.cfg.widgets.battery;
                if self.cfg.widgets.battery {
                    self.model.battery = widgets::battery::query_battery();
                }
                cfg_changed = true;
            }
            SettingAction::ToggleWidgetPower => {
                self.cfg.widgets.power_menu = !self.cfg.widgets.power_menu;
                cfg_changed = true;
            }
            SettingAction::ToggleDockEnabled => {
                self.cfg.dock.enabled = !self.cfg.dock.enabled;
                cfg_changed = true;
                sync_dock = true;
            }
            SettingAction::ToggleDockLeftIsland => {
                self.cfg.dock.show_left_island = !self.cfg.dock.show_left_island;
                cfg_changed = true;
                sync_dock = true;
            }
            SettingAction::ToggleDefaultFiles => {
                let target = !self.sys.files_default;
                if privileges::set_files_default(target) {
                    self.cfg.widgets.default_file_manager = target;
                    cfg_changed = true;
                }
                self.sys = SystemStatus::query();
            }
            SettingAction::ToggleDockMagnify => {
                self.cfg.dock.magnify = !self.cfg.dock.magnify;
                cfg_changed = true;
                sync_dock = true;
            }
            SettingAction::ToggleDockAutoHide => {
                self.cfg.dock.auto_hide = !self.cfg.dock.auto_hide;
                cfg_changed = true;
                sync_dock = true;
            }
            SettingAction::ToggleHideTaskbar => {
                self.cfg.dock.hide_windows_taskbar = !self.cfg.dock.hide_windows_taskbar;
                cfg_changed = true;
                sync_dock = true;
            }
            SettingAction::SetDockSize36
            | SettingAction::SetDockSize40
            | SettingAction::SetDockSize46 => {
                self.cfg.dock.icon_size = match act {
                    SettingAction::SetDockSize36 => 36,
                    SettingAction::SetDockSize40 => 40,
                    _ => 46,
                };
                cfg_changed = true;
                sync_dock = true;
            }
            SettingAction::ToggleMonitorWidget => {
                self.cfg.monitor.show_widget = !self.cfg.monitor.show_widget;
                cfg_changed = true;
                sync_widget = true;
            }
            SettingAction::ToggleReplaceTaskmgr => {
                let target = !self.sys.taskmgr_replaced;
                if self.sys.is_elevated {
                    if privileges::set_taskmgr_replaced(target) {
                        self.cfg.monitor.replace_taskmgr = target;
                        cfg_changed = true;
                    }
                    self.sys = SystemStatus::query();
                } else {
                    let flag = if target {
                        "--set-taskmgr"
                    } else {
                        "--unset-taskmgr"
                    };
                    if privileges::request_uac_relaunch(flag) {
                        self.handoff_exit = true;
                        self.teardown_child_windows();
                        unsafe {
                            let _ = DestroyWindow(self.hwnd);
                        }
                        return;
                    }
                }
            }
            SettingAction::OpenSystemMonitor => {
                self.open_monitor();
            }
            SettingAction::ResetWidgetPosition => {
                self.cfg.monitor.widget_x = -1;
                self.cfg.monitor.widget_y = 52;
                self.widget.destroy();
                cfg_changed = true;
                sync_widget = true;
            }
            SettingAction::OpenConfigFile => {
                widgets::actions::open_shell_target(&config_path().display().to_string());
            }
            SettingAction::ReloadConfig => {
                self.reload_config();
            }
            SettingAction::QuitApp => {
                self.teardown_child_windows();
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
                return;
            }
        }

        if cfg_changed {
            save_config(&self.cfg);
            self.redraw();
        }
        if sync_dock {
            self.dock.sync(
                self.hwnd,
                WM_LP_OPEN_MONITOR,
                WM_LP_OPEN_SETTINGS,
                WM_LP_OPEN_LAUNCHER,
                WM_LP_OPEN_FILES,
                &self.cfg.dock,
                self.appbar.fullscreen_hidden,
            );
        }
        if sync_widget {
            if self.cfg.monitor.show_widget {
                self.sampler.sample_hardware(false);
            }
            self.widget.sync(
                self.hwnd,
                WM_LP_OPEN_MONITOR,
                WM_LP_OPEN_SETTINGS,
                WM_LP_WIDGET_POS_SAVED,
                &self.cfg.monitor,
                self.cfg.bar.height,
                &self.sampler.snapshot,
                self.appbar.fullscreen_hidden,
            );
            self.sync_sysmon_timer();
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
                | HitId::PowerMonitor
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
            HitId::Battery => widgets::actions::open_battery_settings(),
            HitId::Notifications => widgets::actions::open_notifications(),
            HitId::PowerToggle => {
                self.model.power_open = !self.model.power_open;
                self.redraw();
            }
            HitId::PowerMonitor => {
                self.model.power_open = false;
                self.redraw();
                self.open_monitor();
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
            HitId::PowerQuit => {
                self.teardown_child_windows();
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    fn handle_right_click(&mut self, id: Option<HitId>) {
        let Some(hit) = id else {
            self.open_settings();
            return;
        };
        match hit {
            HitId::Home => {
                if self.cfg.widgets.file_manager_path == "lightpie://files" {
                    self.open_files(None);
                } else if !self.cfg.widgets.file_manager_path.is_empty() {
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

        self.dock.sync(
            self.hwnd,
            WM_LP_OPEN_MONITOR,
            WM_LP_OPEN_SETTINGS,
            WM_LP_OPEN_LAUNCHER,
            WM_LP_OPEN_FILES,
            &self.cfg.dock,
            self.appbar.fullscreen_hidden,
        );
        self.widget.sync(
            self.hwnd,
            WM_LP_OPEN_MONITOR,
            WM_LP_OPEN_SETTINGS,
            WM_LP_WIDGET_POS_SAVED,
            &self.cfg.monitor,
            self.cfg.bar.height,
            &self.sampler.snapshot,
            self.appbar.fullscreen_hidden,
        );
        self.sync_sysmon_timer();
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
    let target = HWND(target_raw as *mut core::ffi::c_void);
    if event == EVENT_SYSTEM_FOREGROUND {
        unsafe {
            let _ = PostMessageW(Some(target), WM_LP_ACTIVE_WINDOW, WPARAM(0), LPARAM(0));
            let _ = PostMessageW(Some(target), WM_LP_DOCK_SYNC, WPARAM(0), LPARAM(0));
        }
    } else if event == EVENT_OBJECT_NAMECHANGE {
        if id_object == OBJID_WINDOW.0
            && id_child == 0
            && !hwnd.0.is_null()
            && unsafe { GetForegroundWindow() } == hwnd
        {
            unsafe {
                let _ = PostMessageW(Some(target), WM_LP_ACTIVE_WINDOW, WPARAM(0), LPARAM(0));
            }
        }
    } else if event == EVENT_SYSTEM_MINIMIZESTART || event == EVENT_SYSTEM_MINIMIZEEND {
        unsafe {
            let _ = PostMessageW(Some(target), WM_LP_DOCK_SYNC, WPARAM(0), LPARAM(0));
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
                    let mut changed = next.short != state.model.clock.short
                        || next.full != state.model.clock.full;
                    state.model.clock = next;
                    if state.cfg.widgets.battery {
                        let bat = widgets::battery::query_battery();
                        if bat != state.model.battery {
                            state.model.battery = bat;
                            changed = true;
                        }
                    }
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
                TIMER_SYSMON => {
                    if !state.appbar.fullscreen_hidden {
                        let detailed = state.sysmon_hwnd.is_some();
                        state.sampler.sample_hardware(detailed);
                        if state.widget.is_visible() {
                            state.widget.update(&state.sampler.snapshot);
                        }
                        if detailed {
                            let procs = state.sampler.sample_processes();
                            update_system_monitor(state.sysmon_hwnd, &state.sampler.snapshot, procs);
                        }
                        state.dock_tick = state.dock_tick.wrapping_add(1);
                        if state.cfg.dock.enabled && state.dock_tick % 3 == 0 {
                            state.dock.refresh_running();
                        }
                    }
                }
                TIMER_DOCK_DEBOUNCE => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_DOCK_DEBOUNCE);
                    }
                    if state.cfg.dock.enabled && !state.appbar.fullscreen_hidden {
                        state.dock.refresh_running();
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

        WM_LP_DOCK_SYNC => {
            if state.cfg.dock.enabled && !state.appbar.fullscreen_hidden {
                unsafe {
                    SetTimer(Some(hwnd), TIMER_DOCK_DEBOUNCE, 180, None);
                }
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

        WM_LP_OPEN_MONITOR => {
            state.open_monitor();
            LRESULT(0)
        }

        WM_LP_OPEN_LAUNCHER => {
            state.open_launcher(wparam.0 != 0);
            LRESULT(0)
        }

        WM_LP_LAUNCHER_CLOSED => {
            state.launcher_hwnd = None;
            trim_working_set();
            LRESULT(0)
        }

        WM_LP_OPEN_FILES => {
            state.open_files(None);
            LRESULT(0)
        }

        WM_LP_FILES_CLOSED => {
            state.files_hwnd = None;
            trim_working_set();
            LRESULT(0)
        }

        WM_POWERBROADCAST => {
            if state.cfg.widgets.battery {
                let bat = widgets::battery::query_battery();
                if bat != state.model.battery {
                    state.model.battery = bat;
                    state.redraw();
                }
            }
            LRESULT(1)
        }

        WM_COPYDATA => {
            if lparam.0 != 0 {
                let cds = unsafe { &*(lparam.0 as *const CopyDataStruct) };
                if cds.dw_data == COPYDATA_OPEN_FILES {
                    let path_opt = if cds.cb_data > 0 && !cds.lp_data.is_null() {
                        let slice =
                            unsafe { std::slice::from_raw_parts(cds.lp_data, cds.cb_data as usize) };
                        let s = String::from_utf8_lossy(slice).trim().to_string();
                        if s.is_empty() { None } else { Some(PathBuf::from(s)) }
                    } else {
                        None
                    };
                    state.open_files(path_opt);
                    return LRESULT(1);
                }
            }
            LRESULT(0)
        }

        WM_LP_REFRESH_PROCS => {
            if state.sysmon_hwnd.is_some() {
                let procs = state.sampler.sample_processes();
                update_system_monitor(state.sysmon_hwnd, &state.sampler.snapshot, procs);
            }
            LRESULT(0)
        }

        WM_LP_WIDGET_POS_SAVED => {
            state.cfg.monitor.widget_x = wparam.0 as i32;
            state.cfg.monitor.widget_y = lparam.0 as i32;
            save_config(&state.cfg);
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

        WM_LP_MONITOR_CLOSED => {
            state.sysmon_hwnd = None;
            state.sync_sysmon_timer();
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
            state.dock.on_display_change(&state.cfg.dock);
            LRESULT(0)
        }

        WM_LP_HANDOFF_EXIT => unsafe {
            state.handoff_exit = true;
            state.teardown_child_windows();
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        },

        WM_CLOSE => unsafe {
            state.teardown_child_windows();
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        },

        WM_DESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_CLOCK);
            let _ = KillTimer(Some(hwnd), TIMER_TRIM_WS);
            let _ = KillTimer(Some(hwnd), TIMER_BT_REFRESH);
            let _ = KillTimer(Some(hwnd), TIMER_FULLSCREEN_WATCH);
            let _ = KillTimer(Some(hwnd), TIMER_SYSMON);
            let _ = KillTimer(Some(hwnd), TIMER_DOCK_DEBOUNCE);
            if !state.dev_notify.0.is_null() {
                let _ = UnregisterDeviceNotification(state.dev_notify);
            }
            if !state.hook_fg.0.is_null() {
                let _ = UnhookWinEvent(state.hook_fg);
            }
            if !state.hook_name.0.is_null() {
                let _ = UnhookWinEvent(state.hook_name);
            }
            if !state.hook_min.0.is_null() {
                let _ = UnhookWinEvent(state.hook_min);
            }
            state.teardown_child_windows();
            state.restore_windows_defaults_on_quit();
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
            let _ = PostMessageW(Some(prev), WM_LP_HANDOFF_EXIT, WPARAM(0), LPARAM(0));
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
    let flag_monitor = args.iter().any(|a| a == "--monitor");
    let files_arg_idx = args.iter().position(|a| a == "--files");
    let flag_files = files_arg_idx.is_some();
    let files_initial_path: Option<PathBuf> = files_arg_idx
        .and_then(|i| args.get(i + 1))
        .filter(|s| !s.starts_with("--") && !s.trim().is_empty())
        .map(|s| PathBuf::from(s.trim().trim_matches('"')));
    let flag_elevate_setup = args.iter().any(|a| a == "--elevate-setup");
    let flag_elevate_only = args.iter().any(|a| a == "--elevate-only");
    let flag_disable_admin_boot = args.iter().any(|a| a == "--disable-admin-boot");
    let flag_remove_admin_boot = args.iter().any(|a| a == "--remove-admin-boot");
    let flag_set_taskmgr = args.iter().any(|a| a == "--set-taskmgr");
    let flag_unset_taskmgr = args.iter().any(|a| a == "--unset-taskmgr");
    let flag_reconnect_taskmgr = args.iter().any(|a| a == "--reconnect-taskmgr");
    let flag_restore_taskmgr_only = args.iter().any(|a| a == "--restore-taskmgr-only");
    let is_handoff = flag_elevate_setup
        || flag_elevate_only
        || flag_disable_admin_boot
        || flag_remove_admin_boot
        || flag_set_taskmgr
        || flag_unset_taskmgr
        || flag_reconnect_taskmgr;

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    if flag_restore_taskmgr_only {
        let _ = privileges::set_taskmgr_replaced(false);
        unsafe { CoUninitialize() };
        return;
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
        } else if flag_set_taskmgr || flag_reconnect_taskmgr {
            if privileges::set_taskmgr_replaced(true) && flag_set_taskmgr {
                let mut c = load_config();
                c.monitor.replace_taskmgr = true;
                save_config(&c);
            }
        } else if flag_unset_taskmgr {
            if privileges::set_taskmgr_replaced(false) {
                let mut c = load_config();
                c.monitor.replace_taskmgr = false;
                save_config(&c);
            }
        }
        close_previous_instance_and_wait();
    }

    unsafe {
        let existing_win = FindWindowW(w!("LightPieStatusBarClass"), w!("Light Pie"))
            .ok()
            .filter(|h| !h.0.is_null());
        let mutex_res = CreateMutexW(None, false, w!("Local\\LightPieSingleInstance"));
        let err = GetLastError();
        let already_running = existing_win.is_some()
            || mutex_res.is_err()
            || err == ERROR_ALREADY_EXISTS
            || err == ERROR_ACCESS_DENIED;
        if already_running {
            if let Some(existing) = existing_win.or_else(|| {
                FindWindowW(w!("LightPieStatusBarClass"), w!("Light Pie"))
                    .ok()
                    .filter(|h| !h.0.is_null())
            }) {
                let _ = AllowSetForegroundWindow(u32::MAX);
                if flag_files {
                    let path_bytes = files_initial_path
                        .as_ref()
                        .map(|p| p.display().to_string().into_bytes())
                        .unwrap_or_default();
                    let cds = CopyDataStruct {
                        dw_data: COPYDATA_OPEN_FILES,
                        cb_data: path_bytes.len() as u32,
                        lp_data: if path_bytes.is_empty() {
                            std::ptr::null()
                        } else {
                            path_bytes.as_ptr()
                        },
                    };
                    let _ = SendMessageW(
                        existing,
                        WM_COPYDATA,
                        Some(WPARAM(0)),
                        Some(LPARAM(&cds as *const CopyDataStruct as isize)),
                    );
                } else if flag_monitor {
                    let _ = PostMessageW(Some(existing), WM_LP_OPEN_MONITOR, WPARAM(0), LPARAM(0));
                } else {
                    let _ = PostMessageW(Some(existing), WM_LP_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
                }
            }
            CoUninitialize();
            return;
        }
        let _mutex = mutex_res;
    }

    reset_log();
    let mut cfg = load_config();
    let theme = cfg.theme.resolve();

    // If Task Manager replacement is enabled in config and we started non-elevated,
    // seamlessly reconnect via elevated logon task (zero UAC) or one-time UAC prompt.
    if !is_handoff
        && !flag_files
        && !flag_monitor
        && cfg.monitor.replace_taskmgr
        && !privileges::is_process_elevated()
        && !privileges::is_taskmgr_replaced()
    {
        if privileges::run_elevated_task_if_available() {
            unsafe { CoUninitialize() };
            return;
        }
        if privileges::request_uac_relaunch("--reconnect-taskmgr") {
            unsafe { CoUninitialize() };
            return;
        }
    }

    let mut sys = SystemStatus::query();
    if sys.is_elevated && cfg.monitor.replace_taskmgr && !sys.taskmgr_replaced {
        if privileges::set_taskmgr_replaced(true) {
            sys.taskmgr_replaced = true;
        }
    }
    if cfg.widgets.default_file_manager && !sys.files_default {
        if privileges::set_files_default(true) {
            sys.files_default = true;
        }
    } else if !cfg.widgets.default_file_manager && sys.files_default {
        cfg.widgets.default_file_manager = true;
        save_config(&cfg);
    }

    register_settings_class();
    register_dock_classes();
    register_launcher_class();
    register_files_class();
    register_monitor_classes();

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cursor_arrow = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let cursor_hand = unsafe { LoadCursorW(None, IDC_HAND).unwrap_or_default() };

    let app_icon = unsafe { LoadIconW(Some(hinst.into()), windows::core::PCWSTR(1 as *const u16)).unwrap_or_default() };
    let class_name = w!("LightPieStatusBarClass");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst.into(),
        hIcon: app_icon,
        hIconSm: app_icon,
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
    // Allow non-elevated callers (Explorer Win+E, Ctrl+Shift+Esc, CLI flags) to message an elevated instance.
    unsafe {
        for msg in [
            WM_COPYDATA,
            WM_LP_OPEN_FILES,
            WM_LP_OPEN_SETTINGS,
            WM_LP_OPEN_MONITOR,
            WM_LP_OPEN_LAUNCHER,
            WM_LP_HANDOFF_EXIT,
        ] {
            let _ = ChangeWindowMessageFilterEx(hwnd, msg, MSGFLT_ALLOW, None);
        }
    }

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

    let (hook_fg, hook_name, hook_min) = unsafe {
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
        let h3 = SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            None,
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        (h1, h2, h3)
    };

    let mut model = BarModel::default();
    model.clock = widgets::query_clock(cfg.clock.use_24h);
    if cfg.widgets.battery {
        model.battery = widgets::battery::query_battery();
    }
    std::thread::spawn(privileges::ensure_pinned_to_taskbar);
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

    let sampler = SystemSampler::new();
    let mut dock = DockController::new();
    dock.sync(
        hwnd,
        WM_LP_OPEN_MONITOR,
        WM_LP_OPEN_SETTINGS,
        WM_LP_OPEN_LAUNCHER,
        WM_LP_OPEN_FILES,
        &cfg.dock,
        appbar.fullscreen_hidden,
    );

    let mut widget = MonitorWidget::new();
    widget.sync(
        hwnd,
        WM_LP_OPEN_MONITOR,
        WM_LP_OPEN_SETTINGS,
        WM_LP_WIDGET_POS_SAVED,
        &cfg.monitor,
        cfg.bar.height,
        &sampler.snapshot,
        appbar.fullscreen_hidden,
    );

    let mut state = Box::new(AppState {
        hwnd,
        cfg,
        theme,
        sys,
        appbar,
        renderer,
        model,
        media_ctrl,
        dock,
        widget,
        sampler,
        sysmon_timer_active: false,
        settings_hwnd: None,
        sysmon_hwnd: None,
        launcher_hwnd: None,
        files_hwnd: None,
        tracking_mouse: false,
        cursor_arrow,
        cursor_hand,
        hook_fg,
        hook_name,
        hook_min,
        dock_tick: 0,
        dev_notify,
        handoff_exit: false,
    });

    state.redraw();
    state.schedule_clock_timer();
    state.sync_sysmon_timer();

    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    log_line(&format!(
        "ready pid={} elevated={} boot={} admin_boot={} taskmgr={} dock={} widget={} hwnd=0x{:X} visible={} size={}x{} dpi={}",
        std::process::id(),
        state.sys.is_elevated,
        state.sys.start_at_boot,
        state.sys.admin_at_boot,
        state.sys.taskmgr_replaced,
        state.cfg.dock.enabled,
        state.cfg.monitor.show_widget,
        hwnd.0 as usize,
        visible,
        state.appbar.width,
        state.appbar.height,
        state.appbar.dpi,
    ));

    if flag_files {
        state.open_files(files_initial_path);
    }

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        SetTimer(Some(hwnd), TIMER_TRIM_WS, 1800, None);

        if flag_monitor {
            let _ = PostMessageW(Some(hwnd), WM_LP_OPEN_MONITOR, WPARAM(0), LPARAM(0));
        } else if flag_settings || (is_handoff && !flag_reconnect_taskmgr) {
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

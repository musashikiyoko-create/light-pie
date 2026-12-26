use windows::Win32::Graphics::Gdi::{
    DeleteObject, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT, HGDIOBJ,
};
use windows::core::Result as WinResult;

use crate::canvas::{Canvas, make_font, resolve_gdi_ui_face};
use crate::config::{Config, ResolvedTheme, Rgba};
use crate::widgets::ClockState;
use crate::widgets::active_window::{ActiveWindowInfo, truncate_chars};
use crate::widgets::battery::BatteryState;
use crate::widgets::bluetooth::BluetoothState;
use crate::widgets::desktops::DesktopsState;
use crate::widgets::media::MediaState;
use crate::widgets::network::NetworkKind;
use crate::widgets::volume::VolumeState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitId {
    Home,
    Desktop(usize),
    ActiveWindow,
    Clock,
    MediaPrev,
    MediaPlay,
    MediaNext,
    BluetoothDevice(usize),
    BluetoothOverflow,
    Wifi,
    Volume,
    Battery,
    Notifications,
    PowerToggle,
    PowerMonitor,
    PowerSettings,
    PowerLock,
    PowerSleep,
    PowerReload,
    PowerQuit,
}

#[derive(Debug, Clone, Copy)]
pub struct HitBox {
    pub id: HitId,
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl HitBox {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

#[derive(Default)]
pub struct BarModel {
    pub active_window: ActiveWindowInfo,
    pub desktops: DesktopsState,
    pub clock: ClockState,
    pub show_full_date: bool,
    pub media: MediaState,
    pub bluetooth: BluetoothState,
    pub network: NetworkKind,
    pub show_wifi_label: bool,
    pub volume: VolumeState,
    pub battery: BatteryState,
    pub power_open: bool,
    pub hovered: Option<HitId>,
    pub pressed: Option<HitId>,
}

struct FontSet {
    ui: HFONT,
    ui_medium: HFONT,
    ui_semibold: HFONT,
    ui_small: HFONT,
    icon: HFONT,
    icon_sm: HFONT,
    ui_face: String,
    icon_face: String,
}

impl FontSet {
    fn create(theme: &ResolvedTheme, dpi: u32) -> Self {
        let scale = dpi.max(96) as f32 / 96.0;
        let regular = resolve_gdi_ui_face(&theme.ui_font, false);
        let semibold = resolve_gdi_ui_face(&theme.ui_font, true);
        Self {
            ui: make_font(&regular, 12.5, scale, FW_NORMAL.0 as i32),
            ui_medium: make_font(&regular, 12.5, scale, FW_MEDIUM.0 as i32),
            ui_semibold: make_font(&semibold, 12.5, scale, FW_SEMIBOLD.0 as i32),
            ui_small: make_font(&regular, 11.5, scale, FW_MEDIUM.0 as i32),
            icon: make_font(&theme.icon_font, 14.0, scale, FW_NORMAL.0 as i32),
            icon_sm: make_font(&theme.icon_font, 12.0, scale, FW_NORMAL.0 as i32),
            ui_face: theme.ui_font.clone(),
            icon_face: theme.icon_font.clone(),
        }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.ui,
                self.ui_medium,
                self.ui_semibold,
                self.ui_small,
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

pub struct Renderer {
    canvas: Canvas,
    fonts: FontSet,
    pub dpi: u32,
    pub hitboxes: Vec<HitBox>,
}

impl Renderer {
    pub fn new(theme: &ResolvedTheme) -> WinResult<Self> {
        Ok(Self {
            canvas: Canvas::new(640, 64)?,
            fonts: FontSet::create(theme, 96),
            dpi: 96,
            hitboxes: Vec::with_capacity(24),
        })
    }

    pub fn reload_fonts(&mut self, theme: &ResolvedTheme) {
        self.fonts = FontSet::create(theme, self.dpi);
    }

    pub fn ensure_surface(&mut self, width: i32, height: i32, dpi: u32) -> WinResult<()> {
        let eff_dpi = dpi.max(96);
        if self.dpi != eff_dpi {
            self.dpi = eff_dpi;
            let theme = ResolvedTheme {
                background_abgr: 0,
                background: Rgba::from_u32(0),
                border: Rgba::from_u32(0),
                surface_hover: Rgba::from_u32(0),
                surface_active: Rgba::from_u32(0),
                text: Rgba::from_u32(0),
                text_muted: Rgba::from_u32(0),
                accent: Rgba::from_u32(0),
                accent_text: Rgba::from_u32(0),
                danger: Rgba::from_u32(0),
                ui_font: self.fonts.ui_face.clone(),
                icon_font: self.fonts.icon_face.clone(),
            };
            self.fonts = FontSet::create(&theme, eff_dpi);
        }
        self.canvas.ensure_size(width, height)
    }

    pub fn hit_test(&self, logical_x: f32, logical_y: f32) -> Option<HitId> {
        self.hitboxes
            .iter()
            .rev()
            .find(|hb| hb.contains(logical_x, logical_y))
            .map(|hb| hb.id)
    }

    pub fn blit_to(&self, target_hdc: HDC) {
        self.canvas.blit_to(target_hdc);
    }

    pub fn render(&mut self, cfg: &Config, theme: &ResolvedTheme, model: &BarModel) {
        if !self.canvas.is_ready() {
            return;
        }

        let scale = self.dpi.max(96) as f32 / 96.0;
        let lw = self.canvas.phys_w as f32 / scale;
        let lh = self.canvas.phys_h as f32 / scale;
        let pill_top = 4.0f32;
        let pill_bot = (lh - 5.0).max(pill_top + 18.0);
        let pill_h = pill_bot - pill_top;

        self.hitboxes.clear();

        let clear_px = if cfg.bar.blur {
            0x0000_0000u32
        } else {
            theme.background.premul_bgra()
        };
        self.canvas.clear(clear_px);
        self.canvas
            .fill_rect(0.0, lh - 1.0, lw, lh, theme.border, scale);

        // Center clock
        let mut center_left = lw * 0.5;
        let mut center_right = lw * 0.5;
        if cfg.widgets.clock {
            let clock_text = if model.show_full_date {
                &model.clock.full
            } else {
                &model.clock.short
            };
            let tw = self
                .canvas
                .measure_text(clock_text, self.fonts.ui_semibold, scale);
            let w = (tw + 24.0).max(54.0);
            let x0 = ((lw - w) * 0.5).round();
            let x1 = x0 + w;
            center_left = x0;
            center_right = x1;

            self.draw_pill_bg(
                x0,
                pill_top,
                x1,
                pill_bot,
                6.0,
                HitId::Clock,
                false,
                theme,
                model,
                scale,
            );
            self.canvas.draw_text(
                clock_text,
                self.fonts.ui_semibold,
                x0,
                pill_top,
                w,
                pill_h,
                theme.text,
                true,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: HitId::Clock,
                left: x0,
                top: pill_top,
                right: x1,
                bottom: pill_bot,
            });
        }

        // Left zone: home, optional workspace switcher, active window
        let left_limit = (center_left - 16.0).max(160.0);
        let mut lx = 8.0f32;

        if cfg.widgets.home && lx + 30.0 <= left_limit {
            let w = 28.0;
            self.draw_pill_bg(
                lx,
                pill_top,
                lx + w,
                pill_bot,
                6.0,
                HitId::Home,
                false,
                theme,
                model,
                scale,
            );
            self.canvas.draw_text(
                "\u{E80F}",
                self.fonts.icon,
                lx,
                pill_top,
                w,
                pill_h,
                theme.text,
                true,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: HitId::Home,
                left: lx,
                top: pill_top,
                right: lx + w,
                bottom: pill_bot,
            });
            lx += w + 6.0;
        }

        if cfg.widgets.virtual_desktops && !model.desktops.desktops.is_empty() {
            for d in &model.desktops.desktops {
                let default_name = format!("Desktop {}", d.index + 1);
                let label = if d.name == default_name {
                    format!("{}", d.index + 1)
                } else {
                    truncate_chars(&d.name, 12)
                };
                let font = if d.is_active {
                    self.fonts.ui_semibold
                } else {
                    self.fonts.ui_medium
                };
                let tw = self.canvas.measure_text(&label, font, scale);
                let w = (tw + 14.0).max(24.0);
                if lx + w > left_limit {
                    break;
                }
                let id = HitId::Desktop(d.index);
                self.draw_pill_bg(
                    lx,
                    pill_top,
                    lx + w,
                    pill_bot,
                    5.0,
                    id,
                    d.is_active,
                    theme,
                    model,
                    scale,
                );
                let col = if d.is_active {
                    theme.accent_text
                } else if model.hovered == Some(id) {
                    theme.text
                } else {
                    theme.text_muted
                };
                self.canvas
                    .draw_text(&label, font, lx, pill_top, w, pill_h, col, true, false, scale);
                self.hitboxes.push(HitBox {
                    id,
                    left: lx,
                    top: pill_top,
                    right: lx + w,
                    bottom: pill_bot,
                });
                lx += w + 4.0;
            }
            lx += 2.0;
        }

        if cfg.widgets.active_window && !model.active_window.title.is_empty() {
            let avail = left_limit - lx - 12.0;
            if avail >= 64.0 {
                if lx > 10.0 {
                    self.canvas.fill_rect(
                        lx,
                        pill_top + 5.0,
                        lx + 1.0,
                        pill_bot - 5.0,
                        theme.border,
                        scale,
                    );
                    lx += 9.0;
                }

                let display = if !model.active_window.process_name.is_empty()
                    && !model
                        .active_window
                        .title
                        .to_lowercase()
                        .contains(&model.active_window.process_name.to_lowercase())
                {
                    format!(
                        "{}  ·  {}",
                        model.active_window.process_name, model.active_window.title
                    )
                } else {
                    model.active_window.title.clone()
                };

                let max_text_w = (left_limit - lx - 18.0).max(40.0);
                let measured = self.canvas.measure_text(&display, self.fonts.ui, scale);
                let w = (measured.min(max_text_w) + 16.0).min(left_limit - lx);

                self.draw_pill_bg(
                    lx,
                    pill_top,
                    lx + w,
                    pill_bot,
                    6.0,
                    HitId::ActiveWindow,
                    false,
                    theme,
                    model,
                    scale,
                );
                self.canvas.draw_text(
                    &display,
                    self.fonts.ui,
                    lx + 8.0,
                    pill_top,
                    (w - 16.0).max(16.0),
                    pill_h,
                    if model.hovered == Some(HitId::ActiveWindow) {
                        theme.text
                    } else {
                        theme.text_muted
                    },
                    false,
                    true,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: HitId::ActiveWindow,
                    left: lx,
                    top: pill_top,
                    right: lx + w,
                    bottom: pill_bot,
                });
            }
        }

        // Right zone (right-to-left)
        let right_limit = (center_right + 16.0).min(lw - 80.0);
        let mut rx = lw - 8.0;

        if cfg.widgets.power_menu {
            let w = 28.0;
            let x0 = rx - w;
            if x0 >= right_limit {
                self.draw_pill_bg(
                    x0,
                    pill_top,
                    rx,
                    pill_bot,
                    6.0,
                    HitId::PowerToggle,
                    model.power_open,
                    theme,
                    model,
                    scale,
                );
                let icon_col = if model.power_open {
                    theme.accent_text
                } else {
                    theme.text
                };
                self.canvas.draw_text(
                    "\u{E7E8}",
                    self.fonts.icon,
                    x0,
                    pill_top,
                    w,
                    pill_h,
                    icon_col,
                    true,
                    false,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: HitId::PowerToggle,
                    left: x0,
                    top: pill_top,
                    right: rx,
                    bottom: pill_bot,
                });
                rx = x0 - 4.0;
            }

            if model.power_open {
                let items: [(HitId, &str, &str, bool); 6] = [
                    (HitId::PowerQuit, "\u{E711}", "Quit", true),
                    (HitId::PowerReload, "\u{E72C}", "Reload", false),
                    (HitId::PowerSleep, "\u{E708}", "Sleep", false),
                    (HitId::PowerLock, "\u{E72E}", "Lock", false),
                    (HitId::PowerMonitor, "\u{E9D9}", "Monitor", false),
                    (HitId::PowerSettings, "\u{E713}", "Settings", false),
                ];
                for (id, icon, label, is_danger) in items {
                    let tw = self.canvas.measure_text(label, self.fonts.ui_small, scale);
                    let w = 8.0 + 14.0 + 4.0 + tw + 8.0;
                    let x0 = rx - w;
                    if x0 < right_limit {
                        break;
                    }
                    self.draw_pill_bg(
                        x0, pill_top, rx, pill_bot, 5.0, id, false, theme, model, scale,
                    );
                    let col = if is_danger { theme.danger } else { theme.text };
                    self.canvas.draw_text(
                        icon,
                        self.fonts.icon_sm,
                        x0 + 6.0,
                        pill_top,
                        14.0,
                        pill_h,
                        col,
                        true,
                        false,
                        scale,
                    );
                    self.canvas.draw_text(
                        label,
                        self.fonts.ui_small,
                        x0 + 23.0,
                        pill_top,
                        tw + 4.0,
                        pill_h,
                        col,
                        false,
                        false,
                        scale,
                    );
                    self.hitboxes.push(HitBox {
                        id,
                        left: x0,
                        top: pill_top,
                        right: rx,
                        bottom: pill_bot,
                    });
                    rx = x0 - 3.0;
                }
                rx -= 3.0;
            }
        }

        // Notifications
        {
            let w = 28.0;
            let x0 = rx - w;
            if x0 >= right_limit {
                self.draw_pill_bg(
                    x0,
                    pill_top,
                    rx,
                    pill_bot,
                    6.0,
                    HitId::Notifications,
                    false,
                    theme,
                    model,
                    scale,
                );
                self.canvas.draw_text(
                    "\u{EA8F}",
                    self.fonts.icon,
                    x0,
                    pill_top,
                    w,
                    pill_h,
                    theme.text,
                    true,
                    false,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: HitId::Notifications,
                    left: x0,
                    top: pill_top,
                    right: rx,
                    bottom: pill_bot,
                });
                rx = x0 - 4.0;
            }
        }

        // Battery (top-right, auto-hides on desktops without a battery)
        if cfg.widgets.battery && model.battery.present {
            let bat_txt = format!("{}%", model.battery.percent);
            let tw = self
                .canvas
                .measure_text(&bat_txt, self.fonts.ui_medium, scale);
            let w = 8.0 + 16.0 + 5.0 + tw + 9.0;
            let x0 = rx - w;
            if x0 >= right_limit {
                self.draw_pill_bg(
                    x0,
                    pill_top,
                    rx,
                    pill_bot,
                    6.0,
                    HitId::Battery,
                    false,
                    theme,
                    model,
                    scale,
                );
                let low = !model.battery.charging && model.battery.percent <= 20;
                if low
                    && model.hovered != Some(HitId::Battery)
                    && model.pressed != Some(HitId::Battery)
                {
                    self.canvas.fill_rounded_rect(
                        x0,
                        pill_top,
                        rx,
                        pill_bot,
                        6.0,
                        Rgba::from_u32(0xFF6B6B22),
                        scale,
                    );
                }
                let icon_col = if low {
                    theme.danger
                } else if model.battery.charging {
                    Rgba::from_u32(0x6CCB5FFF)
                } else {
                    theme.text
                };
                let txt_col = if low { theme.danger } else { theme.text };
                self.canvas.draw_text(
                    model.battery.icon(),
                    self.fonts.icon,
                    x0 + 7.0,
                    pill_top,
                    16.0,
                    pill_h,
                    icon_col,
                    true,
                    false,
                    scale,
                );
                self.canvas.draw_text(
                    &bat_txt,
                    self.fonts.ui_medium,
                    x0 + 27.0,
                    pill_top,
                    tw + 4.0,
                    pill_h,
                    txt_col,
                    false,
                    false,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: HitId::Battery,
                    left: x0,
                    top: pill_top,
                    right: rx,
                    bottom: pill_bot,
                });
                rx = x0 - 4.0;
            }
        }

        // Volume
        if cfg.widgets.volume {
            let vol_txt = if !model.volume.available {
                "--".to_string()
            } else if model.volume.muted {
                "Muted".to_string()
            } else {
                format!("{}%", model.volume.level)
            };
            let tw = self
                .canvas
                .measure_text(&vol_txt, self.fonts.ui_medium, scale);
            let w = 8.0 + 16.0 + 5.0 + tw + 9.0;
            let x0 = rx - w;
            if x0 >= right_limit {
                self.draw_pill_bg(
                    x0,
                    pill_top,
                    rx,
                    pill_bot,
                    6.0,
                    HitId::Volume,
                    false,
                    theme,
                    model,
                    scale,
                );
                if model.volume.muted
                    && model.hovered != Some(HitId::Volume)
                    && model.pressed != Some(HitId::Volume)
                {
                    self.canvas.fill_rounded_rect(
                        x0,
                        pill_top,
                        rx,
                        pill_bot,
                        6.0,
                        Rgba::from_u32(0xFF6B6B22),
                        scale,
                    );
                }
                let col = if model.volume.muted {
                    theme.danger
                } else {
                    theme.text
                };
                self.canvas.draw_text(
                    model.volume.icon(),
                    self.fonts.icon,
                    x0 + 7.0,
                    pill_top,
                    16.0,
                    pill_h,
                    col,
                    true,
                    false,
                    scale,
                );
                self.canvas.draw_text(
                    &vol_txt,
                    self.fonts.ui_medium,
                    x0 + 27.0,
                    pill_top,
                    tw + 4.0,
                    pill_h,
                    col,
                    false,
                    false,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: HitId::Volume,
                    left: x0,
                    top: pill_top,
                    right: rx,
                    bottom: pill_bot,
                });
                rx = x0 - 4.0;
            }
        }

        // Wi-Fi / Ethernet
        if cfg.widgets.wifi {
            let show_txt = model.show_wifi_label;
            let ssid_label = if show_txt {
                truncate_chars(&model.network.short_label(), 16)
            } else {
                String::new()
            };
            let tw = if show_txt {
                self.canvas
                    .measure_text(&ssid_label, self.fonts.ui_medium, scale)
            } else {
                0.0
            };
            let w = if show_txt {
                8.0 + 16.0 + 6.0 + tw + 9.0
            } else {
                30.0
            };
            let x0 = rx - w;
            if x0 >= right_limit {
                self.draw_pill_bg(
                    x0,
                    pill_top,
                    rx,
                    pill_bot,
                    6.0,
                    HitId::Wifi,
                    false,
                    theme,
                    model,
                    scale,
                );
                let icon_col = match model.network {
                    NetworkKind::Disconnected => theme.text_muted,
                    _ => theme.text,
                };
                if show_txt {
                    self.canvas.draw_text(
                        model.network.icon(),
                        self.fonts.icon,
                        x0 + 8.0,
                        pill_top,
                        16.0,
                        pill_h,
                        icon_col,
                        true,
                        false,
                        scale,
                    );
                    self.canvas.draw_text(
                        &ssid_label,
                        self.fonts.ui_medium,
                        x0 + 29.0,
                        pill_top,
                        tw + 4.0,
                        pill_h,
                        theme.text,
                        false,
                        false,
                        scale,
                    );
                } else {
                    self.canvas.draw_text(
                        model.network.icon(),
                        self.fonts.icon,
                        x0,
                        pill_top,
                        w,
                        pill_h,
                        icon_col,
                        true,
                        false,
                        scale,
                    );
                }
                self.hitboxes.push(HitBox {
                    id: HitId::Wifi,
                    left: x0,
                    top: pill_top,
                    right: rx,
                    bottom: pill_bot,
                });
                rx = x0 - 4.0;
            }
        }

        // Connected Bluetooth devices
        if cfg.widgets.bluetooth && !model.bluetooth.devices.is_empty() {
            let max_icons = cfg.widgets.bluetooth_max_icons.clamp(1, 6);
            let total = model.bluetooth.devices.len();
            let visible = total.min(max_icons);
            let overflow = total.saturating_sub(visible);

            let icon_w = 26.0f32;
            let overflow_lbl = (overflow > 0).then(|| format!("+{overflow}"));
            let overflow_w = overflow_lbl
                .as_deref()
                .map(|lbl| (self.canvas.measure_text(lbl, self.fonts.ui_small, scale) + 12.0).max(24.0))
                .unwrap_or(0.0);
            let mut group_w = 6.0 + (visible as f32) * (icon_w + 2.0);
            if overflow_w > 0.0 {
                group_w += overflow_w + 2.0;
            }

            if rx - 30.0 >= right_limit {
                let group_right = rx;
                let group_left = (group_right - group_w).max(right_limit);
                self.canvas.fill_rounded_rect(
                    group_left,
                    pill_top,
                    group_right,
                    pill_bot,
                    6.0,
                    Rgba::from_u32(0xFFFFFF0B),
                    scale,
                );

                let mut bx = group_right - 3.0;
                if let Some(ref lbl) = overflow_lbl {
                    let x0 = bx - overflow_w;
                    if x0 >= group_left {
                        self.draw_pill_bg(
                            x0,
                            pill_top + 1.0,
                            bx,
                            pill_bot - 1.0,
                            5.0,
                            HitId::BluetoothOverflow,
                            false,
                            theme,
                            model,
                            scale,
                        );
                        self.canvas.draw_text(
                            lbl,
                            self.fonts.ui_small,
                            x0,
                            pill_top,
                            overflow_w,
                            pill_h,
                            theme.text_muted,
                            true,
                            false,
                            scale,
                        );
                        self.hitboxes.push(HitBox {
                            id: HitId::BluetoothOverflow,
                            left: x0,
                            top: pill_top,
                            right: bx,
                            bottom: pill_bot,
                        });
                        bx = x0 - 2.0;
                    }
                }

                for idx in (0..visible).rev() {
                    let x0 = bx - icon_w;
                    if x0 < group_left {
                        break;
                    }
                    let dev = &model.bluetooth.devices[idx];
                    let id = HitId::BluetoothDevice(idx);
                    if dev.muted && model.hovered != Some(id) && model.pressed != Some(id) {
                        self.canvas.fill_rounded_rect(
                            x0,
                            pill_top + 1.0,
                            bx,
                            pill_bot - 1.0,
                            5.0,
                            Rgba::from_u32(0xFF6B6B28),
                            scale,
                        );
                    } else {
                        self.draw_pill_bg(
                            x0,
                            pill_top + 1.0,
                            bx,
                            pill_bot - 1.0,
                            5.0,
                            id,
                            false,
                            theme,
                            model,
                            scale,
                        );
                    }
                    let icon_col = if dev.muted {
                        theme.danger
                    } else if model.hovered == Some(id) {
                        if dev.kind.is_audio() {
                            theme.accent
                        } else {
                            theme.danger
                        }
                    } else {
                        theme.text
                    };
                    self.canvas.draw_text(
                        dev.kind.icon(),
                        self.fonts.icon,
                        x0,
                        pill_top,
                        icon_w,
                        pill_h,
                        icon_col,
                        true,
                        false,
                        scale,
                    );
                    self.hitboxes.push(HitBox {
                        id,
                        left: x0,
                        top: pill_top,
                        right: bx,
                        bottom: pill_bot,
                    });
                    bx = x0 - 2.0;
                }

                rx = group_left - 4.0;
            }
        }

        // Media controls
        if cfg.widgets.media && model.media.active {
            let avail = rx - right_limit - 10.0;
            if avail >= 88.0 {
                rx -= 4.0;
                self.canvas.fill_rect(
                    rx,
                    pill_top + 5.0,
                    rx + 1.0,
                    pill_bot - 5.0,
                    theme.border,
                    scale,
                );
                rx -= 7.0;

                let btn_w = 24.0;
                let next_x0 = rx - btn_w;
                self.draw_pill_bg(
                    next_x0,
                    pill_top,
                    rx,
                    pill_bot,
                    5.0,
                    HitId::MediaNext,
                    false,
                    theme,
                    model,
                    scale,
                );
                self.canvas.draw_text(
                    "\u{E893}",
                    self.fonts.icon_sm,
                    next_x0,
                    pill_top,
                    btn_w,
                    pill_h,
                    theme.text_muted,
                    true,
                    false,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: HitId::MediaNext,
                    left: next_x0,
                    top: pill_top,
                    right: rx,
                    bottom: pill_bot,
                });
                rx = next_x0 - 2.0;

                let track_label = model.media.display_label(cfg.widgets.media_max_len);
                let max_track_w = (rx - right_limit - btn_w - 34.0).clamp(0.0, 220.0);
                let tw = if max_track_w >= 24.0 {
                    self.canvas
                        .measure_text(&track_label, self.fonts.ui, scale)
                        .min(max_track_w)
                } else {
                    0.0
                };
                let play_w = if tw > 0.0 {
                    7.0 + 14.0 + 6.0 + tw + 8.0
                } else {
                    26.0
                };
                let play_x0 = rx - play_w;
                self.draw_pill_bg(
                    play_x0,
                    pill_top,
                    rx,
                    pill_bot,
                    5.0,
                    HitId::MediaPlay,
                    false,
                    theme,
                    model,
                    scale,
                );
                let play_icon = if model.media.is_playing {
                    "\u{E769}"
                } else {
                    "\u{E768}"
                };
                let icon_col = if model.media.is_playing {
                    theme.accent
                } else {
                    theme.text
                };
                if tw > 0.0 {
                    self.canvas.draw_text(
                        play_icon,
                        self.fonts.icon_sm,
                        play_x0 + 7.0,
                        pill_top,
                        14.0,
                        pill_h,
                        icon_col,
                        true,
                        false,
                        scale,
                    );
                    self.canvas.draw_text(
                        &track_label,
                        self.fonts.ui,
                        play_x0 + 26.0,
                        pill_top,
                        tw + 2.0,
                        pill_h,
                        theme.text,
                        false,
                        true,
                        scale,
                    );
                } else {
                    self.canvas.draw_text(
                        play_icon,
                        self.fonts.icon_sm,
                        play_x0,
                        pill_top,
                        play_w,
                        pill_h,
                        icon_col,
                        true,
                        false,
                        scale,
                    );
                }
                self.hitboxes.push(HitBox {
                    id: HitId::MediaPlay,
                    left: play_x0,
                    top: pill_top,
                    right: rx,
                    bottom: pill_bot,
                });
                rx = play_x0 - 2.0;

                let prev_x0 = rx - btn_w;
                if prev_x0 >= right_limit {
                    self.draw_pill_bg(
                        prev_x0,
                        pill_top,
                        rx,
                        pill_bot,
                        5.0,
                        HitId::MediaPrev,
                        false,
                        theme,
                        model,
                        scale,
                    );
                    self.canvas.draw_text(
                        "\u{E892}",
                        self.fonts.icon_sm,
                        prev_x0,
                        pill_top,
                        btn_w,
                        pill_h,
                        theme.text_muted,
                        true,
                        false,
                        scale,
                    );
                    self.hitboxes.push(HitBox {
                        id: HitId::MediaPrev,
                        left: prev_x0,
                        top: pill_top,
                        right: rx,
                        bottom: pill_bot,
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pill_bg(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        radius: f32,
        id: HitId,
        accent_active: bool,
        theme: &ResolvedTheme,
        model: &BarModel,
        scale: f32,
    ) {
        let col = if accent_active {
            Some(theme.accent)
        } else if model.pressed == Some(id) {
            Some(theme.surface_active)
        } else if model.hovered == Some(id) {
            Some(theme.surface_hover)
        } else {
            None
        };
        if let Some(c) = col {
            self.canvas
                .fill_rounded_rect(left, top, right, bottom, radius, c, scale);
        }
    }
}

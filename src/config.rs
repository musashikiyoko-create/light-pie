use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn from_u32(v: u32) -> Self {
        Self {
            r: ((v >> 24) & 0xFF) as u8,
            g: ((v >> 16) & 0xFF) as u8,
            b: ((v >> 8) & 0xFF) as u8,
            a: (v & 0xFF) as u8,
        }
    }

    pub const fn premul_bgra(self) -> u32 {
        let a = self.a as u32;
        let r = (self.r as u32 * a + 127) / 255;
        let g = (self.g as u32 * a + 127) / 255;
        let b = (self.b as u32 * a + 127) / 255;
        (a << 24) | (r << 16) | (g << 8) | b
    }

    pub const fn is_dark(self) -> bool {
        (self.r as u32 * 299 + self.g as u32 * 587 + self.b as u32 * 114) < 128_000
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub bar: BarConfig,
    pub dock: DockConfig,
    pub monitor: MonitorConfig,
    pub theme: ThemeConfig,
    pub clock: ClockConfig,
    pub widgets: WidgetsConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    pub height: u32,
    pub reserve_space: bool,
    pub always_on_top: bool,
    pub blur: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DockPin {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub args: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockConfig {
    pub enabled: bool,
    pub show_left_island: bool,
    pub magnify: bool,
    pub auto_hide: bool,
    pub hide_windows_taskbar: bool,
    pub icon_size: u32,
    pub pins: Vec<DockPin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorConfig {
    pub show_widget: bool,
    pub widget_x: i32,
    pub widget_y: i32,
    pub replace_taskmgr: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub background: String,
    pub border: String,
    pub surface_hover: String,
    pub surface_active: String,
    pub text: String,
    pub text_muted: String,
    pub accent: String,
    pub accent_text: String,
    pub ui_font: String,
    pub icon_font: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockConfig {
    pub use_24h: bool,
    pub show_date_on_click: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetsConfig {
    pub home: bool,
    pub virtual_desktops: bool,
    pub active_window: bool,
    pub clock: bool,
    pub media: bool,
    pub bluetooth: bool,
    pub bluetooth_max_icons: usize,
    pub wifi: bool,
    pub volume: bool,
    pub battery: bool,
    pub power_menu: bool,
    pub active_window_max_len: usize,
    pub media_max_len: usize,
    pub file_manager_path: String,
    pub default_file_manager: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bar: BarConfig::default(),
            dock: DockConfig::default(),
            monitor: MonitorConfig::default(),
            theme: ThemeConfig::default(),
            clock: ClockConfig::default(),
            widgets: WidgetsConfig::default(),
        }
    }
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            height: 34,
            reserve_space: true,
            always_on_top: true,
            blur: true,
        }
    }
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_left_island: true,
            magnify: true,
            auto_hide: false,
            hide_windows_taskbar: true,
            icon_size: 40,
            pins: vec![
                DockPin {
                    name: "Light Pie".into(),
                    path: "lightpie://app".into(),
                    args: String::new(),
                },
                DockPin {
                    name: "Files".into(),
                    path: "lightpie://files".into(),
                    args: String::new(),
                },
                DockPin {
                    name: "Terminal".into(),
                    path: "wt.exe".into(),
                    args: String::new(),
                },
            ],
        }
    }
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            show_widget: true,
            widget_x: -1,
            widget_y: 52,
            replace_taskmgr: true,
        }
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            background: "#18181C9E".into(),
            border: "#FFFFFF16".into(),
            surface_hover: "#FFFFFF14".into(),
            surface_active: "#FFFFFF22".into(),
            text: "#FFFFFFEB".into(),
            text_muted: "#9498A4FF".into(),
            accent: "#4CC2FFFF".into(),
            accent_text: "#000000FF".into(),
            ui_font: "Segoe UI Variable".into(),
            icon_font: "Segoe Fluent Icons".into(),
        }
    }
}

impl Default for ClockConfig {
    fn default() -> Self {
        Self {
            use_24h: true,
            show_date_on_click: true,
        }
    }
}

impl Default for WidgetsConfig {
    fn default() -> Self {
        Self {
            home: true,
            virtual_desktops: false,
            active_window: true,
            clock: true,
            media: true,
            bluetooth: true,
            bluetooth_max_icons: 4,
            wifi: true,
            volume: true,
            battery: true,
            power_menu: true,
            active_window_max_len: 44,
            media_max_len: 28,
            file_manager_path: "explorer.exe".into(),
            default_file_manager: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedTheme {
    pub background_abgr: u32,
    pub background: Rgba,
    pub border: Rgba,
    pub surface_hover: Rgba,
    pub surface_active: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub danger: Rgba,
    pub ui_font: String,
    pub icon_font: String,
}

impl ThemeConfig {
    pub fn resolve(&self) -> ResolvedTheme {
        let bg_rgba = parse_hex_u32(&self.background, 0x18181C9E);
        let r = (bg_rgba >> 24) & 0xFF;
        let g = (bg_rgba >> 16) & 0xFF;
        let b = (bg_rgba >> 8) & 0xFF;
        let a = bg_rgba & 0xFF;
        let background_abgr = (a << 24) | (b << 16) | (g << 8) | r;

        ResolvedTheme {
            background_abgr,
            background: Rgba::from_u32(bg_rgba),
            border: Rgba::from_u32(parse_hex_u32(&self.border, 0xFFFFFF16)),
            surface_hover: Rgba::from_u32(parse_hex_u32(&self.surface_hover, 0xFFFFFF14)),
            surface_active: Rgba::from_u32(parse_hex_u32(&self.surface_active, 0xFFFFFF22)),
            text: Rgba::from_u32(parse_hex_u32(&self.text, 0xFFFFFFEB)),
            text_muted: Rgba::from_u32(parse_hex_u32(&self.text_muted, 0x9498A4FF)),
            accent: Rgba::from_u32(parse_hex_u32(&self.accent, 0x4CC2FFFF)),
            accent_text: Rgba::from_u32(parse_hex_u32(&self.accent_text, 0x000000FF)),
            danger: Rgba::from_u32(0xFF6B6BFF),
            ui_font: self.ui_font.clone(),
            icon_font: self.icon_font.clone(),
        }
    }
}

pub fn parse_hex_u32(s: &str, fallback: u32) -> u32 {
    let hex = s.trim().trim_start_matches('#');
    match hex.len() {
        6 => u32::from_str_radix(hex, 16)
            .ok()
            .map(|rgb| (rgb << 8) | 0xFF)
            .unwrap_or(fallback),
        8 => u32::from_str_radix(hex, 16).unwrap_or(fallback),
        _ => fallback,
    }
}

pub fn config_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join("lightpie.toml");
        if beside.exists() {
            return beside;
        }
        if let Some(parent2) = dir.parent().and_then(|p| p.parent()) {
            let root = parent2.join("lightpie.toml");
            if root.exists() {
                return root;
            }
        }
        return beside;
    }
    PathBuf::from("lightpie.toml")
}

pub fn load_config() -> Config {
    let path = config_path();
    if let Ok(content) = std::fs::read_to_string(&path)
        && let Ok(cfg) = toml::from_str::<Config>(&content)
    {
        return cfg;
    }
    Config::default()
}

pub fn save_config(cfg: &Config) {
    if let Ok(text) = toml::to_string_pretty(cfg) {
        let _ = std::fs::write(config_path(), text);
    }
}

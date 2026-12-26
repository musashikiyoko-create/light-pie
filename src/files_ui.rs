use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, DeleteObject, EndPaint, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, HFONT, HGDIOBJ,
    InvalidateRect, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDriveStringsW};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F5, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW,
    DestroyWindow, GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, HCURSOR, HTCAPTION, HTCLIENT,
    HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IsZoomed, LoadCursorW, LoadIconW, PostMessageW,
    RegisterClassExW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_CHAR, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_SIZE,
    WNDCLASSEXW, WS_EX_APPWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::appbar::{apply_acrylic, primary_dpi, primary_monitor_rect};
use crate::canvas::{Canvas, make_font};
use crate::config::Rgba;
use crate::icons::IconCache;
use crate::widgets::actions;

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const FILES_CLASS: PCWSTR = w!("LightPieFilesClass");

const INIT_W: f32 = 1040.0;
const INIT_H: f32 = 660.0;
const TABBAR_H: f32 = 38.0;
const TOOLBAR_H: f32 = 38.0;
const SIDEBAR_W: f32 = 192.0;
const STATUS_H: f32 = 26.0;
const ROW_H: f32 = 30.0;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Location {
    Home,
    Folder(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortCol {
    Name,
    Modified,
    Size,
}

#[derive(Clone)]
struct DirItem {
    name: String,
    path: PathBuf,
    is_dir: bool,
    ext_lower: String,
    size: u64,
    modified_secs: u64,
    modified_str: String,
}

#[derive(Clone)]
struct DriveInfo {
    root: PathBuf,
    label: String,
    free_gb: f32,
    total_gb: f32,
}

#[derive(Clone)]
struct TabState {
    loc: Location,
    history: Vec<Location>,
    hist_idx: usize,
    scroll: usize,
    selected: Option<usize>,
    filter: String,
}

impl TabState {
    fn new(loc: Location) -> Self {
        Self {
            history: vec![loc.clone()],
            loc,
            hist_idx: 0,
            scroll: 0,
            selected: None,
            filter: String::new(),
        }
    }

    fn title(&self) -> String {
        match &self.loc {
            Location::Home => "Home".into(),
            Location::Folder(p) => p
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| p.display().to_string()),
        }
    }

    fn navigate(&mut self, next: Location) {
        if self.loc == next {
            return;
        }
        self.history.truncate(self.hist_idx + 1);
        self.history.push(next.clone());
        self.hist_idx = self.history.len() - 1;
        self.loc = next;
        self.scroll = 0;
        self.selected = None;
        self.filter.clear();
    }

    fn can_back(&self) -> bool {
        self.hist_idx > 0
    }

    fn can_forward(&self) -> bool {
        self.hist_idx + 1 < self.history.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Hit {
    WinMin,
    WinMax,
    WinClose,
    Tab(usize),
    TabClose(usize),
    TabNew,
    NavBack,
    NavForward,
    NavUp,
    NavRefresh,
    NewFolder,
    OpenTerminal,
    ClearFilter,
    Crumb(PathBuf),
    CrumbHome,
    SideHome,
    SidePlace(PathBuf),
    SideRecycleBin,
    SideSettings,
    HomePlace(PathBuf),
    HomeDrive(PathBuf),
    Sort(SortCol),
    FileRow(usize),
    ActOpen,
    ActExplorer,
    ActDelete,
}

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
    ui_reg: HFONT,
    ui_med: HFONT,
    ui_semi: HFONT,
    ui_sm: HFONT,
    ui_xs: HFONT,
    icon: HFONT,
    icon_sm: HFONT,
}

impl Fonts {
    fn create(dpi: u32) -> Self {
        let s = dpi.max(96) as f32 / 96.0;
        Self {
            ui_reg: make_font("Segoe UI Variable Text", 12.0, s, FW_NORMAL.0 as i32),
            ui_med: make_font("Segoe UI Variable Text", 12.0, s, FW_MEDIUM.0 as i32),
            ui_semi: make_font("Segoe UI Variable Text Semibold", 13.0, s, FW_SEMIBOLD.0 as i32),
            ui_sm: make_font("Segoe UI Variable Text", 11.0, s, FW_NORMAL.0 as i32),
            ui_xs: make_font("Segoe UI Variable Text", 10.5, s, FW_NORMAL.0 as i32),
            icon: make_font("Segoe Fluent Icons", 14.0, s, FW_NORMAL.0 as i32),
            icon_sm: make_font("Segoe Fluent Icons", 11.5, s, FW_NORMAL.0 as i32),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.ui_reg,
                self.ui_med,
                self.ui_semi,
                self.ui_sm,
                self.ui_xs,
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

struct FilesState {
    hwnd: HWND,
    bar_hwnd: HWND,
    closed_msg: u32,
    open_settings_msg: u32,
    dpi: u32,
    lw: f32,
    lh: f32,
    tabs: Vec<TabState>,
    active_tab: usize,
    entries: Vec<DirItem>,
    drives: Vec<DriveInfo>,
    pinned_places: Vec<(String, &'static str, PathBuf)>,
    sort_col: SortCol,
    sort_asc: bool,
    hovered: Option<Hit>,
    tracking: bool,
    icons: IconCache,
    canvas: Canvas,
    fonts: Fonts,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    hitboxes: Vec<HitBox>,
}

pub fn register_files_class() {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let app_icon = unsafe { LoadIconW(Some(hinst.into()), PCWSTR(1 as *const u16)).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(files_wndproc),
        hInstance: hinst.into(),
        hIcon: app_icon,
        hIconSm: app_icon,
        hCursor: cursor,
        lpszClassName: FILES_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
}

pub fn open_or_focus_files(
    existing: &mut Option<HWND>,
    bar_hwnd: HWND,
    closed_msg: u32,
    open_settings_msg: u32,
    initial_path: Option<PathBuf>,
) {
    if let Some(h) = *existing {
        let ptr = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *mut FilesState;
        if !ptr.is_null() {
            let st = unsafe { &mut *ptr };
            if let Some(p) = initial_path
                && p.exists()
            {
                let loc = if p.is_dir() {
                    Location::Folder(p)
                } else if let Some(parent) = p.parent() {
                    Location::Folder(parent.to_path_buf())
                } else {
                    Location::Home
                };
                if st.tabs.len() < 8 {
                    st.tabs.push(TabState::new(loc));
                    st.active_tab = st.tabs.len() - 1;
                } else {
                    st.tabs[st.active_tab].navigate(loc);
                }
                st.reload_current_dir();
                st.render();
                unsafe {
                    let _ = InvalidateRect(Some(h), None, false);
                }
            }
        }
        bring_files_to_front(h);
        return;
    }

    let dpi = primary_dpi().max(96);
    let scale = dpi as f32 / 96.0;
    let phys_w = (INIT_W * scale).round() as i32;
    let phys_h = (INIT_H * scale).round() as i32;
    let mon = primary_monitor_rect();
    let x = mon.left + ((mon.right - mon.left) - phys_w) / 2;
    let y = mon.top + ((mon.bottom - mon.top) - phys_h) / 2;

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            FILES_CLASS,
            w!("Light Pie Files"),
            WS_POPUP | WS_VISIBLE | WS_MINIMIZEBOX | WS_MAXIMIZEBOX,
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
    // Exact RustyFiles dark frosted glass (look.json #141414CC)
    apply_acrylic(hwnd, true, 0xCC14_1414);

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

    let start_loc = match initial_path {
        Some(p) if p.is_dir() => Location::Folder(p),
        Some(p) if p.exists() => p
            .parent()
            .map(|d| Location::Folder(d.to_path_buf()))
            .unwrap_or(Location::Home),
        _ => Location::Home,
    };

    let mut state = FilesState {
        hwnd,
        bar_hwnd,
        closed_msg,
        open_settings_msg,
        dpi,
        lw: INIT_W,
        lh: INIT_H,
        tabs: vec![TabState::new(start_loc)],
        active_tab: 0,
        entries: Vec::new(),
        drives: enumerate_drives(),
        pinned_places: discover_user_places(),
        sort_col: SortCol::Name,
        sort_asc: true,
        hovered: None,
        tracking: false,
        icons: IconCache::new(),
        canvas,
        fonts: Fonts::create(dpi),
        cursor_arrow: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        cursor_hand: unsafe { LoadCursorW(None, IDC_HAND).unwrap_or_default() },
        hitboxes: Vec::with_capacity(96),
    };
    state.reload_current_dir();
    state.render();

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(state)) as isize);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    bring_files_to_front(hwnd);
    *existing = Some(hwnd);
}

fn bring_files_to_front(hwnd: HWND) {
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

impl FilesState {
    fn cur_tab(&self) -> &TabState {
        &self.tabs[self.active_tab]
    }

    fn cur_tab_mut(&mut self) -> &mut TabState {
        &mut self.tabs[self.active_tab]
    }

    fn hit_test(&self, lx: f32, ly: f32) -> Option<Hit> {
        self.hitboxes
            .iter()
            .rev()
            .find(|h| h.contains(lx, ly))
            .map(|h| h.id.clone())
    }

    fn reload_current_dir(&mut self) {
        self.entries.clear();
        let loc = self.cur_tab().loc.clone();
        match loc {
            Location::Home => {
                self.drives = enumerate_drives();
            }
            Location::Folder(path) => {
                let Ok(rd) = std::fs::read_dir(&path) else {
                    return;
                };
                for ent in rd.flatten() {
                    let p = ent.path();
                    let name = ent.file_name().to_string_lossy().to_string();
                    if name.eq_ignore_ascii_case("desktop.ini")
                        || name.eq_ignore_ascii_case("thumbs.db")
                    {
                        continue;
                    }
                    let meta = ent.metadata().ok();
                    let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                    let size = if is_dir {
                        0
                    } else {
                        meta.as_ref().map(|m| m.len()).unwrap_or(0)
                    };
                    let modified_secs = meta
                        .as_ref()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let ext_lower = if is_dir {
                        String::new()
                    } else {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("")
                            .to_lowercase()
                    };
                    self.entries.push(DirItem {
                        name,
                        path: p,
                        is_dir,
                        ext_lower,
                        size,
                        modified_secs,
                        modified_str: format_relative_time(modified_secs),
                    });
                }
                self.sort_entries();
            }
        }
    }

    fn sort_entries(&mut self) {
        let col = self.sort_col;
        let asc = self.sort_asc;
        self.entries.sort_by(|a, b| {
            // Always group folders before files
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let ord = match col {
                    SortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    SortCol::Modified => a.modified_secs.cmp(&b.modified_secs),
                    SortCol::Size => a.size.cmp(&b.size),
                };
                if asc { ord } else { ord.reverse() }
            })
        });
    }

    fn filtered_indices(&self) -> Vec<usize> {
        let needle = self.cur_tab().filter.trim().to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| needle.is_empty() || e.name.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }

    fn navigate_to(&mut self, loc: Location) {
        self.cur_tab_mut().navigate(loc);
        self.reload_current_dir();
        self.render();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn open_in_new_tab(&mut self, loc: Location) {
        if self.tabs.len() < 8 {
            self.tabs.push(TabState::new(loc));
            self.active_tab = self.tabs.len() - 1;
            self.reload_current_dir();
            self.render();
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        } else {
            self.navigate_to(loc);
        }
    }

    fn go_back(&mut self) {
        let t = self.cur_tab_mut();
        if t.can_back() {
            t.hist_idx -= 1;
            t.loc = t.history[t.hist_idx].clone();
            t.scroll = 0;
            t.selected = None;
            t.filter.clear();
            self.reload_current_dir();
            self.render();
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn go_forward(&mut self) {
        let t = self.cur_tab_mut();
        if t.can_forward() {
            t.hist_idx += 1;
            t.loc = t.history[t.hist_idx].clone();
            t.scroll = 0;
            t.selected = None;
            t.filter.clear();
            self.reload_current_dir();
            self.render();
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn go_up(&mut self) {
        let next = match &self.cur_tab().loc {
            Location::Home => return,
            Location::Folder(p) => match p.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => {
                    Location::Folder(parent.to_path_buf())
                }
                _ => Location::Home,
            },
        };
        self.navigate_to(next);
    }

    fn create_new_folder(&mut self) {
        let Location::Folder(dir) = self.cur_tab().loc.clone() else {
            return;
        };
        let mut candidate = dir.join("New folder");
        let mut idx = 2u32;
        while candidate.exists() && idx < 100 {
            candidate = dir.join(format!("New folder ({idx})"));
            idx += 1;
        }
        if std::fs::create_dir(&candidate).is_ok() {
            self.reload_current_dir();
            self.render();
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn delete_selected(&mut self) {
        let Some(idx) = self.cur_tab().selected else {
            return;
        };
        let Some(item) = self.entries.get(idx).cloned() else {
            return;
        };
        if send_to_recycle_bin(&item.path) {
            self.cur_tab_mut().selected = None;
            self.reload_current_dir();
            self.render();
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn open_selected(&mut self) {
        let Some(idx) = self.cur_tab().selected else {
            return;
        };
        let Some(item) = self.entries.get(idx).cloned() else {
            return;
        };
        if item.is_dir {
            self.navigate_to(Location::Folder(item.path));
        } else {
            actions::open_shell_target(&item.path.display().to_string());
        }
    }

    fn render(&mut self) {
        let scale = self.dpi.max(96) as f32 / 96.0;
        let lw = self.lw;
        let lh = self.lh;
        self.hitboxes.clear();

        // Exact RustyFiles dark glass palette (look.json)
        let bg_tabbar = Rgba::from_u32(0x10101266);
        let bg_side = Rgba::from_u32(0x0E0E1048);
        let bg_card = Rgba::from_u32(0xFFFFFF0B);
        let bg_hover = Rgba::from_u32(0xFFFFFF10);
        let bg_sel = Rgba::from_u32(0xFFFFFF18);
        let border = Rgba::from_u32(0xFFFFFF14);
        let divider = Rgba::from_u32(0xFFFFFF12);
        let text = Rgba::from_u32(0xFFFFFFF0);
        let sec = Rgba::from_u32(0xFFFFFFB0);
        let dim = Rgba::from_u32(0xFFFFFF6E);
        let accent = Rgba::from_u32(0x4CC2FFFF);

        self.canvas.clear(0x0000_0000);

        // --- 1. Tab Titlebar (38px) ---
        self.canvas
            .fill_rect(0.0, 0.0, lw, TABBAR_H, bg_tabbar, scale);
        self.canvas
            .fill_rect(0.0, TABBAR_H, lw, TABBAR_H + 1.0, divider, scale);

        let mut tx = 10.0;
        let max_tabs_r = lw - 146.0;
        let tab_w = ((max_tabs_r - 44.0) / (self.tabs.len().max(1) as f32)).clamp(110.0, 184.0);
        for i in 0..self.tabs.len() {
            if tx + tab_w > max_tabs_r {
                break;
            }
            let active = i == self.active_tab;
            let hit = Hit::Tab(i);
            let bg = if active {
                Rgba::from_u32(0xFFFFFF16)
            } else if self.hovered.as_ref() == Some(&hit) {
                bg_hover
            } else {
                Rgba::from_u32(0x00000000)
            };
            if bg.a > 0 {
                self.canvas
                    .fill_rounded_rect(tx, 6.0, tx + tab_w, TABBAR_H - 5.0, 6.0, bg, scale);
            }
            let title = self.tabs[i].title();
            let icon = match self.tabs[i].loc {
                Location::Home => "\u{E80F}",
                Location::Folder(_) => "\u{E8B7}",
            };
            self.canvas.draw_text(
                icon,
                self.fonts.icon_sm,
                tx + 8.0,
                6.0,
                16.0,
                TABBAR_H - 11.0,
                if active { text } else { sec },
                true,
                false,
                scale,
            );
            let close_space = if self.tabs.len() > 1 { 26.0 } else { 8.0 };
            self.canvas.draw_text(
                &title,
                if active {
                    self.fonts.ui_med
                } else {
                    self.fonts.ui_reg
                },
                tx + 28.0,
                6.0,
                tab_w - 28.0 - close_space,
                TABBAR_H - 11.0,
                if active { text } else { sec },
                false,
                true,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: hit,
                l: tx,
                t: 5.0,
                r: tx + tab_w - if self.tabs.len() > 1 { 24.0 } else { 0.0 },
                b: TABBAR_H - 4.0,
            });
            if self.tabs.len() > 1 {
                let cx = tx + tab_w - 22.0;
                let ch = Hit::TabClose(i);
                if self.hovered.as_ref() == Some(&ch) {
                    self.canvas.fill_rounded_rect(
                        cx,
                        10.0,
                        cx + 18.0,
                        28.0,
                        4.0,
                        bg_sel,
                        scale,
                    );
                }
                self.canvas.draw_text(
                    "\u{E711}",
                    self.fonts.icon_sm,
                    cx,
                    10.0,
                    18.0,
                    18.0,
                    dim,
                    true,
                    false,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: ch,
                    l: cx,
                    t: 8.0,
                    r: cx + 20.0,
                    b: 30.0,
                });
            }
            tx += tab_w + 4.0;
        }

        // New tab (+) button
        if tx + 28.0 <= max_tabs_r && self.tabs.len() < 8 {
            if self.hovered.as_ref() == Some(&Hit::TabNew) {
                self.canvas
                    .fill_rounded_rect(tx, 7.0, tx + 26.0, TABBAR_H - 6.0, 6.0, bg_hover, scale);
            }
            self.canvas.draw_text(
                "\u{E710}",
                self.fonts.icon_sm,
                tx,
                7.0,
                26.0,
                TABBAR_H - 13.0,
                sec,
                true,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: Hit::TabNew,
                l: tx,
                t: 6.0,
                r: tx + 26.0,
                b: TABBAR_H - 5.0,
            });
        }

        // Window controls (Minimize / Maximize / Close)
        let wc_w = 42.0;
        let close_l = lw - wc_w;
        let max_l = close_l - wc_w;
        let min_l = max_l - wc_w;
        let max_glyph = if unsafe { IsZoomed(self.hwnd).as_bool() } {
            "\u{E923}"
        } else {
            "\u{E922}"
        };
        for (x, glyph, hit, is_close) in [
            (min_l, "\u{E921}", Hit::WinMin, false),
            (max_l, max_glyph, Hit::WinMax, false),
            (close_l, "\u{E711}", Hit::WinClose, true),
        ] {
            if self.hovered.as_ref() == Some(&hit) {
                self.canvas.fill_rect(
                    x,
                    0.0,
                    x + wc_w,
                    TABBAR_H,
                    if is_close {
                        Rgba::from_u32(0xC42B1CFF)
                    } else {
                        bg_hover
                    },
                    scale,
                );
            }
            self.canvas.draw_text(
                glyph,
                self.fonts.icon_sm,
                x,
                0.0,
                wc_w,
                TABBAR_H,
                text,
                true,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: hit,
                l: x,
                t: 0.0,
                r: x + wc_w,
                b: TABBAR_H,
            });
        }

        // --- 2. Navigation Toolbar (38px) ---
        let tb_y = TABBAR_H + 1.0;
        let tb_b = tb_y + TOOLBAR_H;
        self.canvas
            .fill_rect(0.0, tb_b, lw, tb_b + 1.0, divider, scale);

        let can_back = self.cur_tab().can_back();
        let can_fwd = self.cur_tab().can_forward();
        let can_up = matches!(self.cur_tab().loc, Location::Folder(_));
        let mut nx = 10.0;
        for (glyph, enabled, hit) in [
            ("\u{E72B}", can_back, Hit::NavBack),
            ("\u{E72A}", can_fwd, Hit::NavForward),
            ("\u{E74A}", can_up, Hit::NavUp),
            ("\u{E72C}", true, Hit::NavRefresh),
        ] {
            if enabled && self.hovered.as_ref() == Some(&hit) {
                self.canvas
                    .fill_rounded_rect(nx, tb_y + 5.0, nx + 28.0, tb_b - 5.0, 5.0, bg_hover, scale);
            }
            self.canvas.draw_text(
                glyph,
                self.fonts.icon_sm,
                nx,
                tb_y + 5.0,
                28.0,
                TOOLBAR_H - 10.0,
                if enabled { sec } else { Rgba::from_u32(0xFFFFFF33) },
                true,
                false,
                scale,
            );
            if enabled {
                self.hitboxes.push(HitBox {
                    id: hit,
                    l: nx,
                    t: tb_y + 4.0,
                    r: nx + 28.0,
                    b: tb_b - 4.0,
                });
            }
            nx += 30.0;
        }

        // Right toolbar utilities (New folder, Terminal, Filter box)
        let filter_w = 196.0;
        let filter_r = lw - 12.0;
        let filter_l = filter_r - filter_w;
        let term_l = filter_l - 34.0;
        let newf_l = term_l - 32.0;

        for (x, glyph, enabled, hit) in [
            (newf_l, "\u{E8F4}", can_up, Hit::NewFolder),
            (term_l, "\u{E756}", can_up, Hit::OpenTerminal),
        ] {
            if enabled && self.hovered.as_ref() == Some(&hit) {
                self.canvas
                    .fill_rounded_rect(x, tb_y + 5.0, x + 28.0, tb_b - 5.0, 5.0, bg_hover, scale);
            }
            self.canvas.draw_text(
                glyph,
                self.fonts.icon_sm,
                x,
                tb_y + 5.0,
                28.0,
                TOOLBAR_H - 10.0,
                if enabled { sec } else { Rgba::from_u32(0xFFFFFF33) },
                true,
                false,
                scale,
            );
            if enabled {
                self.hitboxes.push(HitBox {
                    id: hit,
                    l: x,
                    t: tb_y + 4.0,
                    r: x + 28.0,
                    b: tb_b - 4.0,
                });
            }
        }

        // Filter box
        let fl_t = tb_y + 5.0;
        let fl_b = tb_b - 5.0;
        let fl_h = fl_b - fl_t;
        self.canvas
            .fill_rounded_rect(filter_l, fl_t, filter_r, fl_b, 5.0, bg_card, scale);
        self.canvas
            .stroke_rounded_rect(filter_l, fl_t, filter_r, fl_b, 5.0, 1.0, border, scale);
        self.canvas.draw_text(
            "\u{E721}",
            self.fonts.icon_sm,
            filter_l + 7.0,
            fl_t,
            16.0,
            fl_h,
            dim,
            true,
            false,
            scale,
        );
        let flt = self.cur_tab().filter.clone();
        if flt.is_empty() {
            self.canvas.draw_text(
                "Filter",
                self.fonts.ui_sm,
                filter_l + 26.0,
                fl_t,
                filter_w - 34.0,
                fl_h,
                dim,
                false,
                true,
                scale,
            );
        } else {
            self.canvas.draw_text(
                &flt,
                self.fonts.ui_sm,
                filter_l + 26.0,
                fl_t,
                filter_w - 50.0,
                fl_h,
                text,
                false,
                true,
                scale,
            );
            let cl_x = filter_r - 22.0;
            self.canvas.draw_text(
                "\u{E711}",
                self.fonts.icon_sm,
                cl_x,
                fl_t,
                18.0,
                fl_h,
                if self.hovered.as_ref() == Some(&Hit::ClearFilter) {
                    text
                } else {
                    dim
                },
                true,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: Hit::ClearFilter,
                l: cl_x,
                t: fl_t,
                r: filter_r - 2.0,
                b: fl_b,
            });
        }

        // Breadcrumb path bar
        let bc_l = nx + 6.0;
        let bc_r = (newf_l - 8.0).max(bc_l + 100.0);
        self.canvas
            .fill_rounded_rect(bc_l, fl_t, bc_r, fl_b, 5.0, bg_card, scale);
        self.canvas
            .stroke_rounded_rect(bc_l, fl_t, bc_r, fl_b, 5.0, 1.0, border, scale);

        let loc_clone = self.cur_tab().loc.clone();
        match loc_clone {
            Location::Home => {
                self.canvas.draw_text(
                    "\u{E80F}",
                    self.fonts.icon_sm,
                    bc_l + 8.0,
                    fl_t,
                    16.0,
                    fl_h,
                    sec,
                    true,
                    false,
                    scale,
                );
                self.canvas.draw_text(
                    "Home",
                    self.fonts.ui_sm,
                    bc_l + 28.0,
                    fl_t,
                    100.0,
                    fl_h,
                    text,
                    false,
                    false,
                    scale,
                );
            }
            Location::Folder(ref path) => {
                let mut cx = bc_l + 6.0;
                if self.hovered.as_ref() == Some(&Hit::CrumbHome) {
                    self.canvas.fill_rounded_rect(
                        cx,
                        fl_t + 2.0,
                        cx + 22.0,
                        fl_b - 2.0,
                        4.0,
                        bg_hover,
                        scale,
                    );
                }
                self.canvas.draw_text(
                    "\u{E80F}",
                    self.fonts.icon_sm,
                    cx,
                    fl_t,
                    22.0,
                    fl_h,
                    sec,
                    true,
                    false,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: Hit::CrumbHome,
                    l: cx,
                    t: fl_t,
                    r: cx + 22.0,
                    b: fl_b,
                });
                cx += 24.0;

                let crumbs = build_breadcrumbs(path);
                let start = crumbs.len().saturating_sub(5);
                for (label, target) in crumbs.into_iter().skip(start) {
                    self.canvas.draw_text(
                        ">",
                        self.fonts.ui_xs,
                        cx,
                        fl_t,
                        12.0,
                        fl_h,
                        dim,
                        true,
                        false,
                        scale,
                    );
                    cx += 12.0;
                    let tw = self.canvas.measure_text(&label, self.fonts.ui_sm, scale) + 12.0;
                    if cx + tw > bc_r - 6.0 {
                        break;
                    }
                    let hit = Hit::Crumb(target);
                    if self.hovered.as_ref() == Some(&hit) {
                        self.canvas.fill_rounded_rect(
                            cx,
                            fl_t + 2.0,
                            cx + tw,
                            fl_b - 2.0,
                            4.0,
                            bg_hover,
                            scale,
                        );
                    }
                    self.canvas.draw_text(
                        &label,
                        self.fonts.ui_sm,
                        cx + 6.0,
                        fl_t,
                        tw - 10.0,
                        fl_h,
                        text,
                        false,
                        true,
                        scale,
                    );
                    self.hitboxes.push(HitBox {
                        id: hit,
                        l: cx,
                        t: fl_t,
                        r: cx + tw,
                        b: fl_b,
                    });
                    cx += tw + 2.0;
                }
            }
        }

        // --- 3. Left Sidebar (192px) ---
        let body_t = tb_b + 1.0;
        let status_y = lh - STATUS_H;
        self.canvas
            .fill_rect(0.0, body_t, SIDEBAR_W, status_y, bg_side, scale);
        self.canvas.fill_rect(
            SIDEBAR_W,
            body_t,
            SIDEBAR_W + 1.0,
            status_y,
            divider,
            scale,
        );

        let mut sy = body_t + 10.0;
        let cur_loc = self.cur_tab().loc.clone();

        self.draw_side_item(
            sy,
            "\u{E80F}",
            "Home",
            cur_loc == Location::Home,
            Hit::SideHome,
            text,
            sec,
            bg_hover,
            bg_sel,
            scale,
        );
        sy += 36.0;

        self.canvas.draw_text(
            "Pinned",
            self.fonts.ui_xs,
            18.0,
            sy,
            SIDEBAR_W - 24.0,
            18.0,
            dim,
            false,
            false,
            scale,
        );
        sy += 20.0;

        let places = self.pinned_places.clone();
        for (label, icon, path) in &places {
            let active = cur_loc == Location::Folder(path.clone());
            self.draw_side_item(
                sy,
                icon,
                label,
                active,
                Hit::SidePlace(path.clone()),
                text,
                sec,
                bg_hover,
                bg_sel,
                scale,
            );
            sy += 30.0;
        }

        sy += 10.0;
        self.canvas.draw_text(
            "Drives",
            self.fonts.ui_xs,
            18.0,
            sy,
            SIDEBAR_W - 24.0,
            18.0,
            dim,
            false,
            false,
            scale,
        );
        sy += 20.0;

        let drives = self.drives.clone();
        for d in &drives {
            if sy + 32.0 > status_y - 72.0 {
                break;
            }
            let active = cur_loc == Location::Folder(d.root.clone());
            self.draw_side_item(
                sy,
                "\u{EDA2}",
                &d.label,
                active,
                Hit::SidePlace(d.root.clone()),
                text,
                sec,
                bg_hover,
                bg_sel,
                scale,
            );
            sy += 30.0;
        }

        // Bottom sidebar: Recycle Bin + Settings (unified Light Pie Settings!)
        let rb_y = status_y - 68.0;
        self.draw_side_item(
            rb_y,
            "\u{E74D}",
            "Recycle Bin",
            false,
            Hit::SideRecycleBin,
            text,
            sec,
            bg_hover,
            bg_sel,
            scale,
        );
        self.draw_side_item(
            rb_y + 32.0,
            "\u{E713}",
            "Settings",
            false,
            Hit::SideSettings,
            text,
            sec,
            bg_hover,
            bg_sel,
            scale,
        );

        // --- 4. Main Content Area ---
        let content_x = SIDEBAR_W + 1.0;
        let content_w = lw - content_x;

        match cur_loc {
            Location::Home => {
                self.render_home_view(
                    content_x, content_w, body_t, status_y, bg_card, bg_hover, border, text, sec,
                    dim, accent, scale,
                );
            }
            Location::Folder(_) => {
                self.render_folder_view(
                    content_x, content_w, body_t, status_y, divider, bg_hover, bg_sel, text, sec,
                    dim, scale,
                );
            }
        }

        // --- 5. Bottom Status Bar (26px) ---
        self.canvas
            .fill_rect(0.0, status_y, lw, lh, bg_tabbar, scale);
        self.canvas
            .fill_rect(0.0, status_y, lw, status_y + 1.0, divider, scale);

        let status_left = match &self.cur_tab().loc {
            Location::Home => {
                let n = self.drives.len();
                if n == 1 {
                    "1 drive".to_string()
                } else {
                    format!("{n} drives")
                }
            }
            Location::Folder(_) => {
                let total = self.filtered_indices().len();
                let count = if total == 1 {
                    "1 item".to_string()
                } else {
                    format!("{total} items")
                };
                if let Some(sel) = self.cur_tab().selected
                    && let Some(it) = self.entries.get(sel)
                {
                    if it.is_dir {
                        format!("{count}    Selected: {}", it.name)
                    } else {
                        format!("{count}    {} ({})", it.name, format_bytes(it.size))
                    }
                } else {
                    count
                }
            }
        };
        self.canvas.draw_text(
            &status_left,
            self.fonts.ui_xs,
            14.0,
            status_y,
            lw - 280.0,
            STATUS_H,
            dim,
            false,
            true,
            scale,
        );

        // Contextual footer actions when a file/folder row is selected
        if matches!(self.cur_tab().loc, Location::Folder(_)) {
            let mut rx = lw - 12.0;
            if self.cur_tab().selected.is_some() {
                for (lbl, w, hit, col) in [
                    ("Delete", 54.0, Hit::ActDelete, Rgba::from_u32(0xFF99A4FF)),
                    ("Open", 48.0, Hit::ActOpen, text),
                ] {
                    let x = rx - w;
                    if self.hovered.as_ref() == Some(&hit) {
                        self.canvas.fill_rounded_rect(
                            x,
                            status_y + 3.0,
                            rx,
                            lh - 3.0,
                            4.0,
                            bg_hover,
                            scale,
                        );
                    }
                    self.canvas.draw_text(
                        lbl,
                        self.fonts.ui_xs,
                        x,
                        status_y,
                        w,
                        STATUS_H,
                        col,
                        true,
                        false,
                        scale,
                    );
                    self.hitboxes.push(HitBox {
                        id: hit,
                        l: x,
                        t: status_y + 2.0,
                        r: rx,
                        b: lh - 2.0,
                    });
                    rx = x - 6.0;
                }
            }
            let ex_w = 104.0;
            let ex_x = rx - ex_w;
            if self.hovered.as_ref() == Some(&Hit::ActExplorer) {
                self.canvas.fill_rounded_rect(
                    ex_x,
                    status_y + 3.0,
                    rx,
                    lh - 3.0,
                    4.0,
                    bg_hover,
                    scale,
                );
            }
            self.canvas.draw_text(
                "Open in Explorer",
                self.fonts.ui_xs,
                ex_x,
                status_y,
                ex_w,
                STATUS_H,
                sec,
                true,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: Hit::ActExplorer,
                l: ex_x,
                t: status_y + 2.0,
                r: rx,
                b: lh - 2.0,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_side_item(
        &mut self,
        y: f32,
        icon: &str,
        label: &str,
        active: bool,
        hit: Hit,
        text: Rgba,
        sec: Rgba,
        bg_hover: Rgba,
        bg_sel: Rgba,
        scale: f32,
    ) {
        let l = 8.0;
        let r = SIDEBAR_W - 8.0;
        let h = 28.0;
        if active {
            self.canvas
                .fill_rounded_rect(l, y, r, y + h, 5.0, bg_sel, scale);
        } else if self.hovered.as_ref() == Some(&hit) {
            self.canvas
                .fill_rounded_rect(l, y, r, y + h, 5.0, bg_hover, scale);
        }
        self.canvas.draw_text(
            icon,
            self.fonts.icon_sm,
            l + 10.0,
            y,
            18.0,
            h,
            if active { text } else { sec },
            true,
            false,
            scale,
        );
        self.canvas.draw_text(
            label,
            if active {
                self.fonts.ui_med
            } else {
                self.fonts.ui_reg
            },
            l + 34.0,
            y,
            r - l - 40.0,
            h,
            if active { text } else { sec },
            false,
            true,
            scale,
        );
        self.hitboxes.push(HitBox {
            id: hit,
            l,
            t: y,
            r,
            b: y + h,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_home_view(
        &mut self,
        cx: f32,
        cw: f32,
        body_t: f32,
        body_b: f32,
        bg_card: Rgba,
        bg_hover: Rgba,
        border: Rgba,
        text: Rgba,
        sec: Rgba,
        dim: Rgba,
        accent: Rgba,
        scale: f32,
    ) {
        let pad = 24.0;
        let mut y = body_t + 20.0;

        self.canvas.draw_text(
            "Quick access",
            self.fonts.ui_semi,
            cx + pad,
            y,
            200.0,
            22.0,
            text,
            false,
            false,
            scale,
        );
        y += 32.0;

        let places = self.pinned_places.clone();
        let cols = 4usize;
        let gap = 12.0;
        let tile_w = ((cw - pad * 2.0 - gap * (cols - 1) as f32) / cols as f32).max(120.0);
        let tile_h = 68.0;

        for (i, (label, icon, path)) in places.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let x = cx + pad + col as f32 * (tile_w + gap);
            let ty = y + row as f32 * (tile_h + gap);
            let hit = Hit::HomePlace(path.clone());
            let fill = if self.hovered.as_ref() == Some(&hit) {
                bg_hover
            } else {
                bg_card
            };
            self.canvas
                .fill_rounded_rect(x, ty, x + tile_w, ty + tile_h, 7.0, fill, scale);
            self.canvas
                .stroke_rounded_rect(x, ty, x + tile_w, ty + tile_h, 7.0, 1.0, border, scale);
            self.canvas.draw_text(
                icon,
                self.fonts.icon,
                x + 14.0,
                ty + 12.0,
                22.0,
                22.0,
                sec,
                true,
                false,
                scale,
            );
            self.canvas.draw_text(
                label,
                self.fonts.ui_med,
                x + 14.0,
                ty + 38.0,
                tile_w - 24.0,
                20.0,
                text,
                false,
                true,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: hit,
                l: x,
                t: ty,
                r: x + tile_w,
                b: ty + tile_h,
            });
        }

        let rows_used = places.len().div_ceil(cols);
        y += rows_used as f32 * (tile_h + gap) + 18.0;

        if y + 90.0 < body_b {
            self.canvas.draw_text(
                "Drives",
                self.fonts.ui_semi,
                cx + pad,
                y,
                200.0,
                22.0,
                text,
                false,
                false,
                scale,
            );
            y += 32.0;

            let drives = self.drives.clone();
            let d_cols = 3usize;
            let dw = ((cw - pad * 2.0 - gap * (d_cols - 1) as f32) / d_cols as f32).max(180.0);
            let dh = 76.0;
            for (i, d) in drives.iter().enumerate() {
                let col = i % d_cols;
                let row = i / d_cols;
                let x = cx + pad + col as f32 * (dw + gap);
                let dy = y + row as f32 * (dh + gap);
                if dy + dh > body_b - 12.0 {
                    break;
                }
                let hit = Hit::HomeDrive(d.root.clone());
                let fill = if self.hovered.as_ref() == Some(&hit) {
                    bg_hover
                } else {
                    bg_card
                };
                self.canvas
                    .fill_rounded_rect(x, dy, x + dw, dy + dh, 7.0, fill, scale);
                self.canvas
                    .stroke_rounded_rect(x, dy, x + dw, dy + dh, 7.0, 1.0, border, scale);
                self.canvas.draw_text(
                    "\u{EDA2}",
                    self.fonts.icon,
                    x + 14.0,
                    dy + 12.0,
                    20.0,
                    22.0,
                    sec,
                    true,
                    false,
                    scale,
                );
                self.canvas.draw_text(
                    &d.label,
                    self.fonts.ui_med,
                    x + 40.0,
                    dy + 12.0,
                    dw - 54.0,
                    22.0,
                    text,
                    false,
                    true,
                    scale,
                );

                // Clean slim storage usage bar
                let used_ratio = if d.total_gb > 0.1 {
                    ((d.total_gb - d.free_gb) / d.total_gb).clamp(0.02, 1.0)
                } else {
                    0.0
                };
                let bar_l = x + 14.0;
                let bar_w = dw - 28.0;
                let bar_y = dy + 42.0;
                self.canvas.fill_rounded_rect(
                    bar_l,
                    bar_y,
                    bar_l + bar_w,
                    bar_y + 4.0,
                    2.0,
                    Rgba::from_u32(0xFFFFFF18),
                    scale,
                );
                self.canvas.fill_rounded_rect(
                    bar_l,
                    bar_y,
                    bar_l + bar_w * used_ratio,
                    bar_y + 4.0,
                    2.0,
                    if used_ratio > 0.9 {
                        Rgba::from_u32(0xFF99A4FF)
                    } else {
                        accent
                    },
                    scale,
                );
                let cap_txt = format!("{:.0} GB free of {:.0} GB", d.free_gb, d.total_gb);
                self.canvas.draw_text(
                    &cap_txt,
                    self.fonts.ui_xs,
                    bar_l,
                    dy + 52.0,
                    bar_w,
                    16.0,
                    dim,
                    false,
                    true,
                    scale,
                );
                self.hitboxes.push(HitBox {
                    id: hit,
                    l: x,
                    t: dy,
                    r: x + dw,
                    b: dy + dh,
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_folder_view(
        &mut self,
        cx: f32,
        cw: f32,
        body_t: f32,
        body_b: f32,
        divider: Rgba,
        bg_hover: Rgba,
        bg_sel: Rgba,
        text: Rgba,
        sec: Rgba,
        dim: Rgba,
        scale: f32,
    ) {
        let hdr_h = 28.0;
        self.canvas
            .fill_rect(cx, body_t + hdr_h, cx + cw, body_t + hdr_h + 1.0, divider, scale);

        let col_name = cx + 16.0;
        let col_size = cx + cw - 110.0;
        let col_mod = (col_size - 135.0).max(col_name + 220.0);

        for (x, w, lbl, col) in [
            (col_name, col_mod - col_name - 8.0, "Name", SortCol::Name),
            (col_mod, col_size - col_mod - 8.0, "Modified", SortCol::Modified),
            (col_size, 96.0, "Size", SortCol::Size),
        ] {
            let hit = Hit::Sort(col);
            if self.hovered.as_ref() == Some(&hit) {
                self.canvas
                    .fill_rect(x - 6.0, body_t, x + w, body_t + hdr_h, bg_hover, scale);
            }
            let title = if self.sort_col == col {
                if self.sort_asc {
                    format!("{lbl} ^")
                } else {
                    format!("{lbl} v")
                }
            } else {
                lbl.to_string()
            };
            self.canvas.draw_text(
                &title,
                self.fonts.ui_xs,
                x,
                body_t,
                w,
                hdr_h,
                if self.sort_col == col { text } else { dim },
                false,
                false,
                scale,
            );
            self.hitboxes.push(HitBox {
                id: hit,
                l: x - 6.0,
                t: body_t,
                r: x + w,
                b: body_t + hdr_h,
            });
        }

        let rows_t = body_t + hdr_h + 2.0;
        let visible = (((body_b - rows_t) / ROW_H).floor() as usize).max(1);
        let filtered = self.filtered_indices();
        let max_scroll = filtered.len().saturating_sub(visible);
        if self.cur_tab().scroll > max_scroll {
            self.cur_tab_mut().scroll = max_scroll;
        }
        let scroll = self.cur_tab().scroll;
        let selected = self.cur_tab().selected;

        if filtered.is_empty() {
            self.canvas.draw_text(
                "This folder is empty",
                self.fonts.ui_reg,
                col_name,
                rows_t + 18.0,
                220.0,
                24.0,
                dim,
                false,
                false,
                scale,
            );
            return;
        }

        for (vis_i, &entry_idx) in filtered.iter().skip(scroll).take(visible).enumerate() {
            let ry = rows_t + vis_i as f32 * ROW_H;
            let hit = Hit::FileRow(entry_idx);
            let is_sel = selected == Some(entry_idx);
            let is_hov = self.hovered.as_ref() == Some(&hit);

            if is_sel {
                self.canvas.fill_rounded_rect(
                    cx + 6.0,
                    ry + 1.0,
                    cx + cw - 12.0,
                    ry + ROW_H - 1.0,
                    5.0,
                    bg_sel,
                    scale,
                );
            } else if is_hov {
                self.canvas.fill_rounded_rect(
                    cx + 6.0,
                    ry + 1.0,
                    cx + cw - 12.0,
                    ry + ROW_H - 1.0,
                    5.0,
                    bg_hover,
                    scale,
                );
            }

            let name = self.entries[entry_idx].name.clone();
            let is_dir = self.entries[entry_idx].is_dir;
            let ext = self.entries[entry_idx].ext_lower.clone();
            let mod_str = self.entries[entry_idx].modified_str.clone();
            let size_val = self.entries[entry_idx].size;

            if let Some(bmp) = self.icons.get_for_file_type(&ext, is_dir) {
                self.canvas.draw_bgra_scaled(
                    &bmp.pixels,
                    bmp.w,
                    bmp.h,
                    col_name,
                    ry + 5.0,
                    19.0,
                    19.0,
                    scale,
                );
            }

            self.canvas.draw_text(
                &name,
                self.fonts.ui_reg,
                col_name + 26.0,
                ry,
                col_mod - col_name - 34.0,
                ROW_H,
                text,
                false,
                true,
                scale,
            );
            self.canvas.draw_text(
                &mod_str,
                self.fonts.ui_xs,
                col_mod,
                ry,
                col_size - col_mod - 8.0,
                ROW_H,
                dim,
                false,
                true,
                scale,
            );
            if !is_dir {
                self.canvas.draw_text(
                    &format_bytes(size_val),
                    self.fonts.ui_xs,
                    col_size,
                    ry,
                    92.0,
                    ROW_H,
                    sec,
                    false,
                    false,
                    scale,
                );
            }

            self.hitboxes.push(HitBox {
                id: hit,
                l: cx + 6.0,
                t: ry,
                r: cx + cw - 12.0,
                b: ry + ROW_H,
            });
        }

        // Scrollbar thumb
        if filtered.len() > visible {
            let track_t = rows_t + 4.0;
            let track_h = (body_b - track_t - 6.0).max(20.0);
            let thumb_h = ((visible as f32 / filtered.len() as f32) * track_h).max(24.0);
            let ratio = scroll as f32 / max_scroll.max(1) as f32;
            let thumb_y = track_t + ratio * (track_h - thumb_h);
            self.canvas.fill_rounded_rect(
                cx + cw - 7.0,
                thumb_y,
                cx + cw - 3.0,
                thumb_y + thumb_h,
                2.0,
                Rgba::from_u32(0xFFFFFF3A),
                scale,
            );
        }
    }
}

unsafe extern "system" fn files_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut FilesState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_ERASEBKGND => LRESULT(1),

        WM_SIZE => {
            let mut rc = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut rc);
            }
            let pw = (rc.right - rc.left).max(1);
            let ph = (rc.bottom - rc.top).max(1);
            let scale = state.dpi.max(96) as f32 / 96.0;
            state.lw = pw as f32 / scale;
            state.lh = ph as f32 / scale;
            let _ = state.canvas.ensure_size(pw, ph);
            state.render();
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }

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
            if ly >= 0.0 && ly <= TABBAR_H && state.hit_test(lx, ly).is_none() {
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
            let t = state.cur_tab_mut();
            if delta > 0 {
                t.scroll = t.scroll.saturating_sub(3);
            } else {
                t.scroll = t.scroll.saturating_add(3);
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
                    Hit::WinMin => unsafe {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    },
                    Hit::WinMax => unsafe {
                        let cmd = if IsZoomed(hwnd).as_bool() {
                            SW_RESTORE
                        } else {
                            SW_MAXIMIZE
                        };
                        let _ = ShowWindow(hwnd, cmd);
                    },
                    Hit::WinClose => unsafe {
                        let _ = DestroyWindow(hwnd);
                    },
                    Hit::Tab(i) => {
                        if i < state.tabs.len() && i != state.active_tab {
                            state.active_tab = i;
                            state.reload_current_dir();
                            state.render();
                            unsafe {
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                        }
                    }
                    Hit::TabClose(i) => {
                        if state.tabs.len() > 1 && i < state.tabs.len() {
                            state.tabs.remove(i);
                            if state.active_tab >= state.tabs.len() {
                                state.active_tab = state.tabs.len() - 1;
                            }
                            state.reload_current_dir();
                            state.render();
                            unsafe {
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                        }
                    }
                    Hit::TabNew => state.open_in_new_tab(Location::Home),
                    Hit::NavBack => state.go_back(),
                    Hit::NavForward => state.go_forward(),
                    Hit::NavUp => state.go_up(),
                    Hit::NavRefresh => {
                        state.reload_current_dir();
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    Hit::NewFolder => state.create_new_folder(),
                    Hit::OpenTerminal => {
                        if let Location::Folder(ref p) = state.cur_tab().loc {
                            actions::open_shell_target_with_args(
                                "wt.exe",
                                &format!("-d \"{}\"", p.display()),
                            );
                        }
                    }
                    Hit::ClearFilter => {
                        state.cur_tab_mut().filter.clear();
                        state.cur_tab_mut().scroll = 0;
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    Hit::Crumb(p) => state.navigate_to(Location::Folder(p)),
                    Hit::CrumbHome | Hit::SideHome => state.navigate_to(Location::Home),
                    Hit::SidePlace(p) | Hit::HomePlace(p) | Hit::HomeDrive(p) => {
                        state.navigate_to(Location::Folder(p));
                    }
                    Hit::SideRecycleBin => {
                        actions::open_shell_target_with_args(
                            "explorer.exe",
                            "shell:RecycleBinFolder",
                        );
                    }
                    Hit::SideSettings => unsafe {
                        let _ = PostMessageW(
                            Some(state.bar_hwnd),
                            state.open_settings_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    },
                    Hit::Sort(col) => {
                        if state.sort_col == col {
                            state.sort_asc = !state.sort_asc;
                        } else {
                            state.sort_col = col;
                            state.sort_asc = true;
                        }
                        state.sort_entries();
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    Hit::FileRow(idx) => {
                        state.cur_tab_mut().selected = Some(idx);
                        state.render();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    Hit::ActOpen => state.open_selected(),
                    Hit::ActExplorer => {
                        if let Location::Folder(ref p) = state.cur_tab().loc {
                            actions::open_shell_target_with_args(
                                "explorer.exe",
                                &format!("/e,\"{}\"", p.display()),
                            );
                        }
                    }
                    Hit::ActDelete => state.delete_selected(),
                }
            }
            LRESULT(0)
        }

        WM_LBUTTONDBLCLK => {
            let (x, y) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            if let Some(Hit::FileRow(idx)) = state.hit_test(x as f32 / scale, y as f32 / scale) {
                state.cur_tab_mut().selected = Some(idx);
                state.open_selected();
            }
            LRESULT(0)
        }

        WM_MBUTTONUP => {
            let (x, y) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            if let Some(hit) = state.hit_test(x as f32 / scale, y as f32 / scale) {
                match hit {
                    Hit::FileRow(idx) => {
                        if let Some(it) = state.entries.get(idx).cloned()
                            && it.is_dir
                        {
                            state.open_in_new_tab(Location::Folder(it.path));
                        }
                    }
                    Hit::SidePlace(p) | Hit::HomePlace(p) | Hit::HomeDrive(p) => {
                        state.open_in_new_tab(Location::Folder(p));
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }

        WM_RBUTTONUP => {
            let (x, y) = unpack_xy(lparam);
            let scale = state.dpi.max(96) as f32 / 96.0;
            if let Some(Hit::FileRow(idx)) = state.hit_test(x as f32 / scale, y as f32 / scale)
                && let Some(it) = state.entries.get(idx)
            {
                actions::open_shell_target_with_args(
                    "explorer.exe",
                    &format!("/select,\"{}\"", it.path.display()),
                );
            }
            LRESULT(0)
        }

        WM_CHAR => {
            let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16) & 0x8000 != 0 };
            if !ctrl
                && matches!(state.cur_tab().loc, Location::Folder(_))
                && let Some(ch) = char::from_u32(wparam.0 as u32)
                && !ch.is_control()
                && state.cur_tab().filter.len() < 48
            {
                state.cur_tab_mut().filter.push(ch);
                state.cur_tab_mut().scroll = 0;
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }

        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wparam.0 as u16);
            let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16) & 0x8000 != 0 };
            let alt = unsafe { (GetKeyState(VK_MENU.0 as i32) as u16) & 0x8000 != 0 };
            let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16) & 0x8000 != 0 };

            if ctrl && vk.0 == b'T' as u16 {
                state.open_in_new_tab(Location::Home);
            } else if ctrl && vk.0 == b'W' as u16 {
                if state.tabs.len() > 1 {
                    state.tabs.remove(state.active_tab);
                    if state.active_tab >= state.tabs.len() {
                        state.active_tab = state.tabs.len() - 1;
                    }
                    state.reload_current_dir();
                    state.render();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                } else {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
            } else if ctrl && shift && vk.0 == b'N' as u16 {
                state.create_new_folder();
            } else if alt && vk == VK_LEFT {
                state.go_back();
            } else if alt && vk == VK_RIGHT {
                state.go_forward();
            } else if alt && vk == VK_UP {
                state.go_up();
            } else if vk == VK_F5 {
                state.reload_current_dir();
                state.render();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if vk == VK_ESCAPE {
                if !state.cur_tab().filter.is_empty() {
                    state.cur_tab_mut().filter.clear();
                    state.cur_tab_mut().scroll = 0;
                    state.render();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                } else {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
            } else if vk == VK_BACK {
                if !state.cur_tab().filter.is_empty() {
                    state.cur_tab_mut().filter.pop();
                    state.cur_tab_mut().scroll = 0;
                    state.render();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                } else {
                    state.go_back();
                }
            } else if vk == VK_DELETE {
                state.delete_selected();
            } else if vk == VK_RETURN {
                state.open_selected();
            } else if vk == VK_DOWN || vk == VK_UP {
                let filtered = state.filtered_indices();
                if !filtered.is_empty() {
                    let cur_pos = state
                        .cur_tab()
                        .selected
                        .and_then(|s| filtered.iter().position(|&i| i == s));
                    let next_pos = match (cur_pos, vk == VK_DOWN) {
                        (None, _) => 0,
                        (Some(p), true) => (p + 1).min(filtered.len() - 1),
                        (Some(p), false) => p.saturating_sub(1),
                    };
                    state.cur_tab_mut().selected = Some(filtered[next_pos]);
                    state.render();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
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

fn discover_user_places() -> Vec<(String, &'static str, PathBuf)> {
    let profile = PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into()));
    let onedrive = std::env::var("OneDrive").ok().map(PathBuf::from);
    let defs: [(&str, &str, &str); 6] = [
        ("Desktop", "\u{E7F4}", "Desktop"),
        ("Downloads", "\u{E896}", "Downloads"),
        ("Documents", "\u{E8A5}", "Documents"),
        ("Pictures", "\u{EB9F}", "Pictures"),
        ("Music", "\u{E8D6}", "Music"),
        ("Videos", "\u{E714}", "Videos"),
    ];
    let mut out = Vec::new();
    for (name, icon, sub) in defs {
        let mut p = profile.join(sub);
        if !p.exists()
            && let Some(ref od) = onedrive
        {
            let od_p = od.join(sub);
            if od_p.exists() {
                p = od_p;
            }
        }
        if p.exists() {
            out.push((name.to_string(), icon, p));
        }
    }
    out
}

fn enumerate_drives() -> Vec<DriveInfo> {
    let mut buf = [0u16; 256];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    let mut out = Vec::new();
    for part in buf[..len.min(buf.len())].split(|&c| c == 0) {
        if part.is_empty() {
            continue;
        }
        let s = String::from_utf16_lossy(part);
        let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
        let mut free_avail = 0u64;
        let mut total_bytes = 0u64;
        let mut total_free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_avail),
                Some(&mut total_bytes),
                Some(&mut total_free),
            )
            .is_ok()
        };
        if ok && total_bytes > 0 {
            let letter = s.trim_end_matches('\\');
            out.push(DriveInfo {
                root: PathBuf::from(&s),
                label: format!("Local Disk ({letter})"),
                free_gb: free_avail as f32 / (1024.0 * 1024.0 * 1024.0),
                total_gb: total_bytes as f32 / (1024.0 * 1024.0 * 1024.0),
            });
        }
    }
    out
}

fn build_breadcrumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let mut acc = PathBuf::new();
    let mut out = Vec::new();
    for comp in path.components() {
        acc.push(comp);
        let raw = comp.as_os_str().to_string_lossy().to_string();
        if raw == "\\" || raw == "/" {
            continue;
        }
        out.push((raw, acc.clone()));
    }
    out
}

fn format_bytes(b: u64) -> String {
    if b >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", b as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024 * 1024 {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    } else if b >= 1024 {
        format!("{} KB", b / 1024)
    } else {
        format!("{b} B")
    }
}

fn format_relative_time(secs: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let diff = now.saturating_sub(secs);
    if diff < 60 {
        "Just now".into()
    } else if diff < 3600 {
        format!("{} m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{} h ago", diff / 3600)
    } else {
        format!("{} d ago", diff / 86_400)
    }
}

fn send_to_recycle_bin(path: &Path) -> bool {
    let mut wide: Vec<u16> = path.display().to_string().encode_utf16().collect();
    wide.push(0);
    wide.push(0); // double null-terminated as required by SHFileOperationW
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 }
}

fn unpack_xy(lp: LPARAM) -> (i32, i32) {
    let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

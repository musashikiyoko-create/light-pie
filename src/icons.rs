use std::collections::HashMap;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES, SearchPathW,
};
use windows::Win32::UI::Shell::{
    ExtractIconExW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
    SHGetFileInfoW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DestroyIcon, DrawIconEx, GCLP_HICON, GetClassLongPtrW, HICON, ICON_BIG, ICON_SMALL2,
    PrivateExtractIconsW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETICON,
};
use windows::core::PCWSTR;

const ICON_SIZE: i32 = 64;

pub struct IconBitmap {
    pub w: i32,
    pub h: i32,
    pub pixels: Vec<u32>,
}

pub struct IconCache {
    entries: HashMap<String, Option<IconBitmap>>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::with_capacity(48),
        }
    }

    pub fn get_for_path(
        &mut self,
        key: &str,
        path: &str,
        hwnd: Option<HWND>,
    ) -> Option<&IconBitmap> {
        if !self.entries.contains_key(key) {
            let bmp = extract_icon_bitmap(path, hwnd);
            self.entries.insert(key.to_string(), bmp);
        }
        self.entries.get(key).and_then(|o| o.as_ref())
    }

    /// Fast extension/type cached Windows icon (zero disk hit per file, zero XAML DLLs).
    pub fn get_for_file_type(&mut self, ext_lower: &str, is_dir: bool) -> Option<&IconBitmap> {
        let key = if is_dir {
            "ft:__dir__".to_string()
        } else if ext_lower.is_empty() {
            "ft:__file__".to_string()
        } else {
            format!("ft:.{ext_lower}")
        };
        if !self.entries.contains_key(&key) {
            let dummy = if is_dir {
                "folder".to_string()
            } else if ext_lower.is_empty() {
                "file".to_string()
            } else {
                format!("file.{ext_lower}")
            };
            let attr = if is_dir {
                FILE_ATTRIBUTE_DIRECTORY
            } else {
                FILE_ATTRIBUTE_NORMAL
            };
            let wide: Vec<u16> = dummy.encode_utf16().chain(std::iter::once(0)).collect();
            let bmp = unsafe {
                let mut sfi = SHFILEINFOW::default();
                let res = SHGetFileInfoW(
                    PCWSTR(wide.as_ptr()),
                    attr,
                    Some(&mut sfi),
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
                );
                if res != 0 && !sfi.hIcon.0.is_null() {
                    let b = hicon_to_premul_bgra(sfi.hIcon, 48);
                    let _ = DestroyIcon(sfi.hIcon);
                    b
                } else {
                    None
                }
            };
            self.entries.insert(key.clone(), bmp);
        }
        self.entries.get(&key).and_then(|o| o.as_ref())
    }
}

fn resolve_executable_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty()
        || trimmed.contains('\\')
        || trimmed.contains('/')
        || trimmed.starts_with("lightpie://")
        || trimmed.starts_with("shell:")
    {
        return trimmed.to_string();
    }
    let wide: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u16; 512];
    let len = unsafe { SearchPathW(None, PCWSTR(wide.as_ptr()), None, Some(&mut buf), None) };
    if len > 0 && (len as usize) < buf.len() {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        trimmed.to_string()
    }
}

/// Extracts a 64x64 premultiplied BGRA icon using pure User32/GDI/Shell32 APIs
/// without loading WinRT/XAML shell image factories.
fn extract_icon_bitmap(path: &str, hwnd: Option<HWND>) -> Option<IconBitmap> {
    if path.starts_with("lightpie://") || path.starts_with("shell:") {
        return None;
    }

    let resolved = resolve_executable_path(path);
    let mut owned_icon: Option<HICON> = None;

    if !resolved.is_empty() {
        let wide: Vec<u16> = resolved.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            // 1. Direct 64x64 extraction via User32 PrivateExtractIconsW (zero extra DLLs)
            if wide.len() <= 260 {
                let mut fixed = [0u16; 260];
                fixed[..wide.len()].copy_from_slice(&wide);
                let mut hicon = [HICON::default(); 1];
                let mut icon_id = 0u32;
                let got = PrivateExtractIconsW(
                    &fixed,
                    0,
                    ICON_SIZE,
                    ICON_SIZE,
                    Some(&mut hicon),
                    Some(&mut icon_id as *mut u32),
                    0,
                );
                if got > 0 && !hicon[0].0.is_null() {
                    owned_icon = Some(hicon[0]);
                }
            }

            // 2. Fallback: ExtractIconExW
            if owned_icon.is_none() {
                let mut large = HICON::default();
                let count = ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut large), None, 1);
                if count > 0 && !large.0.is_null() {
                    owned_icon = Some(large);
                }
            }

            // 3. Fallback: SHGetFileInfoW
            if owned_icon.is_none() {
                let mut sfi = SHFILEINFOW::default();
                let res = SHGetFileInfoW(
                    PCWSTR(wide.as_ptr()),
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    Some(&mut sfi),
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_ICON | SHGFI_LARGEICON,
                );
                if res != 0 && !sfi.hIcon.0.is_null() {
                    owned_icon = Some(sfi.hIcon);
                }
            }
        }
    }

    if let Some(hicon) = owned_icon {
        let bmp = hicon_to_premul_bgra(hicon, ICON_SIZE);
        unsafe {
            let _ = DestroyIcon(hicon);
        }
        if bmp.is_some() {
            return bmp;
        }
    }

    // 4. Fallback: live window handle icon
    if let Some(h) = hwnd {
        unsafe {
            let mut res: usize = 0;
            let _ = SendMessageTimeoutW(
                h,
                WM_GETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                40,
                Some(&mut res),
            );
            if res == 0 {
                let _ = SendMessageTimeoutW(
                    h,
                    WM_GETICON,
                    WPARAM(ICON_SMALL2 as usize),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    40,
                    Some(&mut res),
                );
            }
            if res == 0 {
                res = GetClassLongPtrW(h, GCLP_HICON);
            }
            if res != 0 {
                return hicon_to_premul_bgra(HICON(res as *mut core::ffi::c_void), ICON_SIZE);
            }
        }
    }

    None
}

/// Renders an HICON into a premultiplied BGRA buffer using dual-background alpha recovery
/// so both legacy masked icons and modern 32-bit alpha icons keep clean edges.
fn hicon_to_premul_bgra(hicon: HICON, size: i32) -> Option<IconBitmap> {
    if hicon.0.is_null() {
        return None;
    }
    unsafe {
        let screen_dc = GetDC(None);
        let dc_b = CreateCompatibleDC(Some(screen_dc));
        let dc_w = CreateCompatibleDC(Some(screen_dc));
        ReleaseDC(None, screen_dc);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut ptr_b: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut ptr_w: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp_b) = CreateDIBSection(Some(dc_b), &bmi, DIB_RGB_COLORS, &mut ptr_b, None, 0)
        else {
            let _ = DeleteDC(dc_b);
            let _ = DeleteDC(dc_w);
            return None;
        };
        let Ok(bmp_w) = CreateDIBSection(Some(dc_w), &bmi, DIB_RGB_COLORS, &mut ptr_w, None, 0)
        else {
            let _ = DeleteObject(HGDIOBJ(bmp_b.0));
            let _ = DeleteDC(dc_b);
            let _ = DeleteDC(dc_w);
            return None;
        };

        let old_b = SelectObject(dc_b, HGDIOBJ(bmp_b.0));
        let old_w = SelectObject(dc_w, HGDIOBJ(bmp_w.0));

        let count = (size * size) as usize;
        let sl_b = std::slice::from_raw_parts_mut(ptr_b as *mut u32, count);
        let sl_w = std::slice::from_raw_parts_mut(ptr_w as *mut u32, count);
        sl_b.fill(0x0000_0000);
        sl_w.fill(0x00FF_FFFF);

        let _ = DrawIconEx(dc_b, 0, 0, hicon, size, size, 0, None, DI_NORMAL);
        let _ = DrawIconEx(dc_w, 0, 0, hicon, size, size, 0, None, DI_NORMAL);

        let mut out = vec![0u32; count];
        let mut any_non_zero = false;
        for i in 0..count {
            let pb = sl_b[i];
            let pw = sl_w[i];
            let rb = ((pb >> 16) & 0xFF) as i32;
            let gb = ((pb >> 8) & 0xFF) as i32;
            let bb = (pb & 0xFF) as i32;
            let rw = ((pw >> 16) & 0xFF) as i32;
            let gw = ((pw >> 8) & 0xFF) as i32;
            let bw = (pw & 0xFF) as i32;

            let a = (255 - ((rw - rb) + (gw - gb) + (bw - bb)) / 3).clamp(0, 255) as u32;
            if a > 0 {
                any_non_zero = true;
                let r = (rb as u32).min(a);
                let g = (gb as u32).min(a);
                let b = (bb as u32).min(a);
                out[i] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }

        SelectObject(dc_b, old_b);
        SelectObject(dc_w, old_w);
        let _ = DeleteObject(HGDIOBJ(bmp_b.0));
        let _ = DeleteObject(HGDIOBJ(bmp_w.0));
        let _ = DeleteDC(dc_b);
        let _ = DeleteDC(dc_w);

        if any_non_zero {
            Some(IconBitmap {
                w: size,
                h: size,
                pixels: out,
            })
        } else {
            None
        }
    }
}

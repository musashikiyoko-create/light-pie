use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_BINARY, REG_NOTIFY_CHANGE_LAST_SET,
    REG_NOTIFY_CHANGE_NAME, REG_SZ, RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, SendInput, VIRTUAL_KEY, VK_LCONTROL, VK_LEFT, VK_LWIN, VK_RIGHT,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::PCWSTR;

use super::actions::{make_key_input, wait_mouse_buttons_up};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopEntry {
    pub index: usize,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopsState {
    pub desktops: Vec<DesktopEntry>,
    pub active_index: usize,
}

const VD_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";

/// Watches the VirtualDesktops registry key for changes.
pub fn spawn_watcher(hwnd_raw: isize, notify_msg: u32) {
    std::thread::spawn(move || unsafe {
        let mut hkey = HKEY::default();
        let sk = to_wide(VD_KEY);
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sk.as_ptr()),
            Some(0),
            KEY_NOTIFY | KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return;
        }
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        loop {
            let res = RegNotifyChangeKeyValue(
                hkey,
                true,
                REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME,
                None,
                false,
            );
            if res.is_err() {
                break;
            }
            if PostMessageW(Some(hwnd), notify_msg, WPARAM(0), LPARAM(0)).is_err() {
                break;
            }
        }
        let _ = RegCloseKey(hkey);
    });
}

pub fn query_desktops() -> DesktopsState {
    let ids = read_reg_binary(VD_KEY, "VirtualDesktopIDs").unwrap_or_default();
    let current = read_reg_binary(VD_KEY, "CurrentVirtualDesktop");

    if ids.len() < 16 {
        return DesktopsState {
            desktops: vec![DesktopEntry {
                index: 0,
                name: "Desktop 1".into(),
                is_active: true,
            }],
            active_index: 0,
        };
    }

    let count = ids.len() / 16;
    let mut desktops = Vec::with_capacity(count);
    let mut active_index = 0usize;

    for i in 0..count {
        let chunk = &ids[i * 16..(i + 1) * 16];
        let is_active = current.as_deref() == Some(chunk);
        if is_active {
            active_index = i;
        }
        let guid_str = format_guid_le(chunk);
        let subkey = format!(r"{VD_KEY}\Desktops\{guid_str}");
        let custom_name = read_reg_string(&subkey, "Name")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        desktops.push(DesktopEntry {
            index: i,
            name: custom_name.unwrap_or_else(|| format!("Desktop {}", i + 1)),
            is_active,
        });
    }

    if !desktops.iter().any(|d| d.is_active)
        && let Some(first) = desktops.first_mut()
    {
        first.is_active = true;
        active_index = 0;
    }

    DesktopsState {
        desktops,
        active_index,
    }
}

pub fn switch_desktop_by_delta(delta: isize) {
    if delta == 0 {
        return;
    }
    let steps = delta.unsigned_abs().min(16);
    let dir_vk = if delta > 0 { VK_RIGHT } else { VK_LEFT };
    std::thread::spawn(move || {
        wait_mouse_buttons_up();
        send_win_ctrl_arrows(dir_vk, steps);
    });
}

fn send_win_ctrl_arrows(arrow: VIRTUAL_KEY, steps: usize) {
    let mods_down = [
        make_key_input(VK_LWIN, false, true),
        make_key_input(VK_LCONTROL, false, false),
    ];
    let arrow_down = [make_key_input(arrow, false, true)];
    let arrow_up = [make_key_input(arrow, true, true)];
    let mods_up = [
        make_key_input(VK_LCONTROL, true, false),
        make_key_input(VK_LWIN, true, true),
    ];
    let sz = std::mem::size_of::<INPUT>() as i32;
    unsafe {
        SendInput(&mods_down, sz);
    }
    std::thread::sleep(std::time::Duration::from_millis(16));
    for i in 0..steps {
        unsafe {
            SendInput(&arrow_down, sz);
        }
        std::thread::sleep(std::time::Duration::from_millis(18));
        unsafe {
            SendInput(&arrow_up, sz);
        }
        if i + 1 < steps {
            std::thread::sleep(std::time::Duration::from_millis(85));
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(14));
    unsafe {
        SendInput(&mods_up, sz);
    }
}

fn format_guid_le(b: &[u8]) -> String {
    let d1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let d2 = u16::from_le_bytes([b[4], b[5]]);
    let d3 = u16::from_le_bytes([b[6], b[7]]);
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        d1, d2, d3, b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_reg_binary(subkey: &str, value_name: &str) -> Option<Vec<u8>> {
    unsafe {
        let mut hkey = HKEY::default();
        let sk = to_wide(subkey);
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sk.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }
        let vn = to_wide(value_name);
        let mut ty = REG_BINARY;
        let mut size = 0u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(vn.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut size),
        )
        .is_ok();
        if !ok || size == 0 || size > 65536 {
            let _ = RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(vn.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok && ty == REG_BINARY {
            buf.truncate(size as usize);
            Some(buf)
        } else {
            None
        }
    }
}

fn read_reg_string(subkey: &str, value_name: &str) -> Option<String> {
    unsafe {
        let mut hkey = HKEY::default();
        let sk = to_wide(subkey);
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sk.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }
        let vn = to_wide(value_name);
        let mut ty = REG_SZ;
        let mut size = 0u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(vn.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut size),
        )
        .is_ok();
        if !ok || size < 2 || size > 4096 {
            let _ = RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(vn.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok && ty == REG_SZ {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        } else {
            None
        }
    }
}

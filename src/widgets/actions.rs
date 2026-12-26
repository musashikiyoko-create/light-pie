use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput,
    VIRTUAL_KEY, VK_A, VK_LBUTTON, VK_LWIN, VK_N, VK_RBUTTON, VK_TAB,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, SC_TASKLIST, SW_SHOWNORMAL, WM_SYSCOMMAND,
};
use windows::core::{PCWSTR, w};

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn open_shell_target(target: &str) {
    let target = target.to_string();
    std::thread::spawn(move || {
        let op = to_wide("open");
        let file = to_wide(&target);
        unsafe {
            ShellExecuteW(
                None,
                PCWSTR(op.as_ptr()),
                PCWSTR(file.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    });
}

pub fn open_shell_target_with_args(target: &str, args: &str) {
    let target = target.to_string();
    let args = args.to_string();
    std::thread::spawn(move || {
        let op = to_wide("open");
        let file = to_wide(&target);
        let params = to_wide(&args);
        unsafe {
            ShellExecuteW(
                None,
                PCWSTR(op.as_ptr()),
                PCWSTR(file.as_ptr()),
                PCWSTR(params.as_ptr()),
                None,
                SW_SHOWNORMAL,
            );
        }
    });
}

/// Opens the Start menu via Shell_TrayWnd SC_TASKLIST.
pub fn open_start_menu() {
    unsafe {
        if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())
            && !tray.0.is_null()
        {
            let _ = PostMessageW(
                Some(tray),
                WM_SYSCOMMAND,
                windows::Win32::Foundation::WPARAM(SC_TASKLIST as usize),
                windows::Win32::Foundation::LPARAM(0),
            );
            return;
        }
    }
    send_chord_after_mouse_release(&[(VK_LWIN, true)]);
}

/// Toggles Quick Settings via Win+A after mouse release.
pub fn open_quick_settings() {
    send_chord_after_mouse_release(&[(VK_LWIN, true), (VK_A, false)]);
}

/// Toggles Notification Center via Win+N.
pub fn open_notifications() {
    send_chord_after_mouse_release(&[(VK_LWIN, true), (VK_N, false)]);
}

/// Opens native Windows Task View via Win+Tab.
pub fn open_task_view() {
    send_chord_after_mouse_release(&[(VK_LWIN, true), (VK_TAB, false)]);
}

pub fn open_network_settings() {
    open_shell_target("ms-settings:network");
}

pub fn open_bluetooth_settings() {
    open_shell_target("ms-settings:bluetooth");
}

pub fn open_sound_mixer() {
    open_shell_target("ms-settings:apps-volume");
}

pub fn open_battery_settings() {
    open_shell_target("ms-settings:powersleep");
}

pub fn lock_workstation() {
    std::thread::spawn(|| unsafe {
        let _ = LockWorkStation();
    });
}

pub fn sleep_pc() {
    std::thread::spawn(|| unsafe {
        let _ = SetSuspendState(false, false, false);
    });
}

/// Waits until physical mouse buttons are fully released before sending a Win hotkey chord.
pub fn wait_mouse_buttons_up() {
    for _ in 0..30 {
        unsafe {
            let ldown = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16) & 0x8000 != 0;
            let rdown = (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16) & 0x8000 != 0;
            if !ldown && !rdown {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(18));
}

pub fn make_key_input(vk: VIRTUAL_KEY, key_up: bool, extended: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) as u16 };
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn send_chord_after_mouse_release(keys: &[(VIRTUAL_KEY, bool)]) {
    let owned = keys.to_vec();
    std::thread::spawn(move || {
        wait_mouse_buttons_up();
        let sz = std::mem::size_of::<INPUT>() as i32;
        if owned.len() <= 1 {
            let mut inputs = Vec::with_capacity(owned.len() * 2);
            for &(vk, ext) in &owned {
                inputs.push(make_key_input(vk, false, ext));
            }
            for &(vk, ext) in owned.iter().rev() {
                inputs.push(make_key_input(vk, true, ext));
            }
            unsafe {
                SendInput(&inputs, sz);
            }
            return;
        }
        let mods = &owned[..owned.len() - 1];
        let (main_vk, main_ext) = owned[owned.len() - 1];
        let mods_down: Vec<INPUT> = mods
            .iter()
            .map(|&(vk, ext)| make_key_input(vk, false, ext))
            .collect();
        let main_down = [make_key_input(main_vk, false, main_ext)];
        let main_up = [make_key_input(main_vk, true, main_ext)];
        let mods_up: Vec<INPUT> = mods
            .iter()
            .rev()
            .map(|&(vk, ext)| make_key_input(vk, true, ext))
            .collect();
        unsafe {
            SendInput(&mods_down, sz);
        }
        std::thread::sleep(std::time::Duration::from_millis(16));
        unsafe {
            SendInput(&main_down, sz);
        }
        std::thread::sleep(std::time::Duration::from_millis(18));
        unsafe {
            SendInput(&main_up, sz);
        }
        std::thread::sleep(std::time::Duration::from_millis(12));
        unsafe {
            SendInput(&mods_up, sz);
        }
    });
}

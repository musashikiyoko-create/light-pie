use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::Win32::Foundation::{CloseHandle, HANDLE, LPARAM, WPARAM};
use windows::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
    REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::PCWSTR;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "LightPie";
const IFEO_TASKMGR_KEY: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";
const IFEO_DEBUGGER_VALUE: &str = "Debugger";
const FILES_FOLDER_CMD_KEY: &str = r"Software\Classes\Folder\shell\open\command";
const FILES_WINE_CMD_KEY: &str =
    r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command";
const FILES_WINE_CLSID_KEY: &str =
    r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";
pub const ADMIN_TASK_NAME: &str = "LightPieElevated";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemStatus {
    pub is_elevated: bool,
    pub start_at_boot: bool,
    pub admin_at_boot: bool,
    pub taskmgr_replaced: bool,
    pub files_default: bool,
}

impl SystemStatus {
    pub fn query() -> Self {
        let is_elevated = is_process_elevated();
        let admin_at_boot = has_elevated_boot_task();
        let std_boot = has_standard_boot_entry();
        let taskmgr_replaced = is_taskmgr_replaced();
        let files_default = is_files_default();
        Self {
            is_elevated,
            start_at_boot: admin_at_boot || std_boot,
            admin_at_boot,
            taskmgr_replaced,
            files_default,
        }
    }
}

pub fn is_process_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut TOKEN_ELEVATION as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
}

pub fn has_standard_boot_entry() -> bool {
    read_reg_string(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

pub fn has_elevated_boot_task() -> bool {
    Command::new("schtasks.exe")
        .args(["/Query", "/TN", ADMIN_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn is_taskmgr_replaced() -> bool {
    read_reg_string(HKEY_LOCAL_MACHINE, IFEO_TASKMGR_KEY, IFEO_DEBUGGER_VALUE)
        .map(|s| s.to_lowercase().contains("lightpie.exe"))
        .unwrap_or(false)
}

pub fn set_taskmgr_replaced(enabled: bool) -> bool {
    if enabled {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let cmd = format!("\"{}\" --monitor", exe.display());
        write_reg_string(
            HKEY_LOCAL_MACHINE,
            IFEO_TASKMGR_KEY,
            IFEO_DEBUGGER_VALUE,
            &cmd,
        )
    } else {
        delete_reg_value(HKEY_LOCAL_MACHINE, IFEO_TASKMGR_KEY, IFEO_DEBUGGER_VALUE)
    }
}

pub fn is_files_default() -> bool {
    read_reg_string(HKEY_CURRENT_USER, FILES_WINE_CMD_KEY, "")
        .map(|s| s.to_lowercase().contains("lightpie.exe"))
        .unwrap_or(false)
}

/// Registers or unregisters Light Pie Files as the Win+E and folder open handler (HKCU only).
pub fn set_files_default(enabled: bool) -> bool {
    if enabled {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let cmd_folder = format!("\"{}\" --files \"%1\"", exe.display());
        let cmd_wine = format!("\"{}\" --files", exe.display());
        let ok1 = write_reg_string(HKEY_CURRENT_USER, FILES_FOLDER_CMD_KEY, "", &cmd_folder)
            && write_reg_string(HKEY_CURRENT_USER, FILES_FOLDER_CMD_KEY, "DelegateExecute", "");
        let ok2 = write_reg_string(HKEY_CURRENT_USER, FILES_WINE_CMD_KEY, "", &cmd_wine)
            && write_reg_string(HKEY_CURRENT_USER, FILES_WINE_CMD_KEY, "DelegateExecute", "");
        ok1 && ok2
    } else {
        delete_reg_tree(HKEY_CURRENT_USER, r"Software\Classes\Folder");
        delete_reg_tree(HKEY_CURRENT_USER, FILES_WINE_CLSID_KEY);
        true
    }
}

pub fn set_standard_boot(enabled: bool) {
    if enabled {
        if let Ok(exe) = std::env::current_exe() {
            let quoted = format!("\"{}\"", exe.display());
            let _ = write_reg_string(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, &quoted);
        }
    } else {
        let _ = delete_reg_value(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
    }
}

pub fn install_elevated_boot_task() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe_str = exe.display().to_string();
    let dir_str = exe
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    let user_domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let user_name = std::env::var("USERNAME").unwrap_or_default();
    let user_id = if !user_domain.is_empty() && !user_name.is_empty() {
        format!("{user_domain}\\{user_name}")
    } else {
        user_name
    };

    let ps_cmd = format!(
        "$a = New-ScheduledTaskAction -Execute '{}' -WorkingDirectory '{}'; \
         $t = New-ScheduledTaskTrigger -AtLogOn -User '{}'; \
         $p = New-ScheduledTaskPrincipal -UserId '{}' -LogonType Interactive -RunLevel Highest; \
         $s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew; \
         Register-ScheduledTask -TaskName '{}' -Action $a -Trigger $t -Principal $p -Settings $s -Force | Out-Null",
        exe_str.replace('\'', "''"),
        dir_str.replace('\'', "''"),
        user_id.replace('\'', "''"),
        user_id.replace('\'', "''"),
        ADMIN_TASK_NAME,
    );

    let ok = Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if ok {
        let _ = delete_reg_value(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
    }
    ok
}

pub fn remove_elevated_boot_task() -> bool {
    Command::new("schtasks.exe")
        .args(["/Delete", "/TN", ADMIN_TASK_NAME, "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn request_uac_relaunch(arg: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let verb = to_wide("runas");
    let file = to_wide(&exe.display().to_string());
    let params = to_wide(arg);
    let h = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            None,
            SW_SHOWNORMAL,
        )
    };
    (h.0 as isize) > 32
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_reg_string(root: HKEY, subkey: &str, value: &str) -> Option<String> {
    unsafe {
        let mut hkey = HKEY::default();
        let sk = to_wide(subkey);
        if RegOpenKeyExW(root, PCWSTR(sk.as_ptr()), Some(0), KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let vn = to_wide(value);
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

fn write_reg_string(root: HKEY, subkey: &str, value: &str, data: &str) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let sk = to_wide(subkey);
        if RegCreateKeyExW(
            root,
            PCWSTR(sk.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
        .is_err()
        {
            return false;
        }
        let vn = to_wide(value);
        let wd = to_wide(data);
        let bytes = std::slice::from_raw_parts(wd.as_ptr() as *const u8, wd.len() * 2);
        let ok = RegSetValueExW(hkey, PCWSTR(vn.as_ptr()), Some(0), REG_SZ, Some(bytes)).is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}

fn delete_reg_value(root: HKEY, subkey: &str, value: &str) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let sk = to_wide(subkey);
        if RegOpenKeyExW(root, PCWSTR(sk.as_ptr()), Some(0), KEY_SET_VALUE, &mut hkey).is_err() {
            return false;
        }
        let vn = to_wide(value);
        let ok = RegDeleteValueW(hkey, PCWSTR(vn.as_ptr())).is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}

fn delete_reg_tree(root: HKEY, subkey: &str) {
    unsafe {
        let sk = to_wide(subkey);
        let _ = RegDeleteTreeW(root, PCWSTR(sk.as_ptr()));
    }
}

/// Runs the elevated logon scheduled task if configured, returning true on launch.
pub fn run_elevated_task_if_available() -> bool {
    if !has_elevated_boot_task() {
        return false;
    }
    Command::new("schtasks.exe")
        .args(["/Run", "/TN", ADMIN_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Ensures `pieon` and `pieoff` shortcuts work everywhere immediately:
/// 1. `%LOCALAPPDATA%\Microsoft\WindowsApps\pieon.cmd` & `pieoff.cmd` (already in live Windows PATH -> works in Win+R & open terminals with zero reboot).
/// 2. `pieon.cmd` & `pieoff.cmd` next to `lightpie.exe` + User `PATH` + `WM_SETTINGCHANGE("Environment")` broadcast.
/// 3. Start Menu `pieon.lnk` and `pieoff.lnk` (works in Windows Start Search with zero console window).
pub fn ensure_toggle_shortcuts() {
    let Ok(exe_path) = std::env::current_exe() else {
        return;
    };
    let exe = exe_path.display().to_string();
    let Some(dir) = exe_path.parent() else {
        return;
    };
    let dir_str = dir.display().to_string();

    let want_on = format!("@echo off\r\nstart \"\" \"{exe}\" --on\r\n");
    let want_off = format!("@echo off\r\n\"{exe}\" --off\r\n");

    let write_if_diff = |p: &std::path::Path, content: &str| {
        if std::fs::read_to_string(p).ok().as_deref() != Some(content) {
            let _ = std::fs::write(p, content);
        }
    };

    // 1. Write pieon.cmd & pieoff.cmd next to lightpie.exe
    write_if_diff(&dir.join("pieon.cmd"), &want_on);
    write_if_diff(&dir.join("pieoff.cmd"), &want_off);

    // 2. Also write into %LOCALAPPDATA%\Microsoft\WindowsApps (already in live Windows 11 PATH!)
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let winapps = std::path::PathBuf::from(local_app).join(r"Microsoft\WindowsApps");
        if winapps.is_dir() {
            write_if_diff(&winapps.join("pieon.cmd"), &want_on);
            write_if_diff(&winapps.join("pieoff.cmd"), &want_off);
        }
    }

    // 3. Add Light Pie folder to HKCU\Environment\Path if not already present + broadcast WM_SETTINGCHANGE
    let cur_path = read_reg_string(HKEY_CURRENT_USER, "Environment", "Path").unwrap_or_default();
    let already_in_path = cur_path
        .split(';')
        .any(|p| p.trim().trim_end_matches('\\').eq_ignore_ascii_case(dir_str.trim_end_matches('\\')));
    if !already_in_path {
        let new_path = if cur_path.trim().is_empty() {
            dir_str.clone()
        } else if cur_path.trim_end().ends_with(';') {
            format!("{cur_path}{dir_str}")
        } else {
            format!("{cur_path};{dir_str}")
        };
        if write_reg_string(HKEY_CURRENT_USER, "Environment", "Path", &new_path) {
            let env_w = to_wide("Environment");
            unsafe {
                let mut _res = 0usize;
                let _ = SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    WPARAM(0),
                    LPARAM(env_w.as_ptr() as isize),
                    SMTO_ABORTIFHUNG,
                    1000,
                    Some(&mut _res),
                );
            }
        }
    }

    // 4. Create Start Menu shortcuts pieon.lnk and pieoff.lnk
    if let Ok(appdata) = std::env::var("APPDATA") {
        let sm_dir = std::path::PathBuf::from(appdata)
            .join(r"Microsoft\Windows\Start Menu\Programs\Light Pie");
        let on_lnk = sm_dir.join("pieon.lnk");
        let off_lnk = sm_dir.join("pieoff.lnk");
        if !on_lnk.exists() || !off_lnk.exists() {
            let _ = std::fs::create_dir_all(&sm_dir);
            let esc = |s: &str| s.replace('\'', "''");
            let ps = format!(
                "$ws = New-Object -ComObject WScript.Shell; \
                 $s1 = $ws.CreateShortcut('{}'); $s1.TargetPath = '{}'; $s1.Arguments = '--on'; $s1.Description = 'Turn on Light Pie'; $s1.Save(); \
                 $s2 = $ws.CreateShortcut('{}'); $s2.TargetPath = '{}'; $s2.Arguments = '--off'; $s2.Description = 'Turn off Light Pie'; $s2.Save();",
                esc(&on_lnk.display().to_string()),
                esc(&exe),
                esc(&off_lnk.display().to_string()),
                esc(&exe),
            );
            let _ = Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    }
}

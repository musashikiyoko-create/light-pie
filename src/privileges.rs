use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
    REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HRESULT, PCWSTR};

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

const CLSID_TASKBAND_PIN: GUID = GUID::from_u128(0x90AA3A4E_1CBA_4233_B8BB_535773D48449);
const IID_IPINNED_LIST3: GUID = GUID::from_u128(0x0DD79AE2_D156_45D4_9EEB_3B549769E940);
const PLMC_EXPLORER: i32 = 4;

#[repr(C)]
struct IPinnedList3Vtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    enum_objects: *const c_void,
    get_pinnable_info: *const c_void,
    is_pinnable: *const c_void,
    resolve: *const c_void,
    legacy_modify: *const c_void,
    get_change_count: *const c_void,
    is_pinned: unsafe extern "system" fn(*mut c_void, *const c_void) -> HRESULT,
    get_pinned_item: *const c_void,
    get_app_id: *const c_void,
    item_change_notify: *const c_void,
    update_removed: *const c_void,
    pin_shell_link: *const c_void,
    get_pinned_for_app_id: *const c_void,
    modify: unsafe extern "system" fn(*mut c_void, *const c_void, *const c_void, i32) -> HRESULT,
}

#[repr(C)]
struct RawComObject {
    vtbl: *const IPinnedList3Vtbl,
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

/// Automatically pins `lightpie.exe` to the Windows 11 taskbar via `IPinnedList3`
/// if it is not already pinned. Safe to call on a background STA thread at startup.
pub fn ensure_pinned_to_taskbar() {
    let Ok(exe_path) = std::env::current_exe() else {
        return;
    };
    let exe_str = exe_path.display().to_string();

    // Fast path: check if Light Pie.lnk is already present in the User Pinned TaskBar folder
    if let Ok(appdata) = std::env::var("APPDATA") {
        let pinned_lnk = std::path::PathBuf::from(&appdata)
            .join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\Light Pie.lnk");
        if pinned_lnk.exists() {
            return;
        }
    }

    // Create a clean Start Menu shortcut so the pinned taskbar item displays as "Light Pie"
    let pin_target = if let Ok(appdata) = std::env::var("APPDATA") {
        let sm_dir = std::path::PathBuf::from(appdata)
            .join(r"Microsoft\Windows\Start Menu\Programs");
        let lnk = sm_dir.join("Light Pie.lnk");
        let esc = |s: &str| s.replace('\'', "''");
        let ps = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $s = $ws.CreateShortcut('{}'); $s.TargetPath = '{}'; $s.IconLocation = '{},0'; $s.Description = 'Light Pie'; $s.Save();",
            esc(&lnk.display().to_string()),
            esc(&exe_str),
            esc(&exe_str),
        );
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        if lnk.exists() {
            lnk.display().to_string()
        } else {
            exe_str
        }
    } else {
        exe_str
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut raw_ptr: *mut c_void = std::ptr::null_mut();
        let hr: windows::core::Result<windows::core::IUnknown> =
            CoCreateInstance(&CLSID_TASKBAND_PIN, None, CLSCTX_INPROC_SERVER);
        if let Ok(unk) = hr {
            let obj = windows::core::Interface::as_raw(&unk) as *mut RawComObject;
            let qi = ((*(*obj).vtbl).query_interface)(obj as *mut c_void, &IID_IPINNED_LIST3, &mut raw_ptr);
            if qi.is_ok() && !raw_ptr.is_null() {
                let pinned_list = raw_ptr as *mut RawComObject;
                let wide = to_wide(&pin_target);
                let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
                if !pidl.is_null() {
                    let already = ((*(*pinned_list).vtbl).is_pinned)(raw_ptr, pidl as *const c_void);
                    if already.0 != 0 {
                        let _ = ((*(*pinned_list).vtbl).modify)(
                            raw_ptr,
                            std::ptr::null(),
                            pidl as *const c_void,
                            PLMC_EXPLORER,
                        );
                    }
                    ILFree(Some(pidl));
                }
                ((*(*pinned_list).vtbl).release)(raw_ptr);
            }
        }
        CoUninitialize();
    }
}

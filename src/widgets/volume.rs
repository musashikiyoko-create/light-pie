use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, STGM_READ,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::{GUID, Result as WinResult, implement};

// PKEY_Device_FriendlyName = {a45c254e-df1c-4efd-8020-67d146a850e0}, pid 14
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xA45C254E_DF1C_4EFD_8020_67D146A850E0),
    pid: 14,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VolumeState {
    pub level: u8,
    pub muted: bool,
    pub available: bool,
}

impl VolumeState {
    pub fn icon(&self) -> &'static str {
        if !self.available || self.muted || self.level == 0 {
            "\u{E74F}"
        } else if self.level <= 25 {
            "\u{E992}"
        } else if self.level <= 55 {
            "\u{E993}"
        } else if self.level <= 80 {
            "\u{E994}"
        } else {
            "\u{E995}"
        }
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeNotifyCallback {
    hwnd_raw: isize,
    msg: u32,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeNotifyCallback_Impl {
    fn OnNotify(&self, _pdata: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> WinResult<()> {
        let hwnd = HWND(self.hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(Some(hwnd), self.msg, WPARAM(0), LPARAM(0));
        }
        Ok(())
    }
}

/// Registers an IAudioEndpointVolumeCallback on the default render device.
pub fn spawn_volume_watcher(hwnd_raw: isize, notify_msg: u32) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(enumerator): WinResult<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            CoUninitialize();
            return;
        };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
            CoUninitialize();
            return;
        };
        let Ok(endpoint): WinResult<IAudioEndpointVolume> = device.Activate(CLSCTX_ALL, None)
        else {
            CoUninitialize();
            return;
        };
        let cb: IAudioEndpointVolumeCallback = VolumeNotifyCallback {
            hwnd_raw,
            msg: notify_msg,
        }
        .into();
        if endpoint.RegisterControlChangeNotify(&cb).is_ok() {
            loop {
                std::thread::park();
            }
        }
        CoUninitialize();
    });
}

fn with_enumerator<T>(f: impl FnOnce(&IMMDeviceEnumerator) -> Option<T>) -> Option<T> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let did_init = hr.is_ok();
        let out = (|| {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            f(&enumerator)
        })();
        if did_init {
            CoUninitialize();
        }
        out
    }
}

fn with_endpoint<T>(f: impl FnOnce(&IAudioEndpointVolume) -> Option<T>) -> Option<T> {
    with_enumerator(|enumerator| unsafe {
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        f(&endpoint)
    })
}

pub fn query_volume() -> VolumeState {
    with_endpoint(|ep| unsafe {
        let scalar = ep.GetMasterVolumeLevelScalar().ok()?;
        let muted = ep.GetMute().ok()?.as_bool();
        let level = (scalar * 100.0).round().clamp(0.0, 100.0) as u8;
        Some(VolumeState {
            level,
            muted,
            available: true,
        })
    })
    .unwrap_or_default()
}

pub fn toggle_mute() -> Option<VolumeState> {
    with_endpoint(|ep| unsafe {
        let muted = ep.GetMute().ok()?.as_bool();
        ep.SetMute(!muted, std::ptr::null()).ok()?;
        let scalar = ep.GetMasterVolumeLevelScalar().ok()?;
        Some(VolumeState {
            level: (scalar * 100.0).round().clamp(0.0, 100.0) as u8,
            muted: !muted,
            available: true,
        })
    })
}

pub fn adjust_volume(delta_pct: i32) -> Option<VolumeState> {
    with_endpoint(|ep| unsafe {
        let cur = ep.GetMasterVolumeLevelScalar().ok()?;
        let next = (cur + (delta_pct as f32) / 100.0).clamp(0.0, 1.0);
        ep.SetMasterVolumeLevelScalar(next, std::ptr::null()).ok()?;
        if delta_pct > 0 {
            let _ = ep.SetMute(false, std::ptr::null());
        }
        let muted = ep.GetMute().ok()?.as_bool();
        Some(VolumeState {
            level: (next * 100.0).round().clamp(0.0, 100.0) as u8,
            muted,
            available: true,
        })
    })
}

/// Checks whether an active audio endpoint matching `device_name` (e.g. "WH-1000XM5", "JBL Flip 7") is currently muted.
pub fn query_device_muted(device_name: &str, is_capture: bool) -> bool {
    let flow = if is_capture { eCapture } else { eRender };
    with_enumerator(|enumerator| {
        let matches = find_matching_endpoints(enumerator, flow, device_name);
        if let Some(first) = matches.first() {
            unsafe {
                let ep: IAudioEndpointVolume = first.Activate(CLSCTX_ALL, None).ok()?;
                return Some(ep.GetMute().ok()?.as_bool());
            }
        }
        None
    })
    .unwrap_or(false)
}

/// Toggles mute on all active endpoints matching `device_name`, falling back to the default endpoint.
pub fn toggle_device_mute(device_name: &str, is_capture: bool) -> Option<bool> {
    let flow = if is_capture { eCapture } else { eRender };
    with_enumerator(|enumerator| {
        let matches = find_matching_endpoints(enumerator, flow, device_name);
        if !matches.is_empty() {
            let mut next_muted: Option<bool> = None;
            for dev in &matches {
                unsafe {
                    if let Ok(ep) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                        let target = match next_muted {
                            Some(m) => m,
                            None => {
                                let cur = ep.GetMute().ok().map(|b| b.as_bool()).unwrap_or(false);
                                next_muted = Some(!cur);
                                !cur
                            }
                        };
                        let _ = ep.SetMute(target, std::ptr::null());
                    }
                }
            }
            if next_muted.is_some() {
                return next_muted;
            }
        }
        // Fallback: mute/unmute default render or capture endpoint
        unsafe {
            let dev = enumerator.GetDefaultAudioEndpoint(flow, eConsole).ok()?;
            let ep: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
            let cur = ep.GetMute().ok()?.as_bool();
            ep.SetMute(!cur, std::ptr::null()).ok()?;
            Some(!cur)
        }
    })
}

fn find_matching_endpoints(
    enumerator: &IMMDeviceEnumerator,
    flow: EDataFlow,
    device_name: &str,
) -> Vec<IMMDevice> {
    let needle = device_name.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    unsafe {
        let Ok(coll) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return found;
        };
        let count = coll.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(dev) = coll.Item(i) else { continue };
            if let Some(fname) = endpoint_friendly_name(&dev)
                && fname.to_lowercase().contains(&needle)
            {
                found.push(dev);
            }
        }
    }
    found
}

fn endpoint_friendly_name(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let val = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok()?;
        let s = val.to_string();
        if s.is_empty() { None } else { Some(s) }
    }
}

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_ETHERNET_CSMACD, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::NetworkManagement::WiFi::{
    L2_NOTIFICATION_DATA, WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST,
    WLAN_NOTIFICATION_SOURCE_ACM, WLAN_NOTIFICATION_SOURCE_MSM, WlanCloseHandle,
    WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface,
    WlanRegisterNotification, wlan_interface_state_connected,
    wlan_intf_opcode_current_connection,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkKind {
    Wifi { ssid: String, quality: u32 },
    Ethernet,
    Disconnected,
}

impl Default for NetworkKind {
    fn default() -> Self {
        Self::Disconnected
    }
}

impl NetworkKind {
    pub fn icon(&self) -> &'static str {
        match self {
            NetworkKind::Wifi { quality, .. } => match quality {
                0..=24 => "\u{E872}",
                25..=49 => "\u{E873}",
                50..=74 => "\u{E874}",
                _ => "\u{E701}",
            },
            NetworkKind::Ethernet => "\u{E839}",
            NetworkKind::Disconnected => "\u{F384}",
        }
    }

    pub fn short_label(&self) -> String {
        match self {
            NetworkKind::Wifi { ssid, quality } => {
                if ssid.is_empty() {
                    format!("{quality}%")
                } else {
                    ssid.clone()
                }
            }
            NetworkKind::Ethernet => "Ethernet".into(),
            NetworkKind::Disconnected => "Offline".into(),
        }
    }
}

struct WlanCtx {
    hwnd_raw: isize,
    msg: u32,
}

unsafe extern "system" fn wlan_notify_cb(
    _data: *mut L2_NOTIFICATION_DATA,
    ctx: *mut core::ffi::c_void,
) {
    if ctx.is_null() {
        return;
    }
    let info = unsafe { &*(ctx as *const WlanCtx) };
    let hwnd = HWND(info.hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        let _ = PostMessageW(Some(hwnd), info.msg, WPARAM(0), LPARAM(0));
    }
}

/// Registers for WLAN interface change notifications.
pub fn spawn_network_watcher(hwnd_raw: isize, notify_msg: u32) {
    std::thread::spawn(move || unsafe {
        let mut negotiated = 0u32;
        let mut handle = HANDLE::default();
        if WlanOpenHandle(2, None, &mut negotiated, &mut handle) != 0 {
            return;
        }
        let ctx = Box::into_raw(Box::new(WlanCtx {
            hwnd_raw,
            msg: notify_msg,
        }));
        let mut prev = 0u32;
        let res = WlanRegisterNotification(
            handle,
            WLAN_NOTIFICATION_SOURCE_ACM | WLAN_NOTIFICATION_SOURCE_MSM,
            true,
            Some(wlan_notify_cb),
            Some(ctx as *const _),
            None,
            Some(&mut prev),
        );
        if res == 0 {
            loop {
                std::thread::park();
            }
        }
        let _ = Box::from_raw(ctx);
        WlanCloseHandle(handle, None);
    });
}

pub fn query_network() -> NetworkKind {
    if let Some(wifi) = query_wifi() {
        return wifi;
    }
    if has_active_ethernet() {
        return NetworkKind::Ethernet;
    }
    NetworkKind::Disconnected
}

fn query_wifi() -> Option<NetworkKind> {
    unsafe {
        let mut negotiated = 0u32;
        let mut handle = HANDLE::default();
        if WlanOpenHandle(2, None, &mut negotiated, &mut handle) != 0 {
            return None;
        }

        let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let res = WlanEnumInterfaces(handle, None, &mut list_ptr);
        if res != 0 || list_ptr.is_null() {
            WlanCloseHandle(handle, None);
            return None;
        }

        let mut found = None;
        let count = (*list_ptr).dwNumberOfItems as usize;
        let items = std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), count);

        for iface in items {
            if iface.isState == wlan_interface_state_connected {
                let mut data_size = 0u32;
                let mut data_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
                let q = WlanQueryInterface(
                    handle,
                    &iface.InterfaceGuid,
                    wlan_intf_opcode_current_connection,
                    None,
                    &mut data_size,
                    &mut data_ptr,
                    None,
                );
                if q == 0 && !data_ptr.is_null() {
                    let attrs = &*(data_ptr as *const WLAN_CONNECTION_ATTRIBUTES);
                    let ssid_len = (attrs.wlanAssociationAttributes.dot11Ssid.uSSIDLength as usize)
                        .min(attrs.wlanAssociationAttributes.dot11Ssid.ucSSID.len());
                    let ssid = String::from_utf8_lossy(
                        &attrs.wlanAssociationAttributes.dot11Ssid.ucSSID[..ssid_len],
                    )
                    .trim()
                    .to_string();
                    let quality = attrs.wlanAssociationAttributes.wlanSignalQuality;
                    WlanFreeMemory(data_ptr);
                    found = Some(NetworkKind::Wifi { ssid, quality });
                    break;
                } else {
                    found = Some(NetworkKind::Wifi {
                        ssid: "Wi-Fi".into(),
                        quality: 100,
                    });
                    break;
                }
            }
        }

        WlanFreeMemory(list_ptr as *mut _);
        WlanCloseHandle(handle, None);
        found
    }
}

fn has_active_ethernet() -> bool {
    unsafe {
        let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table_ptr).is_err() || table_ptr.is_null() {
            return false;
        }
        let count = (*table_ptr).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count);
        let mut active = false;
        for row in rows {
            if row.Type == IF_TYPE_ETHERNET_CSMACD
                && row.OperStatus == IfOperStatusUp
                && row.InterfaceAndOperStatusFlags._bitfield & 0x01 != 0
            {
                active = true;
                break;
            }
        }
        FreeMibTable(table_ptr as *const _);
        active
    }
}

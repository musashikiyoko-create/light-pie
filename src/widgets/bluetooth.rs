use std::collections::HashSet;

use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_FIND_RADIO_PARAMS, BluetoothFindFirstRadio, BluetoothFindNextRadio,
    BluetoothFindRadioClose,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_ALLCLASSES, DIGCF_PRESENT, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW,
    SetupDiGetDevicePropertyW,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_FriendlyName, DEVPROP_TYPE_BOOLEAN,
    DEVPROP_TYPE_BYTE, DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT32, DEVPROPTYPE,
};
use windows::Win32::Foundation::{CloseHandle, DEVPROPKEY, HANDLE};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::{GUID, PCWSTR, w};

use super::volume;

// IOCTL_BTH_DISCONNECT_DEVICE drops the ACL/LE link without unpairing.
const IOCTL_BTH_DISCONNECT_DEVICE: u32 = 0x0041_000C;

// {83DA6326-97A6-4088-9453-A1923F573B29}, pid 15 -> DEVPKEY_Device_IsConnected
const DEVPKEY_IS_CONNECTED: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x83DA6326_97A6_4088_9453_A1923F573B29),
    pid: 15,
};

// {2BD67D8B-8BEB-48D5-87E0-6CDA3428040A}, pid 1 -> DEVPKEY_Bluetooth_DeviceAddress
const DEVPKEY_BT_ADDRESS: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x2BD67D8B_8BEB_48D5_87E0_6CDA3428040A),
    pid: 1,
};

// {2BD67D8B-8BEB-48D5-87E0-6CDA3428040A}, pid 10 -> DEVPKEY_Bluetooth_ClassOfDevice
const DEVPKEY_BT_COD: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x2BD67D8B_8BEB_48D5_87E0_6CDA3428040A),
    pid: 10,
};

// {104EA319-6EE2-4701-BD47-8DDBF425BBE5}, pid 2 -> DEVPKEY_Bluetooth_Battery (HFP/BLE battery %)
const DEVPKEY_BT_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
    pid: 2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtDeviceKind {
    Gamepad,
    Headphones,
    Headset,
    Speaker,
    Microphone,
    Mouse,
    Keyboard,
    Phone,
    Watch,
    Pen,
    Camera,
    Display,
    Printer,
    Generic,
}

impl BtDeviceKind {
    pub fn icon(self) -> &'static str {
        match self {
            BtDeviceKind::Gamepad => "\u{E7FC}",
            BtDeviceKind::Headphones => "\u{E7F6}",
            BtDeviceKind::Headset => "\u{E95B}",
            BtDeviceKind::Speaker => "\u{E7F5}",
            BtDeviceKind::Microphone => "\u{E720}",
            BtDeviceKind::Mouse => "\u{E962}",
            BtDeviceKind::Keyboard => "\u{E765}",
            BtDeviceKind::Phone => "\u{E8EA}",
            BtDeviceKind::Watch => "\u{E916}",
            BtDeviceKind::Pen => "\u{EDFB}",
            BtDeviceKind::Camera => "\u{E722}",
            BtDeviceKind::Display => "\u{E7F4}",
            BtDeviceKind::Printer => "\u{E749}",
            BtDeviceKind::Generic => "\u{E702}",
        }
    }

    pub fn is_audio(self) -> bool {
        matches!(
            self,
            BtDeviceKind::Headphones
                | BtDeviceKind::Headset
                | BtDeviceKind::Speaker
                | BtDeviceKind::Microphone
        )
    }

    pub fn is_capture(self) -> bool {
        matches!(self, BtDeviceKind::Microphone)
    }

    pub fn sort_priority(self) -> u8 {
        match self {
            BtDeviceKind::Gamepad => 0,
            BtDeviceKind::Headphones | BtDeviceKind::Headset => 1,
            BtDeviceKind::Speaker => 2,
            BtDeviceKind::Mouse => 3,
            BtDeviceKind::Keyboard => 4,
            BtDeviceKind::Microphone => 5,
            BtDeviceKind::Phone => 6,
            BtDeviceKind::Watch => 7,
            BtDeviceKind::Pen => 8,
            BtDeviceKind::Camera => 9,
            BtDeviceKind::Display => 10,
            BtDeviceKind::Printer => 11,
            BtDeviceKind::Generic => 12,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothDevice {
    pub id: String,
    pub addr: u64,
    pub name: String,
    pub kind: BtDeviceKind,
    pub battery: Option<u8>,
    pub muted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BluetoothState {
    pub devices: Vec<BluetoothDevice>,
}

pub fn query_bluetooth() -> BluetoothState {
    let mut devices = Vec::new();
    let mut seen_addrs: HashSet<String> = HashSet::new();

    collect_enumerator(w!("BTHENUM"), "BTHENUM\\DEV_", &mut seen_addrs, &mut devices);
    collect_enumerator(w!("BTHLE"), "BTHLE\\DEV_", &mut seen_addrs, &mut devices);

    devices.sort_by(|a, b| {
        a.kind
            .sort_priority()
            .cmp(&b.kind.sort_priority())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    BluetoothState { devices }
}

/// Disconnects a Bluetooth device by 48-bit address without unpairing.
pub fn disconnect_device_async(bt_addr: u64) {
    if bt_addr == 0 {
        return;
    }
    std::thread::spawn(move || unsafe {
        let params = BLUETOOTH_FIND_RADIO_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
        };
        let mut h_radio = HANDLE::default();
        let Ok(h_find) = BluetoothFindFirstRadio(&params, &mut h_radio) else {
            return;
        };

        loop {
            if !h_radio.0.is_null() {
                let mut addr = bt_addr;
                let mut bytes_ret = 0u32;
                let _ = DeviceIoControl(
                    h_radio,
                    IOCTL_BTH_DISCONNECT_DEVICE,
                    Some(&mut addr as *mut u64 as *const core::ffi::c_void),
                    std::mem::size_of::<u64>() as u32,
                    None,
                    0,
                    Some(&mut bytes_ret),
                    None,
                );
                let _ = CloseHandle(h_radio);
                h_radio = HANDLE::default();
            }
            if BluetoothFindNextRadio(h_find, &mut h_radio).is_err() {
                break;
            }
        }
        let _ = BluetoothFindRadioClose(h_find);
    });
}

fn collect_enumerator(
    enumerator: PCWSTR,
    prefix: &str,
    seen_addrs: &mut HashSet<String>,
    out: &mut Vec<BluetoothDevice>,
) {
    unsafe {
        let Ok(dev_info) =
            SetupDiGetClassDevsW(None, enumerator, None, DIGCF_PRESENT | DIGCF_ALLCLASSES)
        else {
            return;
        };

        let mut idx = 0u32;
        loop {
            let mut dev_data = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(dev_info, idx, &mut dev_data).is_err() {
                break;
            }
            idx += 1;

            let Some(inst_id) = get_instance_id(dev_info, &mut dev_data) else {
                continue;
            };
            let upper = inst_id.to_uppercase();
            if !upper.starts_with(prefix) {
                continue;
            }

            if !get_prop_bool(dev_info, &dev_data, &DEVPKEY_IS_CONNECTED).unwrap_or(false) {
                continue;
            }

            let addr_key = get_prop_string(dev_info, &dev_data, &DEVPKEY_BT_ADDRESS)
                .map(|s| s.to_uppercase())
                .unwrap_or_else(|| extract_dev_hex(&upper, prefix));

            if !addr_key.is_empty() && !seen_addrs.insert(addr_key.clone()) {
                continue;
            }

            let addr = parse_bt_addr(&addr_key);

            let name = get_prop_string(dev_info, &dev_data, &DEVPKEY_Device_FriendlyName)
                .filter(|s| !s.is_empty())
                .or_else(|| get_prop_string(dev_info, &dev_data, &DEVPKEY_Device_DeviceDesc))
                .unwrap_or_else(|| "Bluetooth Device".into());

            let cod = get_prop_u32(dev_info, &dev_data, &DEVPKEY_BT_COD).unwrap_or(0);
            let battery = get_prop_u8(dev_info, &dev_data, &DEVPKEY_BT_BATTERY)
                .filter(|&b| b <= 100);
            let kind = classify_device(&name, cod);
            let muted = if kind.is_audio() {
                volume::query_device_muted(&name, kind.is_capture())
            } else {
                false
            };

            out.push(BluetoothDevice {
                id: if addr_key.is_empty() { inst_id } else { addr_key },
                addr,
                name,
                kind,
                battery,
                muted,
            });
        }

        let _ = SetupDiDestroyDeviceInfoList(dev_info);
    }
}

fn parse_bt_addr(s: &str) -> u64 {
    let clean: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    u64::from_str_radix(&clean, 16).unwrap_or(0)
}

fn classify_device(name: &str, cod: u32) -> BtDeviceKind {
    let n = name.to_lowercase();

    if contains_any(
        &n,
        &[
            "controller",
            "gamepad",
            "xbox",
            "dualsense",
            "dualshock",
            "joy-con",
            "joycon",
            "pro controller",
            "8bitdo",
            "stadia",
            "joystick",
            "flydigi",
            "gamesir",
            "gulikit",
            "scuf",
            "nintendo switch",
        ],
    ) {
        return BtDeviceKind::Gamepad;
    }

    if contains_any(
        &n,
        &[
            "speaker",
            "jbl",
            "flip ",
            "charge ",
            "xtreme",
            "boombox",
            "megaboom",
            "wonderboom",
            "marshall",
            "sonos",
            "soundbar",
            "soundlink",
            "homepod",
            "echo dot",
            "echo studio",
            "bose flex",
            "tribit",
            "srs-xb",
        ],
    ) {
        return BtDeviceKind::Speaker;
    }

    if contains_any(
        &n,
        &[
            "headset",
            "arctis",
            "hyperx",
            "cloud ",
            "blackshark",
            "kraken",
            "barracuda",
            "virtuoso",
            "hs80",
            "astro ",
            "jabra",
            "logitech g",
            "steelseries",
        ],
    ) {
        return BtDeviceKind::Headset;
    }

    if contains_any(
        &n,
        &[
            "headphone",
            "airpod",
            "earbud",
            "buds",
            "wh-1000",
            "wf-1000",
            "wh-ch",
            "bose nc",
            "quietcomfort",
            "qc35",
            "qc45",
            "beats",
            "sennheiser",
            "momentum",
            "soundcore",
            "nothing ear",
            "ath-",
            "hd 4",
            "hd 5",
            "hd 6",
            "sony",
            "xm3",
            "xm4",
            "xm5",
            "xm6",
            "pop 600",
            "airdopes",
            "rockerz",
            "nirvana",
            "nord buds",
            "encobuds",
        ],
    ) {
        return BtDeviceKind::Headphones;
    }

    if contains_any(
        &n,
        &[
            "mouse",
            "mx master",
            "mx anywhere",
            "mx vertical",
            "mx ergo",
            "g pro",
            "g305",
            "g502",
            "superlight",
            "viper",
            "deathadder",
            "basilisk",
            "orochi",
            "aerox",
            "trackpad",
            "magic trackpad",
        ],
    ) {
        return BtDeviceKind::Mouse;
    }

    if contains_any(
        &n,
        &[
            "keyboard",
            "keychron",
            "nuphy",
            "mx keys",
            "k380",
            "k780",
            "wooting",
            "anne pro",
            "rk61",
            "royal kludge",
            "magic keyboard",
            "aula",
            "akko",
        ],
    ) {
        return BtDeviceKind::Keyboard;
    }

    if contains_any(&n, &["microphone", " mic", "yeti", "shure", "rode ", "fifine"]) {
        return BtDeviceKind::Microphone;
    }
    if contains_any(
        &n,
        &[
            "iphone",
            "galaxy s",
            "galaxy z",
            "galaxy a",
            "pixel ",
            "oneplus ",
            "xiaomi",
            "redmi",
            "poco",
            "nothing phone",
            "phone",
        ],
    ) {
        return BtDeviceKind::Phone;
    }
    if contains_any(&n, &["watch", "fitbit", "garmin", "mi band", "smartband"]) {
        return BtDeviceKind::Watch;
    }
    if contains_any(&n, &["stylus", "surface pen", "apple pencil", "slim pen", " pen"]) {
        return BtDeviceKind::Pen;
    }
    if contains_any(&n, &["gopro", "camera", "insta360", "osmo", "sony a7"]) {
        return BtDeviceKind::Camera;
    }
    if contains_any(&n, &["bravia", "smart tv", "samsung tv", "lg tv", "monitor"]) {
        return BtDeviceKind::Display;
    }
    if contains_any(&n, &["printer", "laserjet", "deskjet", "pixma", "epson"]) {
        return BtDeviceKind::Printer;
    }

    if cod != 0 {
        let major = (cod >> 8) & 0x1F;
        let minor = (cod >> 2) & 0x3F;
        match major {
            0x02 => return BtDeviceKind::Phone,
            0x04 => match minor {
                0x01 | 0x02 | 0x06 => return BtDeviceKind::Headphones,
                0x04 => return BtDeviceKind::Microphone,
                0x05 | 0x07 | 0x08 | 0x0A => return BtDeviceKind::Speaker,
                0x0B | 0x0C | 0x0D | 0x0E | 0x0F => return BtDeviceKind::Display,
                _ => return BtDeviceKind::Headphones,
            },
            0x05 => {
                let sub = minor & 0x0F;
                if sub == 0x01 || sub == 0x02 {
                    return BtDeviceKind::Gamepad;
                }
                if (minor & 0x20) != 0 {
                    return BtDeviceKind::Mouse;
                }
                if (minor & 0x10) != 0 {
                    return BtDeviceKind::Keyboard;
                }
                if sub == 0x05 {
                    return BtDeviceKind::Pen;
                }
            }
            0x06 => {
                if (minor & 0x20) != 0 {
                    return BtDeviceKind::Printer;
                }
                if (minor & 0x08) != 0 {
                    return BtDeviceKind::Camera;
                }
                if (minor & 0x04) != 0 {
                    return BtDeviceKind::Display;
                }
            }
            0x07 => return BtDeviceKind::Watch,
            _ => {}
        }
    }

    BtDeviceKind::Generic
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

fn extract_dev_hex(upper_inst: &str, prefix: &str) -> String {
    upper_inst
        .strip_prefix(prefix)
        .and_then(|rest| rest.split('\\').next())
        .unwrap_or("")
        .to_string()
}

unsafe fn get_instance_id(
    dev_info: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    dev_data: &mut SP_DEVINFO_DATA,
) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDeviceInstanceIdW(dev_info, dev_data, Some(&mut buf), Some(&mut req)).is_ok()
    };
    if !ok {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

unsafe fn get_prop_bool(
    dev_info: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    dev_data: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<bool> {
    let mut prop_type = DEVPROPTYPE(0);
    let mut val = [0u8; 4];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDevicePropertyW(
            dev_info,
            dev_data,
            key,
            &mut prop_type,
            Some(&mut val),
            Some(&mut req),
            0,
        )
        .is_ok()
    };
    if ok && prop_type == DEVPROP_TYPE_BOOLEAN {
        Some(val[0] != 0)
    } else {
        None
    }
}

unsafe fn get_prop_u32(
    dev_info: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    dev_data: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<u32> {
    let mut prop_type = DEVPROPTYPE(0);
    let mut val = [0u8; 4];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDevicePropertyW(
            dev_info,
            dev_data,
            key,
            &mut prop_type,
            Some(&mut val),
            Some(&mut req),
            0,
        )
        .is_ok()
    };
    if ok && prop_type == DEVPROP_TYPE_UINT32 && req >= 4 {
        Some(u32::from_le_bytes(val))
    } else {
        None
    }
}

unsafe fn get_prop_u8(
    dev_info: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    dev_data: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<u8> {
    let mut prop_type = DEVPROPTYPE(0);
    let mut val = [0u8; 4];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDevicePropertyW(
            dev_info,
            dev_data,
            key,
            &mut prop_type,
            Some(&mut val),
            Some(&mut req),
            0,
        )
        .is_ok()
    };
    if ok && (prop_type == DEVPROP_TYPE_BYTE || prop_type == DEVPROP_TYPE_UINT32) && req >= 1 {
        Some(val[0])
    } else {
        None
    }
}

unsafe fn get_prop_string(
    dev_info: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    dev_data: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<String> {
    let mut prop_type = DEVPROPTYPE(0);
    let mut buf = [0u8; 512];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDevicePropertyW(
            dev_info,
            dev_data,
            key,
            &mut prop_type,
            Some(&mut buf),
            Some(&mut req),
            0,
        )
        .is_ok()
    };
    if !ok || prop_type != DEVPROP_TYPE_STRING || req < 2 {
        return None;
    }
    let words = (req as usize / 2).min(buf.len() / 2);
    let mut u16s = Vec::with_capacity(words);
    for chunk in buf[..words * 2].chunks_exact(2) {
        let w = u16::from_le_bytes([chunk[0], chunk[1]]);
        if w == 0 {
            break;
        }
        u16s.push(w);
    }
    Some(String::from_utf16_lossy(&u16s).trim().to_string())
}

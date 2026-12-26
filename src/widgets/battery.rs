use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatteryState {
    pub present: bool,
    pub percent: u8,
    pub charging: bool,
    pub saver: bool,
}

impl BatteryState {
    pub fn icon(&self) -> &'static str {
        if self.charging {
            match self.percent {
                0..=5 => "\u{E85A}",
                6..=15 => "\u{E85B}",
                16..=25 => "\u{E85C}",
                26..=35 => "\u{E85D}",
                36..=45 => "\u{E85E}",
                46..=55 => "\u{E85F}",
                56..=65 => "\u{E860}",
                66..=75 => "\u{E861}",
                76..=85 => "\u{E862}",
                _ => "\u{EA93}",
            }
        } else {
            match self.percent {
                0..=5 => "\u{E850}",
                6..=15 => "\u{E851}",
                16..=25 => "\u{E852}",
                26..=35 => "\u{E853}",
                36..=45 => "\u{E854}",
                46..=55 => "\u{E855}",
                56..=65 => "\u{E856}",
                66..=75 => "\u{E857}",
                76..=85 => "\u{E858}",
                86..=95 => "\u{E859}",
                _ => "\u{E83F}",
            }
        }
    }
}

pub fn query_battery() -> BatteryState {
    let mut sps = SYSTEM_POWER_STATUS::default();
    let ok = unsafe { GetSystemPowerStatus(&mut sps).is_ok() };
    if !ok {
        return BatteryState::default();
    }
    // 128 = No system battery, 255 = Unknown status
    if (sps.BatteryFlag & 128) != 0 || sps.BatteryLifePercent == 255 {
        return BatteryState::default();
    }
    BatteryState {
        present: true,
        percent: sps.BatteryLifePercent.min(100),
        charging: sps.ACLineStatus == 1 || (sps.BatteryFlag & 8) != 0,
        saver: sps.SystemStatusFlag != 0,
    }
}

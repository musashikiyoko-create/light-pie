pub mod actions;
pub mod active_window;
pub mod battery;
pub mod bluetooth;
pub mod desktops;
pub mod media;
pub mod network;
pub mod volume;

use windows::Win32::System::SystemInformation::GetLocalTime;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClockState {
    pub short: String,
    pub full: String,
    pub ms_until_next_minute: u32,
}

pub fn query_clock(use_24h: bool) -> ClockState {
    let st = unsafe { GetLocalTime() };
    let days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let dow = days.get(st.wDayOfWeek as usize).copied().unwrap_or("Day");
    let mon = months
        .get(st.wMonth.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("Mon");

    let time_str = if use_24h {
        format!("{:02}:{:02}", st.wHour, st.wMinute)
    } else {
        let (h12, suffix) = match st.wHour {
            0 => (12, "AM"),
            1..=11 => (st.wHour, "AM"),
            12 => (12, "PM"),
            _ => (st.wHour - 12, "PM"),
        };
        format!("{h12}:{:02} {suffix}", st.wMinute)
    };

    let rem_ms = ((60u32.saturating_sub(st.wSecond as u32)) * 1000)
        .saturating_sub(st.wMilliseconds as u32)
        + 60;

    ClockState {
        short: time_str.clone(),
        full: format!("{dow}, {:02} {mon}  {time_str}", st.wDay),
        ms_until_next_minute: rem_ms.clamp(250, 60_500),
    }
}

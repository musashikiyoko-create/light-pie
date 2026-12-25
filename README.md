# Light Pie

A small Windows 11 top status bar written in Rust.

Light Pie docks to the top edge of your primary monitor using the Windows AppBar API, draws directly onto a 32-bit BGRA surface over native DWM acrylic blur, and updates from Windows event callbacks rather than polling timers.

![Light Pie top bar](assets/bar.png)

## Download

Grab `lightpie.exe` (593 KB, single portable executable, no installer or runtime needed) from the [latest release](https://github.com/musashikiyoko-create/light-pie/releases/latest) and run it.

Right-click any empty space on the bar (or click Power -> Settings) to enable startup with Windows, admin mode, glass blur, bar height, or toggle individual items.

## Why this exists

Most Windows status bars bundle Python, Qt, or Electron and sit around 80 to 150 MB of RAM just to draw a clock and a volume indicator. An earlier prototype of this project using GPUI still took ~74 MB and produced a 36 MB binary because of the GPU swapchain and dependency tree.

Light Pie uses Win32, GDI grayscale text rasterization, and a small SDF shape renderer in `src/canvas.rs` with no DirectX, Direct2D, DirectWrite, or WebView dependencies.

![Resource usage comparison](assets/benchmarks.svg)

| Metric | Light Pie | GPUI prototype | YASB |
| --- | --- | --- | --- |
| Working set (idle) | 2.6 MB | 74.1 MB | ~130 MB |
| Private memory | 4.4 MB | 52.1 MB | ~125 MB |
| Executable / bundle | 593 KB | 36.0 MB | ~90 MB |
| Idle CPU (3s window) | 0.00% | 0.04% | ~0.5-1.5% |

Measured on Windows 11 26H2 (2880x1800 at 125% DPI).

## Settings

![Light Pie Settings](assets/settings.png)

Settings are saved to `lightpie.toml` next to the executable. Turning on **Start as administrator** creates a logon task in Windows Task Scheduler so Light Pie can run elevated on login without a UAC prompt.

## Controls

| Item | Left click | Right click | Middle click | Scroll |
| --- | --- | --- | --- | --- |
| Start button | Open Start menu | Open configured file manager | | |
| Active window | Open Task View | Open Task View | | |
| Clock | Toggle date | Notification Center | | |
| Media (auto-hides when idle) | Previous / Play-Pause / Next | | | |
| Bluetooth audio (headphones, speakers) | Mute or unmute device | Bluetooth Settings | Disconnect (keeps paired) | |
| Bluetooth controllers / peripherals | Disconnect (keeps paired) | Bluetooth Settings | Disconnect | |
| Wi-Fi | Quick Settings | Show/hide network name | Network Settings | |
| Volume | Mute or unmute | Quick Settings | Volume Mixer | Volume +/- 4% |
| Notifications | Notification Center | Notification Center | | |
| Power | Settings / Lock / Sleep / Reload / Quit | Open Settings | | |

## How updates work

- Active window title: `SetWinEventHook` (`EVENT_SYSTEM_FOREGROUND`, `EVENT_OBJECT_NAMECHANGE`)
- Volume and per-device mute: Core Audio `IAudioEndpointVolumeCallback`
- Media playback: WinRT `GlobalSystemMediaTransportControls` events, with YouTube foreground fallback when a browser disables SMTC next/previous
- Connected Bluetooth devices: `WM_DEVICECHANGE` + SetupAPI `BTHENUM` / `BTHLE` queries (`DEVPKEY_Device_IsConnected`) and `IOCTL_BTH_DISCONNECT_DEVICE` (disconnects without unpairing)
- Wi-Fi state: `WlanRegisterNotification`
- Clock: single `SetTimer` aligned to the next minute boundary
- Fullscreen apps: hides on `ABN_FULLSCREENAPP` and restores automatically when fullscreen exits

## Building from source

Requires Rust (MSVC toolchain) on Windows 11:

```powershell
cargo build --release
```

The stripped binary is written to `target\release\lightpie.exe`. See `lightpie.example.toml` for all configuration fields.

## License

MIT

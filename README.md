<p align="center">
  <img src="assets/logo.png" width="128" alt="Light Pie logo" />
</p>

<h1 align="center">Light Pie</h1>

A lightweight Windows 11 desktop suite written in Rust: top status bar, floating magnifying dock with Start and Search launcher, tabbed frosted file manager, desktop hardware gauge strip, and `Ctrl+Shift+Esc` System Monitor in a single executable.

Light Pie draws directly onto 32-bit premultiplied BGRA surfaces using Win32 and GDI with no DirectX, Direct2D, DirectWrite, GPUI, or WebView2 dependencies.

![Light Pie top bar](assets/bar.png)

![Light Pie bottom dock and Start/Search island](assets/dock.png)

## Included components

- **Top status bar**: AppBar-docked acrylic bar with Start button, active window title, clock, SMTC media controls (with YouTube next/previous fallback), dynamic Bluetooth Classic/BLE device icons with one-tap mute or disconnect, Wi-Fi, volume mute/scroll, battery level/charging indicator (auto-hides on desktops), notifications, and power strip.
- **Floating dock & launcher**: Bottom-left Windows Start + Search pill island opening a custom frosted launcher (pinned apps, all Start Menu apps, recent files, live app/file search, inline math) paired with a centered full-pill dock featuring parabolic cursor magnification, launch bounce, and active window indicators.
- **Files (`Win+E`)**: Built-in tabbed frosted-glass file manager with Quick Access, drive capacity bars, clickable breadcrumbs, sortable columns, live type-to-filter, Recycle Bin delete, and one-click Terminal launch. Destroys its window surface on close so it uses zero RAM when closed, with unified Light Pie Settings (no competing dock toggles).
- **Desktop monitor strip**: Draggable compact 3-gauge vertical bar strip (`CPU | Memory | GPU`) that hides automatically during fullscreen games and videos.
- **System Monitor (`Ctrl+Shift+Esc`)**: Optional Task Manager replacement with a 6-tab hardware rail (**Processes** with search, sortable CPU/Memory/Disk columns, heatmap shading, `End task`, and `Open location`; **Processor** with live per-core grid, base speed, threads, handles, and uptime; **Memory** with composition bar, commit, cache, and pools; **GPU** with NVML compute, VRAM bar, temp, power draw/limit, core/memory clocks, driver, and PCIe link; **Storage** with live I/O throughput and drive bars; **Network** with live download/upload curves and totals). Destroys its window surface on close so it uses zero RAM when closed.

![Light Pie Files](assets/files.png)

![Light Pie System Monitor — Processor](assets/monitor.png)

![Light Pie System Monitor — GPU](assets/monitor_gpu.png)

![Light Pie desktop monitor strip](assets/widget.png)

## Quick setup

### Option 1: Prebuilt executable (recommended)

1. Download `lightpie.exe` from the [latest release](https://github.com/musashikiyoko-create/light-pie/releases/latest) and place it in any permanent folder (for example `C:\Tools\LightPie\`).
2. Run `lightpie.exe`. On first run it creates a Start Menu shortcut (`Light Pie`), attempts to pin itself to the taskbar (on Windows 11 24H2+, Windows blocks silent programmatic taskbar pinning — right-click `Light Pie` in Start or `lightpie.exe` -> **Pin to taskbar** once), and starts with the top bar, bottom dock, Start/Search island, and desktop monitor strip enabled.
3. Right-click empty space on the top bar or dock (or click the gear icon in the launcher / System Monitor) to open **Settings**:
   - **General**: Turn on **Start with Windows**, **Start elevated** (registers a logon task that skips UAC on sign-in), and **Default file manager (`Win+E`)** if you want Light Pie Files to replace Explorer / RustyFiles.
   - **Bar**: Adjust blur, bar height, and 24-hour clock.
   - **Dock**: Toggle the dock, Start and search island, hover magnification, auto-hide, icon size, or **Hide Windows taskbar** (restores automatically if you turn it off or quit).
   - **Monitor**: Toggle the desktop monitor strip and **Replace Task Manager** (`Ctrl+Shift+Esc`).
   - **Bar Items**: Show or hide individual widgets on the top bar.

![Light Pie Settings](assets/settings.png)

### Option 2: Build from source

Requires the Rust MSVC toolchain on Windows 11:

```powershell
git clone https://github.com/musashikiyoko-create/light-pie.git
cd light-pie
cargo build --release
```

The stripped binary is written to `target\release\lightpie.exe`.

## Configuration (`lightpie.toml`)

Light Pie reads and saves settings to `lightpie.toml` in the same folder as `lightpie.exe`. See [lightpie.example.toml](lightpie.example.toml) for a complete template.

To customize pinned apps on the dock and launcher, edit the `[[dock.pins]]` entries in `lightpie.toml` and click **Reload config** in Settings (or restart Light Pie):

```toml
[dock]
enabled = true
show_left_island = true
magnify = true
auto_hide = false
hide_windows_taskbar = true
icon_size = 40

[[dock.pins]]
name = "Files"
path = "lightpie://files"

[[dock.pins]]
name = "Terminal"
path = "wt.exe"

[[dock.pins]]
name = "Brave"
path = "C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe"
```

Store/MSIX apps can also be pinned using `shell:AppsFolder\<PackageFamilyName>!<AppId>`.

## Resource usage

Most Windows desktop customization stacks run separate Python/Qt, Electron, or GPUI apps for the top bar, bottom dock, and system monitor. Light Pie combines them into one native Win32 process.

![Resource usage comparison](assets/benchmarks.svg)

![Memory usage across desktop workflow](assets/memory_timeline.svg)

| Metric | Light Pie (all-in-one) | Argus | RustyFiles (Files + Dock) | Combined (YASB + RustyFiles + Argus) |
| --- | --- | --- | --- | --- |
| Working set (idle) | 4.0 MB | 85.5 MB | 80.1 MB | ~245 MB |
| Private memory (idle) | 28.5 MB* | 276 MB | 559 MB | ~835+ MB |
| Executable / bundle | 897 KB | 60.8 MB | 94.1 MB | ~245 MB |
| Idle CPU (3-4s window) | 0.00% | ~0.5-1% | ~1-3% | ~2-4% |

\*Includes ~23.5 MB mapped by NVIDIA `nvml.dll` when GPU sensors are present. Without NVML (or bar-only), Light Pie sits around ~4.4-6 MB private memory. Measured on Windows 11 26H2 (2880x1800 at 125% DPI).

## Controls

### Top bar

| Item | Left click | Right click | Middle click | Scroll |
| --- | --- | --- | --- | --- |
| Start button | Open Start menu | Open configured file manager | | |
| Active window | Open Task View | Open Task View | | |
| Clock | Toggle full date | Notification Center | | |
| Media (auto-hides when idle) | Previous / Play-Pause / Next | | | |
| Bluetooth audio (headphones, speakers) | Mute or unmute device | Bluetooth Settings | Disconnect (keeps paired) | |
| Bluetooth controllers / peripherals | Disconnect (keeps paired) | Bluetooth Settings | Disconnect | |
| Wi-Fi | Quick Settings | Show/hide network name | Network Settings | |
| Volume | Mute or unmute | Quick Settings | Volume Mixer | Volume +/- 4% |
| Battery (laptops) | Power & Battery Settings | | | |
| Notifications | Notification Center | Notification Center | | |
| Power | Settings / Monitor / Lock / Sleep / Reload / Quit | Open Settings | | |

### Dock, launcher, and monitor

- **Left island (Windows icon / Search)**: Left-click opens the custom Start & Search launcher; right-click opens Windows Start.
- **Launcher**: Start typing anywhere to search installed apps, recent files, or evaluate math (`Up`/`Down` + `Enter`, `Esc` to close).
- **Center dock**: Light Pie automatically pins its own icon to the dock (left-click opens Settings, middle-click opens System Monitor, right-click quits Light Pie cleanly and restores the Windows taskbar). For other apps, left-click launches or focuses/minimizes, middle-click opens a new instance, and right-click closes a running app (or opens Settings on empty space).
- **Files (`Win+E`)**: `Ctrl+T` new tab, `Ctrl+W` close tab, `Ctrl+Shift+N` new folder, `Alt+Left`/`Right`/`Up` or `Backspace` to navigate, `Delete` to send to Recycle Bin, middle-click a folder to open in a new tab, right-click an item to reveal in Windows Explorer, or start typing in any folder to filter live.
- **Desktop monitor strip**: Drag to move (position is saved); click to open System Monitor; right-click for Settings.
- **System Monitor (`Ctrl+Shift+Esc`)**: Type to filter by name or PID, click column headers (`Name`, `CPU`, `Memory`) to sort, click a row and press `Delete` or click **End task** (or right-click a row) to terminate.
- **Fullscreen apps**: The bar, dock, left island, and desktop monitor strip hide automatically on `ABN_FULLSCREENAPP`, pause hardware polling while fullscreen, and restore when fullscreen exits.
- **Clean quit & automatic reconnect**: Quitting Light Pie (right-click the Light Pie icon on the dock, or **Power -> Quit** / **Settings -> Quit**) restores stock Windows completely — the Windows taskbar (including Start, Search bar, and tray), File Explorer (`Win+E`), Task Manager (`Ctrl+Shift+Esc`), and top work area. Launching Light Pie again automatically reconnects your enabled hooks.

## CLI flags

- `lightpie.exe --files [path]`: Open or focus the built-in file manager (optionally at a folder path; used by the `Win+E` handler).
- `lightpie.exe --settings`: Open or focus Settings in the running instance.
- `lightpie.exe --monitor`: Open or focus System Monitor (used by the Task Manager IFEO hook).

## License

MIT

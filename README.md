<p align="center">
  <img src="assets/banner.png" alt="WALLE — Low-RAM Windows Live Wallpaper Engine" width="100%" />
</p>

# WALLE

A lightweight, low-RAM live wallpaper engine for Windows built in Rust. **WALLE** plays hardware-accelerated video loops behind your desktop icons, automatically pauses on fullscreen/maximized windows or battery conditions, reclaims memory when idle or hidden to the system tray, and syncs a matching static frame to both your Windows desktop background and lock screen.

![WALLE Control Panel Screenshot](assets/screenshot.png)

---

## Features

- **Low-RAM Tray Architecture**
  - Runs as a single-instance background tray daemon. Closing or hiding the control panel destroys the WebView2 instance so UI memory drops to **0 MB** while wallpapers keep running.
  - **Free memory when paused:** Pauses `mpv` immediately on fullscreen/maximized apps (with an 8-second resident grace period for instant `Win+D` / `Alt+Tab` resume) and then terminates the player worker (`0.0 MB` video RAM), leaving the synced static desktop frame visible underneath.
- **Instant Window-Event Detection**
  - Uses Windows `SetWinEventHook` listeners (`foreground`, `minimize`, `move/size`) for immediate pause and resume transitions across displays.
- **Automatic Desktop & Lock Screen Frame Sync**
  - Extracts a frame from your active video at a configurable timestamp (`1.5s` by default) and applies it to your Windows desktop background (`IDesktopWallpaper`) and Windows lock screen (`Windows.System.UserProfile.LockScreen`), keeping paused transitions seamless and updating Windows' system accent color.
- **Smart Auto-Pause Triggers**
  - Pause independently per display on fullscreen apps or maximized windows.
  - Global pause on battery power and Windows Battery / Energy Saver.
- **Per-Display Controls & Audio**
  - Multi-monitor wallpaper assignment, `Fill screen` / `Fit inside` / `Stretch` scaling modes, and global + per-display mute and volume sliders.
  - Disables Windows SMTC (`--media-controls=no`) and media keys so live wallpapers never show up in media widgets or taskbar players.
- **Local Library & Web Acquisition**
  - Import local `.mp4`, `.mkv`, `.webm`, `.mov`, `.avi`, `.m4v`, or `.gif` files via file picker or drag-and-drop directly onto the window without duplicating local files.
  - Download directly from video URLs, live wallpaper pages (e.g., MotionBGs, MoeWalls), or `yt-dlp`-supported links.
- **Adaptive Theme & Accent**
  - Automatically extracts a contrast-safe accent color from the active wallpaper (falling back to Windows DWM system accent), with Dark/Light polarity and 5 manual accent presets (`Cobalt`, `Emerald`, `Violet`, `Amber`, `Rose`).
- **Keyboard Accent Sync (ASUS TUF/ROG)**
  - Optional toggle mirrors the live accent color onto the ASUS keyboard backlight through the ATKACPI device, with automatic re-apply and a status readout in Settings.

---

## Requirements

- **OS:** Windows 10 or Windows 11 (x64) with Microsoft Edge WebView2 Runtime (pre-installed on Windows 11)
- **Playback engine:** [`mpv`](https://mpv.io/) (`mpv.exe` on `PATH`, Scoop, or `Program Files`)
- **Optional downloader helper:** [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) (`yt-dlp.exe` on `PATH` or Scoop) for sites requiring extractor support

---

## Installation

### Option 1: Portable Executable (No Install)
Download `WALLE-Portable.exe` from **Releases** and run it directly—everything (including `WebView2Loader.dll`) is self-contained in one executable.

### Option 2: Windows Installer
1. Run `WALLE-Setup.exe` (per-user install, no administrator privileges required).
2. It installs `walle.exe`, `WebView2Loader.dll`, and `walle.ico` into `%LOCALAPPDATA%\Programs\WALLE`, adds Start Menu & Desktop shortcuts for Windows Search, and registers an uninstaller in **Settings → Apps → Installed apps**.

App configuration, downloaded videos, thumbnails, and captured sync frames are stored under `%APPDATA%\walle\`.

---

## Building from Source

### Prerequisites
- Rust toolchain (`x86_64-pc-windows-gnu` with `windres` from MinGW, or MSVC toolchain)
- Optional: [NSIS](https://nsis.sourceforge.io/) (`makensis`) to package `WALLE-Setup.exe`

### Build the Binary
```powershell
cargo build --release
```
`build.rs` embeds `assets/walle.ico` into `target\release\walle.exe` and copies `WebView2Loader.dll` beside the executable automatically.

### Package for GitHub Releases
```powershell
makensis installer\walle-portable.nsi   # -> dist\WALLE-Portable.exe
makensis installer\walle.nsi            # -> dist\WALLE-Setup.exe
```

---

## Project Layout

```text
├── assets/             # App icons (walle.ico, walle_64.rgba, walle_logo.png, walle.rc)
├── installer/          # NSIS installer script (walle.nsi)
├── src/
│   ├── main.rs         # Event loop, single-instance guard, tray icon, WebView2 IPC
│   ├── engine.rs       # Daemon loop, pause evaluation, accent extraction, frame sync
│   ├── player.rs       # Per-monitor mpv worker pool, IPC pipe, frame extraction
│   ├── win32_wallpaper.rs # WorkerW/Progman host, monitor & window inspection, WinRT lock screen
│   ├── keyboard.rs     # ASUS ATKACPI keyboard RGB control (TUF/ROG)
│   ├── downloader.rs   # Direct HTTP streaming, page video resolver, yt-dlp runner
│   └── config.rs       # AppConfig & LibraryStore persistence (%APPDATA%\walle)
├── ui/                 # Embedded HTML/CSS/JS control panel
├── build.rs            # Resource compilation and WebView2Loader.dll copy
└── Cargo.toml
```

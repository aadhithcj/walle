# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Stack

Rust desktop daemon (`tao` + `wry` WebView2 + `tray-icon` + `windows` Win32/WinRT) with an embedded single-binary HTML/CSS/JS control panel that unloads its WebView when hidden to the system tray for minimal background RAM.

## Users

Windows desktop and laptop users who want animated video wallpapers (primarily MP4, plus MKV/WebM/GIF) without paying the continuous RAM, CPU, or battery penalty of bloated wallpaper managers.

## Product Purpose

Run hardware-accelerated live wallpapers behind desktop icons on one or multiple monitors while staying lean in RAM, automatically pausing on system/app conditions, and syncing a captured frame to both the Windows desktop background and lock screen so paused states, system accent color, and lock screens remain visually seamless.

## Positioning

A low-RAM, tray-first Rust live wallpaper engine with aggressive unload-on-pause memory reclamation and automatic desktop/lockscreen static-frame synchronization.

## Operating Context

- Runs primarily as a silent Windows system-tray daemon; the control panel opens on demand and destroys/unloads the WebView2 instance when closed or sent to tray.
- Monitors foreground windows (fullscreen and maximized detection per monitor), AC/battery power state, and Windows Battery Saver status.
- Supports local video files (MP4, MKV, WebM, MOV, AVI) and remote wallpaper acquisition via direct URLs, `yt-dlp` supported links, and curated open-source/free video feeds.
- Supports per-monitor wallpaper assignment, independent pause rules, per-monitor/global audio toggle and volume, and auto-start with Windows.

## Capabilities and Constraints

- **UI Aesthetic (user-pinned):** Brutalist monotone UI.
- **Video playback & low RAM:** Hardware-accelerated video engine (`mpv` IPC backend and/or Windows Media Foundation) with memory-capped buffering and an Aggressive Low-RAM Mode that terminates the video worker on pause while leaving the synced static frame visible on the desktop.
- **Static & Lockscreen Sync:** Automatically extracts a crisp frame from the active live wallpaper and applies it as the Windows desktop wallpaper (updating system accent color) and Windows lock screen image.
- **Audio Control:** Global and per-monitor sound mute/unmute toggle and volume level.
- **Multi-Monitor:** Independent monitor enumeration, per-monitor wallpaper assignment, and per-monitor pause-on-maximized/fullscreen rules.
- **Downloader:** Direct MP4/video URL download, `yt-dlp` extraction for supported web URLs, and a built-in catalog of downloadable open-license video wallpapers.

## Brand Commitments

- User-pinned aesthetic: Brutalist monotone UI.
- Must remain lightweight in RAM and responsive during tray-daemon operation.

## Evidence on Hand

- Windows 10/11 target host (`x86_64-pc-windows-gnu`, `rustc 1.99.1`).
- WebView2 runtime (`158.0.4370.45`), `mpv` (`v0.42.0`), and `yt-dlp` detected on host.
- Greenfield repository at `D:\Coding Projects\livewall`.

## Product Principles

1. **Zero wasted memory:** Reclaim UI memory on tray hide and reclaim player memory on pause via static-frame handoff.
2. **Seamless pause transitions:** The desktop and lock screen always hold a matching frame of the active wallpaper so pauses and unlocks never flash a mismatched background.
3. **Predictable automation:** Fullscreen, maximized, battery, and battery-saver rules execute deterministically and explain why a wallpaper is currently paused.
4. **Honest utility:** Brutalist monotone controls expose exact live telemetry (RAM usage, state, monitor bounds, power state) without decorative clutter.

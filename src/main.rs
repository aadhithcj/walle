#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio_monitor;
mod config;
mod coverage;
mod downloader;
mod engine;
mod hotkeys;
mod keyboard;
mod player;
mod qos;
mod win32_wallpaper;

use config::{is_supported_media_ext, save_config, save_library, Playlist};
use engine::{
    add_video_to_library, advance_active_wallpaper, apply_autostart_setting,
    assign_and_sync_wallpaper, build_snapshot, create_shared_engine, force_sync_all_frames,
    spawn_daemon_loop, trigger_url_download, wake_engine, SharedEngine,
};
use hotkeys::{apply_hotkeys, HotkeyAction};
use serde::Deserialize;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use win32_wallpaper::{create_wake_message_window, try_acquire_single_instance_or_wake, WakeSignal};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Icon as WindowIcon, Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use wry::http::{header::CONTENT_TYPE, Request, Response};
use wry::{WebView, WebViewBuilder};

const UI_HTML: &str = include_str!("../ui/index.html");
const UI_CSS: &str = include_str!("../ui/styles.css");
const UI_JS: &str = include_str!("../ui/app.js");
const WALLE_ICON_RGBA: &[u8] = include_bytes!("../assets/walle_64.rgba");
const WALLE_LOGO_PNG: &[u8] = include_bytes!("../assets/walle_logo.png");

#[derive(Debug)]
enum UserEvent {
    OpenWindow,
    HideWindow,
    PushSnapshot,
    TogglePauseAll,
    ToggleMuteAll,
    NextWallpaper,
    PrevWallpaper,
    SystemChange,
    SyncFrames,
    RetryTray,
    QuitApp,
    IpcCommand(String),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum IpcPayload {
    GetState,
    ImportLocalFiles,
    AssignWallpaper {
        monitor_id: String,
        wallpaper_id: Option<String>,
    },
    AssignPlaylist {
        monitor_id: String,
        playlist_id: Option<String>,
    },
    UpdateMonitor {
        monitor_id: String,
        muted: Option<bool>,
        volume: Option<u8>,
        paused_manual: Option<bool>,
        scale_mode: Option<String>,
        playback_speed: Option<f64>,
        brightness: Option<i32>,
        contrast: Option<i32>,
        saturation: Option<i32>,
        hue: Option<i32>,
        sharpness: Option<i32>,
        rotation: Option<u16>,
    },
    ResetMonitorVisuals {
        monitor_id: String,
    },
    UpdateSettings {
        theme: Option<String>,
        accent: Option<String>,
        layout_mode: Option<String>,
        pause_on_fullscreen: Option<bool>,
        pause_on_maximized: Option<bool>,
        pause_on_covered: Option<bool>,
        pause_on_lock_or_display_off: Option<bool>,
        pause_on_battery: Option<bool>,
        pause_on_battery_saver: Option<bool>,
        reduce_motion_on_battery: Option<bool>,
        pause_apps: Option<Vec<String>>,
        aggressive_low_ram: Option<bool>,
        low_memory_guard: Option<bool>,
        hw_decode: Option<bool>,
        fps_cap: Option<u32>,
        sync_desktop: Option<bool>,
        sync_lockscreen: Option<bool>,
        sync_frame_seconds: Option<f64>,
        restore_wallpaper_on_quit: Option<bool>,
        global_muted: Option<bool>,
        global_paused: Option<bool>,
        auto_mute_fullscreen: Option<bool>,
        auto_mute_other_audio: Option<bool>,
        global_hotkeys: Option<bool>,
        auto_switch_mode: Option<String>,
        auto_switch_day_id: Option<Option<String>>,
        auto_switch_night_id: Option<Option<String>>,
        auto_switch_day_hour: Option<u8>,
        auto_switch_night_hour: Option<u8>,
        start_with_windows: Option<bool>,
        start_minimized: Option<bool>,
        keyboard_sync: Option<bool>,
    },
    ToggleFavorite {
        id: String,
    },
    TogglePin {
        id: String,
    },
    SavePlaylist {
        id: Option<String>,
        name: String,
        items: Vec<String>,
        interval_secs: u64,
        shuffle: bool,
    },
    DeletePlaylist {
        id: String,
    },
    NextWallpaper,
    PrevWallpaper,
    SyncFramesNow,
    DownloadUrl {
        url: String,
        title: Option<String>,
    },
    DismissDownload,
    DeleteWallpaper {
        id: String,
        delete_file: bool,
    },
    OpenDataFolder,
    RevealWallpaper {
        id: String,
    },
    ImportDroppedPaths {
        paths: Vec<String>,
    },
    HideToTray,
    QuitApp,
}

struct ActiveUi {
    window: Window,
    webview: WebView,
    // Last JSON pushed; identical snapshots are skipped to avoid needless re-renders
    last_snapshot: std::cell::RefCell<String>,
}

// Read by the telemetry thread so it only wakes the event loop while a window exists
static UI_OPEN: AtomicBool = AtomicBool::new(false);
static TRAY_READY: AtomicBool = AtomicBool::new(false);
static WAKE_HWND: AtomicIsize = AtomicIsize::new(0);

fn create_ui_window(
    target: &EventLoopWindowTarget<UserEvent>,
    proxy: EventLoopProxy<UserEvent>,
    shared: SharedEngine,
) -> Option<ActiveUi> {
    let win_icon = WindowIcon::from_rgba(WALLE_ICON_RGBA.to_vec(), 64, 64).ok();

    let window = WindowBuilder::new()
        .with_title("WALLE // Live Wallpaper Engine")
        .with_inner_size(tao::dpi::LogicalSize::new(1240.0, 780.0))
        .with_min_inner_size(tao::dpi::LogicalSize::new(920.0, 620.0))
        .with_window_icon(win_icon)
        .build(target)
        .ok()?;

    let proto_shared = Arc::clone(&shared);
    let ipc_proxy = proxy.clone();
    let drop_proxy = proxy.clone();

    let webview = WebViewBuilder::new()
        .with_custom_protocol("monolith".into(), move |_id, req: Request<Vec<u8>>| {
            let path = req.uri().path();
            match path {
                "/" | "/index.html" => Response::builder()
                    .header(CONTENT_TYPE, "text/html; charset=utf-8")
                    .body(UI_HTML.as_bytes().to_vec().into())
                    .unwrap(),
                "/styles.css" => Response::builder()
                    .header(CONTENT_TYPE, "text/css; charset=utf-8")
                    .body(UI_CSS.as_bytes().to_vec().into())
                    .unwrap(),
                "/app.js" => Response::builder()
                    .header(CONTENT_TYPE, "application/javascript; charset=utf-8")
                    .body(UI_JS.as_bytes().to_vec().into())
                    .unwrap(),
                "/walle-icon.png" => Response::builder()
                    .header(CONTENT_TYPE, "image/png")
                    .body(WALLE_LOGO_PNG.to_vec().into())
                    .unwrap(),
                p if p.starts_with("/thumb/") => {
                    let fname = p.trim_start_matches("/thumb/");
                    let safe = Path::new(fname)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let full = {
                        let (lock, _) = &*proto_shared;
                        let st = lock.lock().unwrap();
                        st.paths.thumbs.join(safe)
                    };
                    if let Ok(bytes) = fs::read(full) {
                        Response::builder()
                            .header(CONTENT_TYPE, "image/jpeg")
                            .body(bytes.into())
                            .unwrap()
                    } else {
                        Response::builder()
                            .status(404)
                            .body(Vec::new().into())
                            .unwrap()
                    }
                }
                p if p.starts_with("/frame/") => {
                    let fname = p.trim_start_matches("/frame/");
                    let safe = Path::new(fname)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let full = {
                        let (lock, _) = &*proto_shared;
                        let st = lock.lock().unwrap();
                        st.paths.frames.join(safe)
                    };
                    if let Ok(bytes) = fs::read(full) {
                        Response::builder()
                            .header(CONTENT_TYPE, "image/jpeg")
                            .body(bytes.into())
                            .unwrap()
                    } else {
                        Response::builder()
                            .status(404)
                            .body(Vec::new().into())
                            .unwrap()
                    }
                }
                _ => Response::builder()
                    .status(404)
                    .body(b"Not Found".to_vec().into())
                    .unwrap(),
            }
        })
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(UserEvent::IpcCommand(req.body().clone()));
        })
        .with_drag_drop_handler(move |event| {
            if let wry::DragDropEvent::Drop { paths, .. } = event {
                let strings: Vec<String> = paths
                    .iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect();
                if let Ok(json) = serde_json::to_string(&serde_json::json!({
                    "cmd": "import_dropped_paths",
                    "paths": strings,
                })) {
                    let _ = drop_proxy.send_event(UserEvent::IpcCommand(json));
                }
            }
            true
        })
        .with_url("http://monolith.localhost/index.html")
        .build(&window)
        .ok()?;

    UI_OPEN.store(true, Ordering::Relaxed);
    Some(ActiveUi {
        window,
        webview,
        last_snapshot: std::cell::RefCell::new(String::new()),
    })
}

fn push_snapshot_to_webview(ui: &ActiveUi, shared: &SharedEngine, force: bool) {
    let snap = build_snapshot(shared);
    if let Ok(json) = serde_json::to_string(&snap) {
        let mut last = ui.last_snapshot.borrow_mut();
        if !force && *last == json {
            return;
        }
        let js = format!("window.__monolithReceive && window.__monolithReceive({});", json);
        let _ = ui.webview.evaluate_script(&js);
        *last = json;
    }
}

fn close_ui(active_ui: &mut Option<ActiveUi>) {
    UI_OPEN.store(false, Ordering::Relaxed);
    *active_ui = None;
    qos::trim_working_set();
}

fn collect_media_paths_recursive(path: &Path, out: &mut Vec<PathBuf>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    if path.is_file() {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if is_supported_media_ext(ext) {
            out.push(path.to_path_buf());
        }
        return;
    }
    if path.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                if out.len() >= limit {
                    break;
                }
                collect_media_paths_recursive(&entry.path(), out, limit);
            }
        }
    }
}

fn handle_ipc_command(raw: &str, shared: &SharedEngine, proxy: &EventLoopProxy<UserEvent>) {
    let Ok(cmd) = serde_json::from_str::<IpcPayload>(raw) else {
        return;
    };

    match cmd {
        IpcPayload::GetState => {
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::ImportLocalFiles => {
            let shared_clone = Arc::clone(shared);
            let proxy_clone = proxy.clone();
            std::thread::spawn(move || {
                let files: Option<Vec<PathBuf>> = rfd::FileDialog::new()
                    .add_filter(
                        "Wallpapers (Video / GIF / Image)",
                        &[
                            "mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv", "gif", "png",
                            "jpg", "jpeg", "webp", "bmp",
                        ],
                    )
                    .pick_files();
                if let Some(paths) = files {
                    let count = paths.len();
                    for p in paths {
                        let _ = add_video_to_library(&shared_clone, p, None, "local", None);
                    }
                    let (lock, _) = &*shared_clone;
                    let mut st = lock.lock().unwrap();
                    st.last_notice = format!("Imported {} wallpaper file(s)", count);
                }
                let _ = proxy_clone.send_event(UserEvent::PushSnapshot);
            });
        }
        IpcPayload::AssignWallpaper {
            monitor_id,
            wallpaper_id,
        } => {
            {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                let mids: Vec<String> = if monitor_id == "__ALL__" {
                    st.monitors.iter().map(|m| m.id.clone()).collect()
                } else {
                    vec![monitor_id.clone()]
                };
                for mid in mids {
                    let e = st.config.monitors.entry(mid).or_default();
                    e.playlist_id = None;
                }
            }
            assign_and_sync_wallpaper(shared, &monitor_id, wallpaper_id);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::AssignPlaylist {
            monitor_id,
            playlist_id,
        } => {
            let first_wp = {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                let target_ids: Vec<String> = if monitor_id == "__ALL__" {
                    st.monitors.iter().map(|m| m.id.clone()).collect()
                } else {
                    vec![monitor_id.clone()]
                };
                let first = playlist_id.as_ref().and_then(|pid| {
                    st.library
                        .playlists
                        .iter()
                        .find(|p| &p.id == pid)
                        .and_then(|p| p.items.first().cloned())
                });
                let now = std::time::Instant::now();
                for mid in target_ids {
                    let entry = st.config.monitors.entry(mid.clone()).or_default();
                    entry.playlist_id = playlist_id.clone();
                    st.playlist_last_switch.insert(mid.clone(), now);
                    st.playlist_indices.insert(mid, 0);
                }
                save_config(&st.paths.config_file, &st.config);
                first
            };
            if let Some(wid) = first_wp {
                assign_and_sync_wallpaper(shared, &monitor_id, Some(wid));
            } else {
                wake_engine(shared);
            }
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::UpdateMonitor {
            monitor_id,
            muted,
            volume,
            paused_manual,
            scale_mode,
            playback_speed,
            brightness,
            contrast,
            saturation,
            hue,
            sharpness,
            rotation,
        } => {
            {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                let entry = st.config.monitors.entry(monitor_id).or_default();
                if let Some(m) = muted {
                    entry.muted = m;
                }
                if let Some(v) = volume {
                    entry.volume = v.min(100);
                }
                if let Some(p) = paused_manual {
                    entry.paused_manual = p;
                }
                if let Some(s) = scale_mode {
                    entry.scale_mode = s;
                }
                if let Some(sp) = playback_speed {
                    entry.playback_speed = sp.clamp(0.1, 4.0);
                }
                if let Some(b) = brightness {
                    entry.brightness = b.clamp(-100, 100);
                }
                if let Some(c) = contrast {
                    entry.contrast = c.clamp(-100, 100);
                }
                if let Some(sa) = saturation {
                    entry.saturation = sa.clamp(-100, 100);
                }
                if let Some(h) = hue {
                    entry.hue = h.clamp(-100, 100);
                }
                if let Some(sh) = sharpness {
                    entry.sharpness = sh.clamp(0, 100);
                }
                if let Some(rot) = rotation {
                    entry.rotation = match rot {
                        90 | 180 | 270 => rot,
                        _ => 0,
                    };
                }
                save_config(&st.paths.config_file, &st.config);
            }
            wake_engine(shared);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::ResetMonitorVisuals { monitor_id } => {
            {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                let entry = st.config.monitors.entry(monitor_id).or_default();
                entry.playback_speed = 1.0;
                entry.brightness = 0;
                entry.contrast = 0;
                entry.saturation = 0;
                entry.hue = 0;
                entry.sharpness = 0;
                entry.rotation = 0;
                save_config(&st.paths.config_file, &st.config);
                st.last_notice = "Reset visual & speed settings".to_string();
            }
            wake_engine(shared);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::UpdateSettings {
            theme,
            accent,
            layout_mode,
            pause_on_fullscreen,
            pause_on_maximized,
            pause_on_covered,
            pause_on_lock_or_display_off,
            pause_on_battery,
            pause_on_battery_saver,
            reduce_motion_on_battery,
            pause_apps,
            aggressive_low_ram,
            low_memory_guard,
            hw_decode,
            fps_cap,
            sync_desktop,
            sync_lockscreen,
            sync_frame_seconds,
            restore_wallpaper_on_quit,
            global_muted,
            global_paused,
            auto_mute_fullscreen,
            auto_mute_other_audio,
            global_hotkeys,
            auto_switch_mode,
            auto_switch_day_id,
            auto_switch_night_id,
            auto_switch_day_hour,
            auto_switch_night_hour,
            start_with_windows,
            start_minimized,
            keyboard_sync,
        } => {
            {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                if let Some(v) = theme {
                    st.config.theme = v;
                }
                if let Some(v) = accent {
                    st.config.accent = v;
                    let mons = st.monitors.clone();
                    let cfg_c = st.config.clone();
                    let lib_c = st.library.items.clone();
                    let mut cache = std::mem::take(&mut st.accent_cache);
                    st.resolved_accent_hex =
                        crate::engine::compute_resolved_accent(&cfg_c, &mons, &lib_c, &mut cache);
                    st.accent_cache = cache;
                }
                if let Some(v) = layout_mode {
                    st.config.layout_mode = v;
                }
                if let Some(v) = pause_on_fullscreen {
                    st.config.pause_on_fullscreen = v;
                }
                if let Some(v) = pause_on_maximized {
                    st.config.pause_on_maximized = v;
                }
                if let Some(v) = pause_on_covered {
                    st.config.pause_on_covered = v;
                }
                if let Some(v) = pause_on_lock_or_display_off {
                    st.config.pause_on_lock_or_display_off = v;
                }
                if let Some(v) = pause_on_battery {
                    st.config.pause_on_battery = v;
                }
                if let Some(v) = pause_on_battery_saver {
                    st.config.pause_on_battery_saver = v;
                }
                if let Some(v) = reduce_motion_on_battery {
                    st.config.reduce_motion_on_battery = v;
                }
                if let Some(v) = pause_apps {
                    let clean: Vec<String> = v
                        .into_iter()
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .take(32)
                        .collect();
                    st.config.pause_apps = clean;
                }
                if let Some(v) = aggressive_low_ram {
                    st.config.aggressive_low_ram = v;
                }
                if let Some(v) = low_memory_guard {
                    st.config.low_memory_guard = v;
                }
                if let Some(v) = hw_decode {
                    st.config.hw_decode = v;
                }
                if let Some(v) = fps_cap {
                    st.config.fps_cap = v;
                }
                if let Some(v) = sync_desktop {
                    st.config.sync_desktop = v;
                }
                if let Some(v) = sync_lockscreen {
                    st.config.sync_lockscreen = v;
                }
                if let Some(v) = sync_frame_seconds {
                    st.config.sync_frame_seconds = v.max(0.0);
                }
                if let Some(v) = restore_wallpaper_on_quit {
                    st.config.restore_wallpaper_on_quit = v;
                }
                if let Some(v) = global_muted {
                    st.config.global_muted = v;
                }
                if let Some(v) = global_paused {
                    st.config.global_paused = v;
                }
                if let Some(v) = auto_mute_fullscreen {
                    st.config.auto_mute_fullscreen = v;
                }
                if let Some(v) = auto_mute_other_audio {
                    st.config.auto_mute_other_audio = v;
                }
                if let Some(v) = global_hotkeys {
                    st.config.global_hotkeys = v;
                    let ok = apply_hotkeys(WAKE_HWND.load(Ordering::Relaxed), v);
                    st.last_notice = if v && !ok {
                        "Some global hotkeys are in use by another app".to_string()
                    } else if v {
                        "Global hotkeys enabled (Ctrl+Alt+P/M/Left/Right)".to_string()
                    } else {
                        "Global hotkeys disabled".to_string()
                    };
                }
                if let Some(v) = auto_switch_mode {
                    st.config.auto_switch_mode = v;
                    st.last_auto_switch_slot.clear();
                }
                if let Some(v) = auto_switch_day_id {
                    st.config.auto_switch_day_id = v;
                    st.last_auto_switch_slot.clear();
                }
                if let Some(v) = auto_switch_night_id {
                    st.config.auto_switch_night_id = v;
                    st.last_auto_switch_slot.clear();
                }
                if let Some(v) = auto_switch_day_hour {
                    st.config.auto_switch_day_hour = v.min(23);
                    st.last_auto_switch_slot.clear();
                }
                if let Some(v) = auto_switch_night_hour {
                    st.config.auto_switch_night_hour = v.min(23);
                    st.last_auto_switch_slot.clear();
                }
                if let Some(v) = start_minimized {
                    st.config.start_minimized = v;
                    if st.config.start_with_windows {
                        let _ = apply_autostart_setting(true, v);
                    }
                }
                if let Some(v) = start_with_windows {
                    match apply_autostart_setting(v, st.config.start_minimized) {
                        Ok(_) => {
                            st.config.start_with_windows = v;
                            st.last_notice = if v {
                                "Enabled launch at Windows sign-in".to_string()
                            } else {
                                "Disabled launch at Windows sign-in".to_string()
                            };
                        }
                        Err(e) => {
                            st.last_notice = format!("Auto-start error: {e}");
                        }
                    }
                }
                if let Some(v) = keyboard_sync {
                    st.config.keyboard_sync = v;
                    st.keyboard_last_apply = None;
                    if !v {
                        st.keyboard_status = if st.keyboard_available {
                            "OFF".to_string()
                        } else {
                            "NO ASUS RGB KEYBOARD DETECTED".to_string()
                        };
                    } else if !st.keyboard_available {
                        st.keyboard_status = "NO ASUS RGB KEYBOARD DETECTED".to_string();
                        st.last_notice =
                            "No ASUS keyboard controller found on this machine".to_string();
                    } else {
                        st.keyboard_status = "LINKING…".to_string();
                    }
                }
                save_config(&st.paths.config_file, &st.config);
            }
            wake_engine(shared);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::ToggleFavorite { id } => {
            {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                if let Some(item) = st.library.items.iter_mut().find(|w| w.id == id) {
                    item.favorite = !item.favorite;
                }
                save_library(&st.paths.library_file, &st.library);
            }
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::TogglePin { id } => {
            {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                if let Some(item) = st.library.items.iter_mut().find(|w| w.id == id) {
                    item.pinned = !item.pinned;
                }
                save_library(&st.paths.library_file, &st.library);
            }
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::SavePlaylist {
            id,
            name,
            items,
            interval_secs,
            shuffle,
        } => {
            {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                let clean_name = if name.trim().is_empty() {
                    "Untitled playlist".to_string()
                } else {
                    name.trim().to_string()
                };
                if let Some(pid) = id {
                    if let Some(existing) = st.library.playlists.iter_mut().find(|p| p.id == pid) {
                        existing.name = clean_name;
                        existing.items = items;
                        existing.interval_secs = interval_secs;
                        existing.shuffle = shuffle;
                    }
                } else {
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    let new_id = format!("pl_{}_{}", ts, st.library.playlists.len());
                    st.library.playlists.push(Playlist {
                        id: new_id,
                        name: clean_name,
                        items,
                        interval_secs,
                        shuffle,
                    });
                }
                save_library(&st.paths.library_file, &st.library);
                st.last_notice = "Saved playlist".to_string();
            }
            wake_engine(shared);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::DeletePlaylist { id } => {
            {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                st.library.playlists.retain(|p| p.id != id);
                for assign in st.config.monitors.values_mut() {
                    if assign.playlist_id.as_deref() == Some(&id) {
                        assign.playlist_id = None;
                    }
                }
                save_library(&st.paths.library_file, &st.library);
                save_config(&st.paths.config_file, &st.config);
                st.last_notice = "Deleted playlist".to_string();
            }
            wake_engine(shared);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::NextWallpaper => {
            let _ = proxy.send_event(UserEvent::NextWallpaper);
        }
        IpcPayload::PrevWallpaper => {
            let _ = proxy.send_event(UserEvent::PrevWallpaper);
        }
        IpcPayload::SyncFramesNow => {
            force_sync_all_frames(shared);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::DownloadUrl { url, title } => {
            trigger_url_download(shared, url, title);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::DismissDownload => {
            {
                let (lock, _) = &**shared;
                let st = lock.lock().unwrap();
                let mut dl = st.download.lock().unwrap();
                if !dl.active {
                    *dl = crate::downloader::DownloadStatus::default();
                }
            }
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::DeleteWallpaper { id, delete_file } => {
            {
                let (lock, _) = &**shared;
                let mut st = lock.lock().unwrap();
                let mut removed_path: Option<String> = None;
                let mut removed_thumb: Option<String> = None;
                let mut removed_frame: Option<String> = None;
                st.library.items.retain(|item| {
                    if item.id == id {
                        removed_path = Some(item.path.clone());
                        removed_thumb = item.thumb_path.clone();
                        removed_frame = item.frame_path.clone();
                        false
                    } else {
                        true
                    }
                });
                for assign in st.config.monitors.values_mut() {
                    if assign.wallpaper_id.as_deref() == Some(&id) {
                        assign.wallpaper_id = None;
                    }
                }
                save_library(&st.paths.library_file, &st.library);
                save_config(&st.paths.config_file, &st.config);
                st.accent_cache.remove(&id);

                if let Some(tp) = removed_thumb {
                    let _ = fs::remove_file(tp);
                }
                if let Some(fp) = removed_frame {
                    let _ = fs::remove_file(fp);
                }
                if delete_file {
                    if let Some(vp) = removed_path {
                        if Path::new(&vp).starts_with(&st.paths.wallpapers) {
                            let _ = fs::remove_file(vp);
                        }
                    }
                }
                st.last_notice = "Removed wallpaper from library".to_string();
            }
            wake_engine(shared);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::OpenDataFolder => {
            let root = {
                let (lock, _) = &**shared;
                let st = lock.lock().unwrap();
                st.paths.root.clone()
            };
            let _ = std::process::Command::new("explorer.exe").arg(root).spawn();
        }
        IpcPayload::RevealWallpaper { id } => {
            let path = {
                let (lock, _) = &**shared;
                let st = lock.lock().unwrap();
                st.library.items.iter().find(|w| w.id == id).map(|w| w.path.clone())
            };
            if let Some(p) = path.filter(|p| Path::new(p).exists()) {
                // explorer needs the quotes inside the /select, argument itself
                let _ = std::process::Command::new("explorer.exe")
                    .raw_arg(format!("/select,\"{}\"", p))
                    .spawn();
            }
        }
        IpcPayload::ImportDroppedPaths { paths } => {
            let shared_clone = Arc::clone(shared);
            let proxy_clone = proxy.clone();
            std::thread::spawn(move || {
                let mut candidates = Vec::new();
                for raw_path in paths {
                    collect_media_paths_recursive(Path::new(&raw_path), &mut candidates, 64);
                }
                let mut count = 0usize;
                for p in candidates {
                    if add_video_to_library(&shared_clone, p, None, "local", None).is_ok() {
                        count += 1;
                    }
                }
                if count > 0 {
                    let (lock, _) = &*shared_clone;
                    let mut st = lock.lock().unwrap();
                    st.last_notice = format!("Imported {} dropped wallpaper(s)", count);
                }
                let _ = proxy_clone.send_event(UserEvent::PushSnapshot);
            });
        }
        IpcPayload::HideToTray => {
            let _ = proxy.send_event(UserEvent::HideWindow);
        }
        IpcPayload::QuitApp => {
            let _ = proxy.send_event(UserEvent::QuitApp);
        }
    }
}

fn try_build_tray(proxy: &EventLoopProxy<UserEvent>) -> Option<tray_icon::TrayIcon> {
    let tray_menu = Menu::new();
    let item_open = MenuItem::new("Open Control Panel", true, None);
    let item_pause = MenuItem::new("Pause / Resume All", true, None);
    let item_mute = MenuItem::new("Mute / Unmute Audio", true, None);
    let item_next = MenuItem::new("Next Wallpaper", true, None);
    let item_prev = MenuItem::new("Previous Wallpaper", true, None);
    let item_sync = MenuItem::new("Sync Desktop & Lock Screen", true, None);
    let item_quit = MenuItem::new("Quit WALLE", true, None);

    let _ = tray_menu.append_items(&[
        &item_open,
        &PredefinedMenuItem::separator(),
        &item_pause,
        &item_mute,
        &item_next,
        &item_prev,
        &item_sync,
        &PredefinedMenuItem::separator(),
        &item_quit,
    ]);

    let open_id = item_open.id().clone();
    let pause_id = item_pause.id().clone();
    let mute_id = item_mute.id().clone();
    let next_id = item_next.id().clone();
    let prev_id = item_prev.id().clone();
    let sync_id = item_sync.id().clone();
    let quit_id = item_quit.id().clone();

    let tray_icon_img = TrayIconImg::from_resource(1, Some((32, 32)))
        .or_else(|_| TrayIconImg::from_rgba(WALLE_ICON_RGBA.to_vec(), 64, 64))
        .ok()?;
    let tray = TrayIconBuilder::new()
        .with_id("walle-tray")
        .with_menu(Box::new(tray_menu))
        .with_tooltip("WALLE // Live Wallpaper Engine")
        .with_icon(tray_icon_img)
        .build()
        .ok()?;

    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        if ev.id == open_id {
            let _ = menu_proxy.send_event(UserEvent::OpenWindow);
        } else if ev.id == pause_id {
            let _ = menu_proxy.send_event(UserEvent::TogglePauseAll);
        } else if ev.id == mute_id {
            let _ = menu_proxy.send_event(UserEvent::ToggleMuteAll);
        } else if ev.id == next_id {
            let _ = menu_proxy.send_event(UserEvent::NextWallpaper);
        } else if ev.id == prev_id {
            let _ = menu_proxy.send_event(UserEvent::PrevWallpaper);
        } else if ev.id == sync_id {
            let _ = menu_proxy.send_event(UserEvent::SyncFrames);
        } else if ev.id == quit_id {
            let _ = menu_proxy.send_event(UserEvent::QuitApp);
        }
    }));

    let tray_click_proxy = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = ev
        {
            let _ = tray_click_proxy.send_event(UserEvent::OpenWindow);
        }
    }));

    TRAY_READY.store(true, Ordering::Relaxed);
    Some(tray)
}

fn main() {
    let Some(_single_instance_guard) = try_acquire_single_instance_or_wake() else {
        return;
    };

    let start_minimized_arg = std::env::args().any(|a| a == "--minimized");
    let shared = create_shared_engine();
    {
        // Re-write the Run key so it always points at the current exe location
        let (lock, _) = &*shared;
        let st = lock.lock().unwrap();
        if st.config.start_with_windows {
            let _ = engine::apply_autostart_setting(true, st.config.start_minimized);
        }
    }
    let mut daemon_handle = Some(spawn_daemon_loop(Arc::clone(&shared)));

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let wake_proxy = proxy.clone();
    let wake_hwnd = create_wake_message_window(move |sig| match sig {
        WakeSignal::OpenUi => {
            let _ = wake_proxy.send_event(UserEvent::OpenWindow);
        }
        WakeSignal::Hotkey(HotkeyAction::PauseResume) => {
            let _ = wake_proxy.send_event(UserEvent::TogglePauseAll);
        }
        WakeSignal::Hotkey(HotkeyAction::MuteToggle) => {
            let _ = wake_proxy.send_event(UserEvent::ToggleMuteAll);
        }
        WakeSignal::Hotkey(HotkeyAction::NextWallpaper) => {
            let _ = wake_proxy.send_event(UserEvent::NextWallpaper);
        }
        WakeSignal::Hotkey(HotkeyAction::PrevWallpaper) => {
            let _ = wake_proxy.send_event(UserEvent::PrevWallpaper);
        }
        WakeSignal::SystemChange => {
            let _ = wake_proxy.send_event(UserEvent::SystemChange);
        }
    });
    WAKE_HWND.store(wake_hwnd, Ordering::Relaxed);
    {
        let (lock, _) = &*shared;
        let hk_enabled = lock.lock().unwrap().config.global_hotkeys;
        let _ = apply_hotkeys(wake_hwnd, hk_enabled);
    }

    let mut tray_handle: Option<tray_icon::TrayIcon> = None;

    // Periodic UI telemetry refresh thread (only pushes when UI window is open)
    let ui_poll_proxy = proxy.clone();
    let ui_poll_shared = Arc::clone(&shared);
    std::thread::spawn(move || {
        let mut ticks = 0u32;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(900));
            {
                let (lock, _) = &*ui_poll_shared;
                if lock.lock().unwrap().shutting_down {
                    break;
                }
            }
            ticks = ticks.wrapping_add(1);
            if ticks % 3 == 0 && !TRAY_READY.load(Ordering::Relaxed) {
                let _ = ui_poll_proxy.send_event(UserEvent::RetryTray);
            }
            if UI_OPEN.load(Ordering::Relaxed) {
                let _ = ui_poll_proxy.send_event(UserEvent::PushSnapshot);
            }
        }
    });

    // Only start hidden when launched via --minimized (e.g. sign-in autostart);
    // manual launches from Start Menu or Desktop always open the control panel.
    let start_hidden = start_minimized_arg;

    let mut active_ui: Option<ActiveUi> = if start_hidden {
        None
    } else {
        create_ui_window(&event_loop, proxy.clone(), Arc::clone(&shared))
    };

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                if tray_handle.is_none() {
                    tray_handle = try_build_tray(&proxy);
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // Destroy window & WebView to reclaim all WebView2 RAM when hidden to tray
                close_ui(&mut active_ui);
            }
            Event::UserEvent(ue) => match ue {
                UserEvent::OpenWindow => {
                    if let Some(ref ui) = active_ui {
                        ui.window.set_minimized(false);
                        ui.window.set_focus();
                        push_snapshot_to_webview(ui, &shared, true);
                    } else {
                        active_ui = create_ui_window(target, proxy.clone(), Arc::clone(&shared));
                    }
                }
                UserEvent::HideWindow => {
                    close_ui(&mut active_ui);
                }
                UserEvent::PushSnapshot => {
                    if let Some(ref ui) = active_ui {
                        push_snapshot_to_webview(ui, &shared, false);
                    }
                }
                UserEvent::TogglePauseAll => {
                    {
                        let (lock, _) = &*shared;
                        let mut st = lock.lock().unwrap();
                        st.config.global_paused = !st.config.global_paused;
                        save_config(&st.paths.config_file, &st.config);
                    }
                    wake_engine(&shared);
                    if let Some(ref ui) = active_ui {
                        push_snapshot_to_webview(ui, &shared, false);
                    }
                }
                UserEvent::ToggleMuteAll => {
                    {
                        let (lock, _) = &*shared;
                        let mut st = lock.lock().unwrap();
                        st.config.global_muted = !st.config.global_muted;
                        save_config(&st.paths.config_file, &st.config);
                    }
                    wake_engine(&shared);
                    if let Some(ref ui) = active_ui {
                        push_snapshot_to_webview(ui, &shared, false);
                    }
                }
                UserEvent::NextWallpaper => {
                    advance_active_wallpaper(&shared, 1);
                    if let Some(ref ui) = active_ui {
                        push_snapshot_to_webview(ui, &shared, false);
                    }
                }
                UserEvent::PrevWallpaper => {
                    advance_active_wallpaper(&shared, -1);
                    if let Some(ref ui) = active_ui {
                        push_snapshot_to_webview(ui, &shared, false);
                    }
                }
                UserEvent::SystemChange => {
                    wake_engine(&shared);
                    if let Some(ref ui) = active_ui {
                        push_snapshot_to_webview(ui, &shared, false);
                    }
                }
                UserEvent::SyncFrames => {
                    force_sync_all_frames(&shared);
                    if let Some(ref ui) = active_ui {
                        push_snapshot_to_webview(ui, &shared, false);
                    }
                }
                UserEvent::RetryTray => {
                    if tray_handle.is_none() {
                        tray_handle = try_build_tray(&proxy);
                    }
                }
                UserEvent::IpcCommand(raw) => {
                    handle_ipc_command(&raw, &shared, &proxy);
                }
                UserEvent::QuitApp => {
                    let _ = apply_hotkeys(WAKE_HWND.load(Ordering::Relaxed), false);
                    tray_handle = None;
                    close_ui(&mut active_ui);
                    {
                        let (lock, _) = &*shared;
                        let mut st = lock.lock().unwrap();
                        st.shutting_down = true;
                    }
                    wake_engine(&shared);
                    // Wait for the daemon to stop every mpv child so none are orphaned
                    if let Some(h) = daemon_handle.take() {
                        let _ = h.join();
                    }
                    *control_flow = ControlFlow::Exit;
                }
            },
            _ => {}
        }
    });
}

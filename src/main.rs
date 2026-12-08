#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod downloader;
mod engine;
mod keyboard;
mod player;
mod win32_wallpaper;

use config::{save_config, save_library};
use engine::{
    add_video_to_library, apply_autostart_setting, assign_and_sync_wallpaper, build_snapshot,
    create_shared_engine, force_sync_all_frames, spawn_daemon_loop, trigger_url_download,
    wake_engine, SharedEngine,
};
use serde::Deserialize;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use win32_wallpaper::{create_wake_message_window, try_acquire_single_instance_or_wake};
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
    UpdateMonitor {
        monitor_id: String,
        muted: Option<bool>,
        volume: Option<u8>,
        paused_manual: Option<bool>,
        scale_mode: Option<String>,
    },
    UpdateSettings {
        theme: Option<String>,
        accent: Option<String>,
        pause_on_fullscreen: Option<bool>,
        pause_on_maximized: Option<bool>,
        pause_on_battery: Option<bool>,
        pause_on_battery_saver: Option<bool>,
        aggressive_low_ram: Option<bool>,
        hw_decode: Option<bool>,
        fps_cap: Option<u32>,
        sync_desktop: Option<bool>,
        sync_lockscreen: Option<bool>,
        sync_frame_seconds: Option<f64>,
        global_muted: Option<bool>,
        global_paused: Option<bool>,
        start_with_windows: Option<bool>,
        start_minimized: Option<bool>,
        keyboard_sync: Option<bool>,
    },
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
                        "Video Wallpapers",
                        &["mp4", "mkv", "webm", "mov", "avi", "m4v", "gif"],
                    )
                    .pick_files();
                if let Some(paths) = files {
                    let count = paths.len();
                    for p in paths {
                        let _ = add_video_to_library(&shared_clone, p, None, "local", None);
                    }
                    let (lock, _) = &*shared_clone;
                    let mut st = lock.lock().unwrap();
                    st.last_notice = format!("Imported {} video file(s)", count);
                }
                let _ = proxy_clone.send_event(UserEvent::PushSnapshot);
            });
        }
        IpcPayload::AssignWallpaper {
            monitor_id,
            wallpaper_id,
        } => {
            assign_and_sync_wallpaper(shared, &monitor_id, wallpaper_id);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::UpdateMonitor {
            monitor_id,
            muted,
            volume,
            paused_manual,
            scale_mode,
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
                save_config(&st.paths.config_file, &st.config);
            }
            wake_engine(shared);
            let _ = proxy.send_event(UserEvent::PushSnapshot);
        }
        IpcPayload::UpdateSettings {
            theme,
            accent,
            pause_on_fullscreen,
            pause_on_maximized,
            pause_on_battery,
            pause_on_battery_saver,
            aggressive_low_ram,
            hw_decode,
            fps_cap,
            sync_desktop,
            sync_lockscreen,
            sync_frame_seconds,
            global_muted,
            global_paused,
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
                if let Some(v) = pause_on_fullscreen {
                    st.config.pause_on_fullscreen = v;
                }
                if let Some(v) = pause_on_maximized {
                    st.config.pause_on_maximized = v;
                }
                if let Some(v) = pause_on_battery {
                    st.config.pause_on_battery = v;
                }
                if let Some(v) = pause_on_battery_saver {
                    st.config.pause_on_battery_saver = v;
                }
                if let Some(v) = aggressive_low_ram {
                    st.config.aggressive_low_ram = v;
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
                if let Some(v) = global_muted {
                    st.config.global_muted = v;
                }
                if let Some(v) = global_paused {
                    st.config.global_paused = v;
                }
                if let Some(v) = start_minimized {
                    st.config.start_minimized = v;
                    // The --minimized flag lives in the Run-key command line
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
                    // Force the daemon to re-apply on the next tick.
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
                let mut count = 0usize;
                for raw_path in paths {
                    let p = PathBuf::from(&raw_path);
                    let ext = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_lowercase())
                        .unwrap_or_default();
                    if matches!(
                        ext.as_str(),
                        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "gif"
                    ) && add_video_to_library(&shared_clone, p, None, "local", None).is_ok()
                    {
                        count += 1;
                    }
                }
                if count > 0 {
                    let (lock, _) = &*shared_clone;
                    let mut st = lock.lock().unwrap();
                    st.last_notice = format!("Imported {} dropped video file(s)", count);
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
    let item_sync = MenuItem::new("Sync Desktop & Lock Screen", true, None);
    let item_quit = MenuItem::new("Quit WALLE", true, None);

    let _ = tray_menu.append_items(&[
        &item_open,
        &PredefinedMenuItem::separator(),
        &item_pause,
        &item_mute,
        &item_sync,
        &PredefinedMenuItem::separator(),
        &item_quit,
    ]);

    let open_id = item_open.id().clone();
    let pause_id = item_pause.id().clone();
    let mute_id = item_mute.id().clone();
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
    let _wake_hwnd = create_wake_message_window(move || {
        let _ = wake_proxy.send_event(UserEvent::OpenWindow);
    });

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

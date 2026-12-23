use crate::audio_monitor::other_app_audio_active;
use crate::config::{
    infer_media_kind, load_config, load_library, save_config, save_library, AppConfig, AppPaths,
    LibraryStore, MonitorAssignment, Playlist, WallpaperEntry,
};
use crate::coverage::{inspect_desktop_occlusion, MonitorOcclusion};
use crate::downloader::{download_from_url, find_ytdlp_executable, DownloadStatus};
use crate::hotkeys::hotkeys_registered;
use crate::player::{
    extract_frame_with_mpv, find_mpv_executable, PlayParams, PlayerPool, PlayerRunState,
};
use crate::qos::{request_prewarm, trim_working_set, CpuSampler, QosMode, ResourceGate, ThreadQos};
use crate::win32_wallpaper::{
    current_process_working_set_mb, display_power_is_off, ensure_progman_static_layer_visible,
    enumerate_monitors, get_power_state, get_windows_system_accent_rgb, is_session_locked,
    local_hour_minute, restore_original_wallpapers, set_autostart_enabled,
    set_desktop_wallpaper_for_monitor, set_host_visible, set_lockscreen_image,
    spawn_window_event_watcher, system_uses_light_theme, update_restore_journal,
    virtual_screen_monitor_info, MonitorInfo, PowerState,
};
use image::imageops::FilterType;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorSnapshot {
    pub id: String,
    pub label: String,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    pub assignment: MonitorAssignment,
    pub state_code: String, // "PLAYING" | "PAUSED" | "UNLOADED" | "IDLE" | "ERROR"
    pub pause_reason: String,
    pub player_ram_mb: f64,
    pub coverage_pct: u8,
    pub blocking_app: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySnapshot {
    pub daemon_mb: f64,
    pub players_mb: f64,
    pub total_backend_mb: f64,
    pub daemon_cpu_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsStatus {
    pub mpv_found: bool,
    pub mpv_path: String,
    pub ytdlp_found: bool,
    pub ytdlp_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSnapshot {
    pub config: AppConfig,
    pub resolved_accent_hex: String,
    pub sync_state: String,
    pub sync_detail: String,
    pub monitors: Vec<MonitorSnapshot>,
    pub library: Vec<WallpaperEntry>,
    pub playlists: Vec<Playlist>,
    pub power: PowerState,
    pub memory: MemorySnapshot,
    pub download: DownloadStatus,
    pub tools: ToolsStatus,
    pub keyboard_available: bool,
    pub keyboard_status: String,
    pub auto_muted_other_audio: bool,
    pub auto_muted_fullscreen: bool,
    pub hotkeys_active: bool,
    pub memory_pressure_critical: bool,
    pub auto_switch_slot: String,
    pub last_notice: String,
}

pub struct EngineState {
    pub paths: AppPaths,
    pub config: AppConfig,
    pub library: LibraryStore,
    pub monitors: Vec<MonitorInfo>,
    pub monitor_snapshots: Vec<MonitorSnapshot>,
    pub power: PowerState,
    pub memory: MemorySnapshot,
    pub download: Arc<Mutex<DownloadStatus>>,
    pub last_notice: String,
    pub accent_cache: HashMap<String, String>,
    pub resolved_accent_hex: String,
    pub sync_state: String,
    pub sync_detail: String,
    pub needs_z_reassert: bool,
    pub mpv_exe: Option<PathBuf>,
    pub ytdlp_exe: Option<PathBuf>,
    pub keyboard_available: bool,
    pub keyboard_status: String,
    pub keyboard_applied_hex: String,
    pub keyboard_last_apply: Option<Instant>,
    pub auto_muted_other_audio: bool,
    pub auto_muted_fullscreen: bool,
    pub memory_pressure_critical: bool,
    pub auto_switch_slot: String,
    pub last_auto_switch_slot: String,
    pub playlist_last_switch: HashMap<String, Instant>,
    pub playlist_indices: HashMap<String, usize>,
    pub shutting_down: bool,
}

pub type SharedEngine = Arc<(Mutex<EngineState>, Condvar)>;

pub fn create_shared_engine() -> SharedEngine {
    let paths = AppPaths::resolve();
    let config = load_config(&paths.config_file);
    let library = load_library(&paths.library_file);
    let mpv_exe = find_mpv_executable(config.mpv_path.as_deref());
    let ytdlp_exe = find_ytdlp_executable(config.ytdlp_path.as_deref());
    let monitors = enumerate_monitors();
    let power = get_power_state();

    let mut accent_cache = HashMap::new();
    let resolved_accent_hex =
        compute_resolved_accent(&config, &monitors, &library.items, &mut accent_cache);

    let keyboard_available = crate::keyboard::probe();
    let keyboard_status = if keyboard_available {
        if config.keyboard_sync {
            "LINKING…".to_string()
        } else {
            "OFF".to_string()
        }
    } else {
        "NO ASUS RGB KEYBOARD DETECTED".to_string()
    };

    let state = EngineState {
        paths,
        config,
        library,
        monitors,
        monitor_snapshots: Vec::new(),
        power,
        memory: MemorySnapshot {
            daemon_mb: current_process_working_set_mb(),
            players_mb: 0.0,
            total_backend_mb: 0.0,
            daemon_cpu_pct: 0.0,
        },
        download: Arc::new(Mutex::new(DownloadStatus::default())),
        last_notice: String::from("WALLE active"),
        accent_cache,
        resolved_accent_hex,
        sync_state: String::from("idle"),
        sync_detail: String::new(),
        needs_z_reassert: false,
        mpv_exe,
        ytdlp_exe,
        keyboard_available,
        keyboard_status,
        keyboard_applied_hex: String::new(),
        keyboard_last_apply: None,
        auto_muted_other_audio: false,
        auto_muted_fullscreen: false,
        memory_pressure_critical: false,
        auto_switch_slot: String::from("off"),
        last_auto_switch_slot: String::new(),
        playlist_last_switch: HashMap::new(),
        playlist_indices: HashMap::new(),
        shutting_down: false,
    };

    Arc::new((Mutex::new(state), Condvar::new()))
}

fn extract_vibrant_accent_from_jpeg(path: &Path) -> Option<String> {
    let img = image::ImageReader::open(path).ok()?.decode().ok()?.to_rgb8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }

    let step_x = (w / 48).max(1);
    let step_y = (h / 48).max(1);
    let mut buckets = [(0.0f64, 0.0f64, 0.0f64, 0.0f64); 24];

    for y in (0..h).step_by(step_y as usize) {
        for x in (0..w).step_by(step_x as usize) {
            let p = img.get_pixel(x, y);
            let r = p[0] as f64 / 255.0;
            let g = p[1] as f64 / 255.0;
            let b = p[2] as f64 / 255.0;
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let delta = max - min;
            if delta < 0.08 || max < 0.14 || min > 0.88 {
                continue;
            }
            let sat = delta / max;
            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            // Favor rich mid-bright accents over muddy shadows
            let weight = sat * sat * (0.4 + lum.min(0.75));

            let mut hue = if (max - r).abs() < 1e-6 {
                ((g - b) / delta) % 6.0
            } else if (max - g).abs() < 1e-6 {
                (b - r) / delta + 2.0
            } else {
                (r - g) / delta + 4.0
            };
            if hue < 0.0 {
                hue += 6.0;
            }
            let bin = (((hue / 6.0) * 24.0).floor() as usize).min(23);
            buckets[bin].0 += r * weight;
            buckets[bin].1 += g * weight;
            buckets[bin].2 += b * weight;
            buckets[bin].3 += weight;
        }
    }

    let best = buckets
        .iter()
        .max_by(|a, b| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal))?;
    if best.3 <= 0.0 {
        return None;
    }
    let r = ((best.0 / best.3) * 255.0).round().clamp(0.0, 255.0) as u8;
    let g = ((best.1 / best.3) * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = ((best.2 / best.3) * 255.0).round().clamp(0.0, 255.0) as u8;
    Some(format!("#{:02x}{:02x}{:02x}", r, g, b))
}

pub fn compute_resolved_accent(
    cfg: &AppConfig,
    monitors: &[MonitorInfo],
    library: &[WallpaperEntry],
    cache: &mut HashMap<String, String>,
) -> String {
    match cfg.accent.as_str() {
        "cobalt" => "#2563eb".to_string(),
        "emerald" => "#059669".to_string(),
        "violet" => "#6d28d9".to_string(),
        "amber" => "#f59e0b".to_string(),
        "rose" => "#be123c".to_string(),
        "system" => {
            if let Some((r, g, b)) = get_windows_system_accent_rgb() {
                return format!("#{:02x}{:02x}{:02x}", r, g, b);
            }
            "#2563eb".to_string()
        }
        _ => {
            // "auto": active primary wallpaper dominant accent, falling back to Windows system accent
            let target_wp_id = monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| monitors.first())
                .and_then(|m| cfg.monitors.get(&m.id))
                .and_then(|a| a.wallpaper_id.as_ref())
                .or_else(|| {
                    monitors
                        .iter()
                        .filter_map(|m| cfg.monitors.get(&m.id)?.wallpaper_id.as_ref())
                        .next()
                });

            if let Some(wid) = target_wp_id {
                if let Some(cached) = cache.get(wid) {
                    return cached.clone();
                }
                if let Some(wp) = library.iter().find(|w| &w.id == wid) {
                    let img_path = wp.thumb_path.as_deref().or(wp.frame_path.as_deref());
                    if let Some(p) = img_path {
                        if let Some(hex) = extract_vibrant_accent_from_jpeg(Path::new(p)) {
                            cache.insert(wid.clone(), hex.clone());
                            return hex;
                        }
                    }
                }
            }

            if let Some((r, g, b)) = get_windows_system_accent_rgb() {
                return format!("#{:02x}{:02x}{:02x}", r, g, b);
            }
            "#2563eb".to_string()
        }
    }
}

pub fn wake_engine(shared: &SharedEngine) {
    let (_, cvar) = &**shared;
    cvar.notify_all();
}

fn evaluate_auto_switch(cfg: &AppConfig) -> (String, Option<String>) {
    match cfg.auto_switch_mode.as_str() {
        "theme" => {
            if system_uses_light_theme() {
                ("light".to_string(), cfg.auto_switch_day_id.clone())
            } else {
                ("dark".to_string(), cfg.auto_switch_night_id.clone())
            }
        }
        "schedule" => {
            let (hour, _) = local_hour_minute();
            let day_h = cfg.auto_switch_day_hour.min(23);
            let night_h = cfg.auto_switch_night_hour.min(23);
            let is_day = if day_h == night_h {
                true
            } else if day_h < night_h {
                hour >= day_h && hour < night_h
            } else {
                hour >= day_h || hour < night_h
            };
            if is_day {
                ("day".to_string(), cfg.auto_switch_day_id.clone())
            } else {
                ("night".to_string(), cfg.auto_switch_night_id.clone())
            }
        }
        _ => ("off".to_string(), None),
    }
}

fn resolve_pause_decision(
    has_wp: bool,
    cfg: &AppConfig,
    assign: &MonitorAssignment,
    power: &PowerState,
    occ: Option<&MonitorOcclusion>,
    fg_app: Option<&str>,
    low_mem: bool,
    display_off: bool,
    locked: bool,
) -> (bool, bool, String, Option<String>) {
    if !has_wp {
        return (true, true, "NO WALLPAPER ASSIGNED".to_string(), None);
    }
    if low_mem {
        return (true, true, "PAUSED · LOW SYSTEM MEMORY".to_string(), None);
    }
    if cfg.pause_on_lock_or_display_off && display_off {
        return (true, true, "PAUSED · DISPLAY OFF".to_string(), None);
    }
    if cfg.pause_on_lock_or_display_off && locked {
        return (true, true, "PAUSED · SESSION LOCKED".to_string(), None);
    }
    if cfg.global_paused {
        return (true, true, "PAUSED · GLOBAL HOLD".to_string(), None);
    }
    if assign.paused_manual {
        return (true, true, "PAUSED · MANUAL".to_string(), None);
    }
    if cfg.pause_on_battery_saver && power.battery_saver {
        return (true, true, "PAUSED · BATTERY SAVER".to_string(), None);
    }
    if cfg.pause_on_battery && power.on_battery {
        return (true, true, "PAUSED · ON BATTERY".to_string(), None);
    }
    if let Some(fg) = fg_app {
        if cfg
            .pause_apps
            .iter()
            .any(|rule| !rule.trim().is_empty() && rule.trim().eq_ignore_ascii_case(fg))
        {
            return (
                true,
                false,
                format!("PAUSED · APP RULE [{}]", fg),
                Some(fg.to_string()),
            );
        }
    }
    if cfg.pause_on_fullscreen && occ.is_some_and(|o| o.has_fullscreen) {
        let app = occ.and_then(|o| o.blocking_app.clone());
        let label = match &app {
            Some(a) => format!("PAUSED · FULLSCREEN [{}]", a),
            None => "PAUSED · FULLSCREEN".to_string(),
        };
        return (true, false, label, app);
    }
    if cfg.pause_on_maximized && occ.is_some_and(|o| o.has_maximized) {
        let app = occ.and_then(|o| o.blocking_app.clone());
        let label = match &app {
            Some(a) => format!("PAUSED · MAXIMIZED [{}]", a),
            None => "PAUSED · MAXIMIZED".to_string(),
        };
        return (true, false, label, app);
    }
    if cfg.pause_on_covered && occ.is_some_and(|o| o.is_covered) {
        let pct = occ.map(|o| o.coverage_pct).unwrap_or(100);
        let app = occ.and_then(|o| o.blocking_app.clone());
        let label = match &app {
            Some(a) => format!("PAUSED · COVERED {}% [{}]", pct, a),
            None => format!("PAUSED · COVERED {}%", pct),
        };
        return (true, false, label, app);
    }
    (false, false, "RUNNING".to_string(), None)
}

fn is_neutral_visuals(a: &MonitorAssignment) -> bool {
    (a.playback_speed - 1.0).abs() < 0.01
        && a.brightness == 0
        && a.contrast == 0
        && a.saturation == 0
        && a.hue == 0
        && a.sharpness == 0
        && a.rotation == 0
}

pub fn spawn_daemon_loop(shared: SharedEngine) -> std::thread::JoinHandle<()> {
    let hook_shared = Arc::clone(&shared);
    spawn_window_event_watcher(move || {
        wake_engine(&hook_shared);
    });

    std::thread::spawn(move || {
        ensure_progman_static_layer_visible();
        let mut pool = PlayerPool::new();
        let mut thread_qos = ThreadQos::new();
        let mut resource_gate = ResourceGate::new();
        let mut cpu_sampler = CpuSampler::new();
        let mut last_audio_check = Instant::now() - Duration::from_secs(5);
        let mut cached_other_audio = false;
        let mut was_all_unloaded = false;
        let mut last_static_desktop: HashMap<String, String> = HashMap::new();
        let (lock, cvar) = &*shared;

        loop {
            let fresh_monitors = enumerate_monitors();
            let fresh_power = get_power_state();
            let display_off = display_power_is_off();
            let locked = is_session_locked();

            let (cfg, lib_items, playlists, mpv_opt, monitors, power) = {
                let mut st = lock.lock().unwrap();
                if st.shutting_down {
                    let restore = st.config.restore_wallpaper_on_quit;
                    let journal = st.paths.restore_journal_file.clone();
                    drop(st);
                    pool.shutdown_all();
                    if restore {
                        restore_original_wallpapers(&journal, &fresh_monitors);
                    }
                    ensure_progman_static_layer_visible();
                    break;
                }
                st.monitors = fresh_monitors.clone();
                st.power = fresh_power.clone();
                (
                    st.config.clone(),
                    st.library.items.clone(),
                    st.library.playlists.clone(),
                    st.mpv_exe.clone(),
                    fresh_monitors,
                    fresh_power,
                )
            };

            let low_mem_blocked = if cfg.low_memory_guard {
                resource_gate.poll_blocked()
            } else {
                false
            };

            // Evaluate Smart Auto-Switch (Light/Dark theme or Day/Night schedule)
            let (switch_slot, switch_wp_id) = evaluate_auto_switch(&cfg);
            let mut auto_switch_assign: Option<String> = None;
            {
                let mut st = lock.lock().unwrap();
                st.auto_switch_slot = switch_slot.clone();
                if switch_slot != "off" && st.last_auto_switch_slot != switch_slot {
                    st.last_auto_switch_slot = switch_slot.clone();
                    if let Some(ref wid) = switch_wp_id {
                        if lib_items.iter().any(|w| &w.id == wid) {
                            auto_switch_assign = Some(wid.clone());
                        }
                    }
                } else if switch_slot == "off" {
                    st.last_auto_switch_slot.clear();
                }
            }
            if let Some(wid) = auto_switch_assign {
                assign_and_sync_wallpaper(&shared, "__ALL__", Some(wid));
            }

            let need_occlusion = cfg.pause_on_fullscreen
                || cfg.pause_on_maximized
                || cfg.pause_on_covered
                || !cfg.pause_apps.is_empty()
                || cfg.auto_mute_fullscreen;
            let occ_report = if need_occlusion {
                inspect_desktop_occlusion(&monitors, 85)
            } else {
                Default::default()
            };

            let any_fullscreen_global = occ_report.per_monitor.values().any(|o| o.has_fullscreen);
            let effective_locked = cfg.pause_on_lock_or_display_off && locked;
            let effective_disp_off = cfg.pause_on_lock_or_display_off && display_off;

            // Only poll WASAPI audio sessions when auto-mute is enabled and some display has sound unmuted
            let primary_mon_id = monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| monitors.first())
                .map(|m| m.id.clone())
                .unwrap_or_default();

            let any_wants_sound = !cfg.global_muted
                && monitors.iter().any(|m| {
                    let a = if cfg.layout_mode == "duplicate" || cfg.layout_mode == "span" {
                        cfg.monitors.get(&primary_mon_id)
                    } else {
                        cfg.monitors.get(&m.id)
                    };
                    a.is_some_and(|x| !x.muted && x.volume > 0 && x.wallpaper_id.is_some())
                });

            if cfg.auto_mute_other_audio && any_wants_sound {
                if last_audio_check.elapsed() >= Duration::from_millis(500) {
                    last_audio_check = Instant::now();
                    let active_pids = pool.active_pids();
                    cached_other_audio = other_app_audio_active(&active_pids);
                }
            } else {
                cached_other_audio = false;
            }

            let is_span = cfg.layout_mode == "span" && monitors.len() > 1;
            let is_dup = cfg.layout_mode == "duplicate";

            let worker_monitors: Vec<MonitorInfo> = if is_span {
                virtual_screen_monitor_info(&monitors)
                    .into_iter()
                    .collect()
            } else {
                monitors.clone()
            };
            pool.sync_monitors(&worker_monitors);

            let mut snapshots = Vec::with_capacity(monitors.len());
            let mut playlist_advances: Vec<(String, String)> = Vec::new();
            let mut any_playing_now = false;
            let mut all_unloaded_or_idle = true;

            if is_span {
                let assign = cfg.monitors.get(&primary_mon_id).cloned().unwrap_or_default();
                let wp = assign
                    .wallpaper_id
                    .as_ref()
                    .and_then(|wid| lib_items.iter().find(|x| &x.id == wid));
                let primary_occ = occ_report.per_monitor.get(&primary_mon_id);
                let any_full = occ_report.per_monitor.values().any(|o| o.has_fullscreen);
                let mut combined_occ = primary_occ.cloned().unwrap_or_default();
                if any_full {
                    combined_occ.has_fullscreen = true;
                }
                let (should_pause, unload_immediately, pause_reason, blocking_app) =
                    resolve_pause_decision(
                        wp.is_some(),
                        &cfg,
                        &assign,
                        &power,
                        Some(&combined_occ),
                        occ_report.foreground_app.as_deref(),
                        low_mem_blocked,
                        effective_disp_off,
                        effective_locked,
                    );

                let span_mon = &worker_monitors[0];
                if let Some(worker) = pool.workers.get_mut(&span_mon.id) {
                    if let Some(entry) = wp {
                        if should_pause {
                            worker.ensure_paused(cfg.aggressive_low_ram, unload_immediately);
                        } else if let Some(ref mpv) = mpv_opt {
                            let effective_mute = cfg.global_muted
                                || assign.muted
                                || (cfg.auto_mute_fullscreen && any_fullscreen_global)
                                || (cfg.auto_mute_other_audio && cached_other_audio);
                            let effective_speed =
                                if cfg.reduce_motion_on_battery && power.on_battery {
                                    (assign.playback_speed * 0.5).max(0.25)
                                } else {
                                    assign.playback_speed
                                };
                            let kind = if entry.media_kind.is_empty() {
                                infer_media_kind(&entry.path).to_string()
                            } else {
                                entry.media_kind.clone()
                            };
                            worker.ensure_playing(
                                mpv,
                                span_mon,
                                &PlayParams {
                                    video_path: entry.path.clone(),
                                    media_kind: kind,
                                    scale_mode: assign.scale_mode.clone(),
                                    muted: effective_mute,
                                    volume: assign.volume,
                                    speed: effective_speed,
                                    brightness: assign.brightness,
                                    contrast: assign.contrast,
                                    saturation: assign.saturation,
                                    hue: assign.hue,
                                    sharpness: assign.sharpness,
                                    rotation: assign.rotation,
                                    fps_cap: cfg.fps_cap,
                                    hw_decode: cfg.hw_decode,
                                },
                            );
                        } else {
                            worker.state =
                                PlayerRunState::Error("mpv.exe not found on system".to_string());
                        }
                    } else {
                        worker.ensure_idle();
                    }

                    let span_ram = worker.working_set_mb();
                    let state_code = match &worker.state {
                        PlayerRunState::Idle => "IDLE",
                        PlayerRunState::Playing => {
                            any_playing_now = true;
                            all_unloaded_or_idle = false;
                            "PLAYING"
                        }
                        PlayerRunState::PausedResident => {
                            all_unloaded_or_idle = false;
                            "PAUSED"
                        }
                        PlayerRunState::UnloadedPaused => "UNLOADED",
                        PlayerRunState::Error(_) => "ERROR",
                    }
                    .to_string();

                    let final_reason = if let PlayerRunState::Error(ref err) = worker.state {
                        err.clone()
                    } else {
                        pause_reason.clone()
                    };

                    if state_code == "PLAYING" {
                        if let Some(ref pl_id) = assign.playlist_id {
                            if let Some(next_wp) = check_playlist_due(lock, &playlists, &primary_mon_id, pl_id) {
                                playlist_advances.push(("__ALL__".to_string(), next_wp));
                            }
                        }
                    }

                    for mon in &monitors {
                        let m_occ = occ_report.per_monitor.get(&mon.id);
                        snapshots.push(MonitorSnapshot {
                            id: mon.id.clone(),
                            label: mon.label.clone(),
                            left: mon.left,
                            top: mon.top,
                            width: mon.width,
                            height: mon.height,
                            is_primary: mon.is_primary,
                            assignment: cfg.monitors.get(&mon.id).cloned().unwrap_or_else(|| assign.clone()),
                            state_code: state_code.clone(),
                            pause_reason: final_reason.clone(),
                            player_ram_mb: if mon.is_primary {
                                (span_ram * 10.0).round() / 10.0
                            } else {
                                0.0
                            },
                            coverage_pct: m_occ.map(|o| o.coverage_pct).unwrap_or(0),
                            blocking_app: blocking_app.clone(),
                        });
                    }
                }
            } else {
                for mon in &monitors {
                    let assign = if is_dup {
                        let mut a = cfg.monitors.get(&primary_mon_id).cloned().unwrap_or_default();
                        if mon.id != primary_mon_id {
                            a.muted = true; // Never echo duplicate audio across multiple speakers
                        }
                        a
                    } else {
                        cfg.monitors.get(&mon.id).cloned().unwrap_or_default()
                    };
                    let wp = assign
                        .wallpaper_id
                        .as_ref()
                        .and_then(|wid| lib_items.iter().find(|x| &x.id == wid));
                    let occ = occ_report.per_monitor.get(&mon.id);

                    let (should_pause, unload_immediately, pause_reason, blocking_app) =
                        resolve_pause_decision(
                            wp.is_some(),
                            &cfg,
                            &assign,
                            &power,
                            occ,
                            occ_report.foreground_app.as_deref(),
                            low_mem_blocked,
                            effective_disp_off,
                            effective_locked,
                        );

                    let Some(worker) = pool.workers.get_mut(&mon.id) else {
                        continue;
                    };

                    let mut zero_ram_static = false;
                    if let Some(entry) = wp {
                        let kind = if entry.media_kind.is_empty() {
                            infer_media_kind(&entry.path).to_string()
                        } else {
                            entry.media_kind.clone()
                        };
                        let use_native_static = kind == "image"
                            && assign.scale_mode == "cover"
                            && is_neutral_visuals(&assign)
                            && cfg.sync_desktop;

                        if should_pause {
                            worker.ensure_paused(cfg.aggressive_low_ram, unload_immediately);
                        } else if use_native_static {
                            worker.stop_process();
                            worker.state = PlayerRunState::Playing;
                            zero_ram_static = true;
                            let already = last_static_desktop
                                .get(&mon.id)
                                .is_some_and(|p| p == &entry.path);
                            if !already {
                                let img_for_desk = entry
                                    .frame_path
                                    .as_deref()
                                    .map(Path::new)
                                    .filter(|p| p.exists())
                                    .unwrap_or_else(|| Path::new(&entry.path));
                                let _ = set_desktop_wallpaper_for_monitor(Some(mon), img_for_desk);
                                last_static_desktop.insert(mon.id.clone(), entry.path.clone());
                            }
                        } else if let Some(ref mpv) = mpv_opt {
                            last_static_desktop.remove(&mon.id);
                            let effective_mute = cfg.global_muted
                                || assign.muted
                                || (cfg.auto_mute_fullscreen && any_fullscreen_global)
                                || (cfg.auto_mute_other_audio && cached_other_audio);
                            let effective_speed =
                                if cfg.reduce_motion_on_battery && power.on_battery {
                                    (assign.playback_speed * 0.5).max(0.25)
                                } else {
                                    assign.playback_speed
                                };
                            worker.ensure_playing(
                                mpv,
                                mon,
                                &PlayParams {
                                    video_path: entry.path.clone(),
                                    media_kind: kind,
                                    scale_mode: assign.scale_mode.clone(),
                                    muted: effective_mute,
                                    volume: assign.volume,
                                    speed: effective_speed,
                                    brightness: assign.brightness,
                                    contrast: assign.contrast,
                                    saturation: assign.saturation,
                                    hue: assign.hue,
                                    sharpness: assign.sharpness,
                                    rotation: assign.rotation,
                                    fps_cap: cfg.fps_cap,
                                    hw_decode: cfg.hw_decode,
                                },
                            );
                        } else {
                            worker.state =
                                PlayerRunState::Error("mpv.exe not found on system".to_string());
                        }
                    } else {
                        last_static_desktop.remove(&mon.id);
                        worker.ensure_idle();
                    }

                    let ram = worker.working_set_mb();
                    let state_code = match &worker.state {
                        PlayerRunState::Idle => "IDLE",
                        PlayerRunState::Playing => {
                            any_playing_now = true;
                            if !zero_ram_static {
                                all_unloaded_or_idle = false;
                            }
                            "PLAYING"
                        }
                        PlayerRunState::PausedResident => {
                            all_unloaded_or_idle = false;
                            "PAUSED"
                        }
                        PlayerRunState::UnloadedPaused => "UNLOADED",
                        PlayerRunState::Error(_) => "ERROR",
                    }
                    .to_string();

                    let final_reason = if let PlayerRunState::Error(ref err) = worker.state {
                        err.clone()
                    } else if zero_ram_static && !should_pause {
                        "STATIC IMAGE · 0 MB".to_string()
                    } else {
                        pause_reason
                    };

                    if state_code == "PLAYING" {
                        if let Some(ref pl_id) = assign.playlist_id {
                            if let Some(next_wp) = check_playlist_due(lock, &playlists, &mon.id, pl_id) {
                                let target = if is_dup { "__ALL__".to_string() } else { mon.id.clone() };
                                playlist_advances.push((target, next_wp));
                            }
                        }
                    }

                    snapshots.push(MonitorSnapshot {
                        id: mon.id.clone(),
                        label: mon.label.clone(),
                        left: mon.left,
                        top: mon.top,
                        width: mon.width,
                        height: mon.height,
                        is_primary: mon.is_primary,
                        assignment: assign,
                        state_code,
                        pause_reason: final_reason,
                        player_ram_mb: (ram * 10.0).round() / 10.0,
                        coverage_pct: occ.map(|o| o.coverage_pct).unwrap_or(0),
                        blocking_app,
                    });
                }
            }

            for (target_mon, next_wid) in playlist_advances {
                assign_and_sync_wallpaper(&shared, &target_mon, Some(next_wid));
            }

            // EcoQoS & idle working-set trimming borrowed from LiteWallpaper
            if any_playing_now {
                thread_qos.set(QosMode::Managed);
                was_all_unloaded = false;
            } else {
                thread_qos.set(QosMode::Eco);
                if all_unloaded_or_idle && !was_all_unloaded {
                    trim_working_set();
                    was_all_unloaded = true;
                }
            }

            let players_mb = pool.total_player_ram_mb();
            let daemon_mb = current_process_working_set_mb();
            let daemon_cpu = cpu_sampler.sample_pct();

            let reassert_z = {
                let mut st = lock.lock().unwrap();
                let flag = st.needs_z_reassert;
                st.needs_z_reassert = false;
                st.monitor_snapshots = snapshots;
                st.auto_muted_other_audio = cached_other_audio && cfg.auto_mute_other_audio;
                st.auto_muted_fullscreen = any_fullscreen_global && cfg.auto_mute_fullscreen;
                st.memory_pressure_critical = low_mem_blocked;
                st.memory = MemorySnapshot {
                    daemon_mb: (daemon_mb * 10.0).round() / 10.0,
                    players_mb: (players_mb * 10.0).round() / 10.0,
                    total_backend_mb: ((daemon_mb + players_mb) * 10.0).round() / 10.0,
                    daemon_cpu_pct: daemon_cpu,
                };
                let mut cache = std::mem::take(&mut st.accent_cache);
                st.resolved_accent_hex =
                    compute_resolved_accent(&cfg, &monitors, &lib_items, &mut cache);
                st.accent_cache = cache;
                flag
            };
            if reassert_z {
                for worker in pool.workers.values() {
                    if worker.host_visible {
                        set_host_visible(worker.host_hwnd, true);
                    }
                }
            }

            // Mirror the resolved accent onto the ASUS keyboard backlight.
            let keyboard_job = {
                let mut st = lock.lock().unwrap();
                if st.shutting_down {
                    None
                } else if st.config.keyboard_sync && st.keyboard_available {
                    let hex = st.resolved_accent_hex.clone();
                    let changed = !hex.is_empty() && st.keyboard_applied_hex != hex;
                    let due = st
                        .keyboard_last_apply
                        .map_or(true, |t| t.elapsed() >= crate::keyboard::REFRESH_INTERVAL);
                    if changed || due {
                        st.keyboard_last_apply = Some(Instant::now());
                        Some(hex)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };

            if let Some(hex) = keyboard_job {
                let result = crate::keyboard::apply_accent_hex(&hex, false);
                let mut st = lock.lock().unwrap();
                match result {
                    Ok(()) => {
                        st.keyboard_applied_hex = hex.clone();
                        st.keyboard_status = format!(
                            "LINKED · {}",
                            crate::keyboard::keyboard_hex_for_accent(&hex).to_uppercase()
                        );
                    }
                    Err(e) => {
                        st.keyboard_applied_hex = hex.clone();
                        st.keyboard_status = format!("ERROR · {e}");
                    }
                }
            }

            let guard = lock.lock().unwrap();
            if !guard.shutting_down {
                let wait_ms = if cfg.auto_mute_other_audio && any_wants_sound {
                    500
                } else {
                    1000
                };
                let _ = cvar.wait_timeout(guard, Duration::from_millis(wait_ms));
            }
        }
    })
}

fn check_playlist_due(
    lock: &Mutex<EngineState>,
    playlists: &[Playlist],
    mon_id: &str,
    pl_id: &str,
) -> Option<String> {
    let pl = playlists.iter().find(|p| p.id == pl_id)?;
    if pl.interval_secs == 0 || pl.items.len() < 2 {
        return None;
    }
    let mut st = lock.lock().unwrap();
    let now = Instant::now();
    let last = st.playlist_last_switch.entry(mon_id.to_string()).or_insert(now);
    if now.duration_since(*last) < Duration::from_secs(pl.interval_secs.max(10)) {
        return None;
    }
    *last = now;
    let cur_wp = st
        .config
        .monitors
        .get(mon_id)
        .and_then(|a| a.wallpaper_id.as_ref())
        .cloned();
    let next_idx = pick_next_playlist_index(pl, cur_wp.as_deref(), st.playlist_indices.get(mon_id).copied().unwrap_or(0), 1);
    st.playlist_indices.insert(mon_id.to_string(), next_idx);
    let chosen = pl.items[next_idx].clone();
    // Pre-warm the following item in OS file cache
    let lookahead = (next_idx + 1) % pl.items.len();
    if let Some(wp) = st.library.items.iter().find(|w| w.id == pl.items[lookahead]) {
        request_prewarm(vec![PathBuf::from(&wp.path)]);
    }
    Some(chosen)
}

fn pick_next_playlist_index(pl: &Playlist, cur_wp_id: Option<&str>, last_idx: usize, step: i32) -> usize {
    if pl.items.is_empty() {
        return 0;
    }
    let len = pl.items.len();
    if pl.shuffle && len > 2 && step >= 0 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as usize)
            .unwrap_or(1);
        let cur = cur_wp_id
            .and_then(|id| pl.items.iter().position(|x| x == id))
            .unwrap_or(last_idx % len);
        let jump = 1 + (nanos % (len - 1));
        return (cur + jump) % len;
    }
    let cur = cur_wp_id
        .and_then(|id| pl.items.iter().position(|x| x == id))
        .unwrap_or(last_idx % len);
    if step >= 0 {
        (cur + 1) % len
    } else {
        (cur + len - 1) % len
    }
}

pub fn advance_active_wallpaper(shared: &SharedEngine, direction: i32) {
    let (target_mon, next_wid, notice_title) = {
        let (lock, _) = &**shared;
        let mut st = lock.lock().unwrap();
        let mon_id = st
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| st.monitors.first())
            .map(|m| m.id.clone())
            .unwrap_or_default();
        if mon_id.is_empty() || st.library.items.is_empty() {
            return;
        }
        let assign = st.config.monitors.get(&mon_id).cloned().unwrap_or_default();
        let mut chosen_id = None;
        if let Some(ref pl_id) = assign.playlist_id {
            if let Some(pl) = st.library.playlists.iter().find(|p| &p.id == pl_id).cloned() {
                if !pl.items.is_empty() {
                    let last = st.playlist_indices.get(&mon_id).copied().unwrap_or(0);
                    let idx = pick_next_playlist_index(&pl, assign.wallpaper_id.as_deref(), last, direction);
                    st.playlist_indices.insert(mon_id.clone(), idx);
                    st.playlist_last_switch.insert(mon_id.clone(), Instant::now());
                    chosen_id = Some(pl.items[idx].clone());
                }
            }
        }
        if chosen_id.is_none() {
            let len = st.library.items.len();
            let cur = assign
                .wallpaper_id
                .as_ref()
                .and_then(|id| st.library.items.iter().position(|w| &w.id == id))
                .unwrap_or(0);
            let next_i = if direction >= 0 {
                (cur + 1) % len
            } else {
                (cur + len - 1) % len
            };
            chosen_id = Some(st.library.items[next_i].id.clone());
        }
        let target = if st.config.layout_mode == "duplicate" || st.config.layout_mode == "span" {
            "__ALL__".to_string()
        } else {
            mon_id
        };
        let title = chosen_id
            .as_ref()
            .and_then(|id| st.library.items.iter().find(|w| &w.id == id))
            .map(|w| w.title.clone())
            .unwrap_or_default();
        (target, chosen_id, title)
    };
    if next_wid.is_some() {
        assign_and_sync_wallpaper(shared, &target_mon, next_wid);
        if !notice_title.is_empty() {
            let (lock, _) = &**shared;
            let mut st = lock.lock().unwrap();
            st.last_notice = format!(
                "{} → \"{}\"",
                if direction >= 0 { "Next" } else { "Previous" },
                notice_title
            );
        }
    }
}

pub fn build_snapshot(shared: &SharedEngine) -> AppSnapshot {
    let (lock, _) = &**shared;
    let st = lock.lock().unwrap();
    let dl = st.download.lock().unwrap().clone();
    AppSnapshot {
        config: st.config.clone(),
        resolved_accent_hex: st.resolved_accent_hex.clone(),
        sync_state: st.sync_state.clone(),
        sync_detail: st.sync_detail.clone(),
        monitors: st.monitor_snapshots.clone(),
        library: st.library.items.clone(),
        playlists: st.library.playlists.clone(),
        power: st.power.clone(),
        memory: st.memory.clone(),
        download: dl,
        tools: ToolsStatus {
            mpv_found: st.mpv_exe.is_some(),
            mpv_path: st
                .mpv_exe
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
            ytdlp_found: st.ytdlp_exe.is_some(),
            ytdlp_path: st
                .ytdlp_exe
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
        },
        last_notice: st.last_notice.clone(),
        keyboard_available: st.keyboard_available,
        keyboard_status: st.keyboard_status.clone(),
        auto_muted_other_audio: st.auto_muted_other_audio,
        auto_muted_fullscreen: st.auto_muted_fullscreen,
        hotkeys_active: hotkeys_registered(),
        memory_pressure_critical: st.memory_pressure_critical,
        auto_switch_slot: st.auto_switch_slot.clone(),
    }
}

fn process_static_image(
    src_path: &Path,
    frame_out: &Path,
    thumb_out: &Path,
) -> Result<(Option<u32>, Option<u32>), String> {
    let img = image::ImageReader::open(src_path)
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    let w = img.width();
    let h = img.height();
    let rgb = img.to_rgb8();
    rgb.save(frame_out).map_err(|e| e.to_string())?;
    let thumb_h = ((480.0 / w.max(1) as f64) * h as f64).round().max(1.0) as u32;
    let thumb = image::DynamicImage::ImageRgb8(rgb).resize(480, thumb_h, FilterType::Triangle);
    thumb.to_rgb8().save(thumb_out).map_err(|e| e.to_string())?;
    Ok((Some(w), Some(h)))
}

pub fn add_video_to_library(
    shared: &SharedEngine,
    file_path: PathBuf,
    title_override: Option<String>,
    source: &str,
    source_url: Option<String>,
) -> Result<WallpaperEntry, String> {
    if !file_path.is_file() {
        return Err("Selected file does not exist".to_string());
    }

    let meta = fs::metadata(&file_path).map_err(|e| e.to_string())?;
    let size_bytes = meta.len();
    let abs = fs::canonicalize(&file_path).unwrap_or(file_path);
    let mut path_str = abs.to_string_lossy().to_string();
    if let Some(stripped) = path_str.strip_prefix(r"\\?\") {
        path_str = stripped.to_string();
    }

    // Skip re-importing before spending two mpv frame extractions on a duplicate
    {
        let (lock, _) = &**shared;
        let st = lock.lock().unwrap();
        if let Some(existing) = st
            .library
            .items
            .iter()
            .find(|x| x.path.eq_ignore_ascii_case(&path_str))
        {
            return Ok(existing.clone());
        }
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let id = format!(
        "wp_{}_{:08x}",
        now,
        path_str
            .to_lowercase()
            .bytes()
            .fold(5381u64, |acc, b| acc.wrapping_mul(33).wrapping_add(b as u64))
            & 0xffff_ffff
    );

    let title = title_override.unwrap_or_else(|| {
        Path::new(&path_str)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled".to_string())
    });

    let media_kind = infer_media_kind(&path_str).to_string();

    let (mpv_exe, thumb_out, frame_out, sec, lib_file) = {
        let (lock, _) = &**shared;
        let st = lock.lock().unwrap();
        (
            st.mpv_exe.clone(),
            st.paths.thumbs.join(format!("{}.jpg", id)),
            st.paths.frames.join(format!("{}.jpg", id)),
            st.config.sync_frame_seconds,
            st.paths.library_file.clone(),
        )
    };

    let mut width = None;
    let mut height = None;
    let mut thumb_path = None;
    let mut frame_path = None;

    if media_kind == "image" {
        if let Ok((w, h)) = process_static_image(Path::new(&path_str), &frame_out, &thumb_out) {
            width = w;
            height = h;
            frame_path = Some(frame_out.to_string_lossy().to_string());
            thumb_path = Some(thumb_out.to_string_lossy().to_string());
        }
    } else if let Some(ref mpv) = mpv_exe {
        if let Ok((w, h)) =
            extract_frame_with_mpv(mpv, Path::new(&path_str), &frame_out, sec, None)
        {
            width = w;
            height = h;
            frame_path = Some(frame_out.to_string_lossy().to_string());
        }
        if extract_frame_with_mpv(mpv, Path::new(&path_str), &thumb_out, sec, Some(480)).is_ok() {
            thumb_path = Some(thumb_out.to_string_lossy().to_string());
        }
    }

    let entry = WallpaperEntry {
        id,
        title,
        path: path_str,
        source: source.to_string(),
        media_kind,
        source_url,
        thumb_path,
        frame_path,
        size_bytes,
        width,
        height,
        duration_secs: None,
        added_at: now,
        favorite: false,
        pinned: false,
    };

    let (lock, _) = &**shared;
    {
        let mut st = lock.lock().unwrap();
        if let Some(existing) = st
            .library
            .items
            .iter()
            .position(|x| x.path.eq_ignore_ascii_case(&entry.path))
        {
            return Ok(st.library.items[existing].clone());
        }
        st.library.items.insert(0, entry.clone());
        save_library(&lib_file, &st.library);
        st.last_notice = format!("Added \"{}\" to library", entry.title);
    }

    Ok(entry)
}

pub fn assign_and_sync_wallpaper(
    shared: &SharedEngine,
    monitor_id: &str,
    wallpaper_id: Option<String>,
) {
    let (lock, _) = &**shared;
    let mut sync_tasks: Vec<(Option<MonitorInfo>, PathBuf, bool, bool)> = Vec::new();
    let mut notice = String::new();
    let (journal_file, all_monitors) = {
        let mut st = lock.lock().unwrap();
        let monitors = st.monitors.clone();
        let sync_desktop = st.config.sync_desktop;
        let sync_lockscreen = st.config.sync_lockscreen;
        let journal_file = st.paths.restore_journal_file.clone();

        let target_ids: Vec<String> = if monitor_id == "__ALL__" {
            monitors.iter().map(|m| m.id.clone()).collect()
        } else {
            vec![monitor_id.to_string()]
        };

        for mid in &target_ids {
            let entry = st.config.monitors.entry(mid.clone()).or_default();
            entry.wallpaper_id = wallpaper_id.clone();
            entry.paused_manual = false;
        }
        save_config(&st.paths.config_file, &st.config);
        st.sync_state = "idle".to_string();
        st.sync_detail.clear();
        let mons = st.monitors.clone();
        let cfg_c = st.config.clone();
        let lib_c = st.library.items.clone();
        let mut cache = std::mem::take(&mut st.accent_cache);
        st.resolved_accent_hex = compute_resolved_accent(&cfg_c, &mons, &lib_c, &mut cache);
        st.accent_cache = cache;

        if let Some(ref wid) = wallpaper_id {
            if let Some(pos) = st.library.items.iter().position(|w| &w.id == wid) {
                let wp = &st.library.items[pos];
                notice = format!("Assigned \"{}\"", wp.title);
                request_prewarm(vec![PathBuf::from(&wp.path)]);
                if st.library.items.len() > 1 {
                    let next_neighbor = &st.library.items[(pos + 1) % st.library.items.len()];
                    request_prewarm(vec![PathBuf::from(&next_neighbor.path)]);
                }
                if let Some(ref fp) = wp.frame_path {
                    let fpath = PathBuf::from(fp);
                    if fpath.exists() {
                        if monitor_id == "__ALL__" {
                            sync_tasks.push((None, fpath, sync_desktop, sync_lockscreen));
                        } else {
                            for mid in &target_ids {
                                let mon_info = monitors.iter().find(|m| &m.id == mid).cloned();
                                let is_prim = mon_info.as_ref().is_some_and(|m| m.is_primary);
                                sync_tasks.push((
                                    mon_info,
                                    fpath.clone(),
                                    sync_desktop,
                                    sync_lockscreen && (is_prim || monitors.len() == 1),
                                ));
                            }
                        }
                    }
                }
            }
        } else {
            notice = "Cleared monitor wallpaper".to_string();
        }
        st.last_notice = notice;
        (journal_file, monitors)
    };

    wake_engine(shared);

    if !sync_tasks.is_empty() {
        let shared_clone = Arc::clone(shared);
        std::thread::spawn(move || {
            let mut errs = Vec::new();
            let mut synced_desk = false;
            let mut synced_lock = false;

            for (mon, path, do_desk, do_lock) in sync_tasks {
                if do_desk {
                    update_restore_journal(
                        &journal_file,
                        &all_monitors,
                        mon.as_ref().map(|m| m.id.as_str()),
                        &path,
                    );
                    match set_desktop_wallpaper_for_monitor(mon.as_ref(), &path) {
                        Ok(_) => synced_desk = true,
                        Err(e) => errs.push(e),
                    }
                }
                if do_lock {
                    match set_lockscreen_image(&path) {
                        Ok(_) => synced_lock = true,
                        Err(e) => errs.push(e),
                    }
                }
            }

            let (lock, _) = &*shared_clone;
            let mut st = lock.lock().unwrap();
            if errs.is_empty() {
                if synced_desk && synced_lock {
                    st.sync_state = "synced".to_string();
                    st.sync_detail = "Desktop & Lock Screen synced".to_string();
                    st.last_notice =
                        "Active & synced static desktop + lock screen frame".to_string();
                } else if synced_desk {
                    st.sync_state = "synced".to_string();
                    st.sync_detail = "Desktop wallpaper synced".to_string();
                    st.last_notice = "Active & synced static desktop frame".to_string();
                } else if synced_lock {
                    st.sync_state = "synced".to_string();
                    st.sync_detail = "Lock screen synced".to_string();
                    st.last_notice = "Active & synced lock screen frame".to_string();
                }
            } else {
                st.sync_state = "error".to_string();
                st.sync_detail = errs.join("; ");
                st.last_notice = format!("Wallpaper active (sync note: {})", errs.join("; "));
            }
            st.needs_z_reassert = true;
            wake_engine(&shared_clone);
        });
    }
}

pub fn force_sync_all_frames(shared: &SharedEngine) {
    {
        let (lock, _) = &**shared;
        let mut st = lock.lock().unwrap();
        st.sync_state = "syncing".to_string();
        st.sync_detail = "Capturing frame...".to_string();
    }
    let shared_clone = Arc::clone(shared);
    std::thread::spawn(move || {
        let (lock, _) = &*shared_clone;
        let (monitors, cfg, lib, mpv_opt, frames_dir, lib_file, journal_file) = {
            let st = lock.lock().unwrap();
            (
                st.monitors.clone(),
                st.config.clone(),
                st.library.items.clone(),
                st.mpv_exe.clone(),
                st.paths.frames.clone(),
                st.paths.library_file.clone(),
                st.paths.restore_journal_file.clone(),
            )
        };

        let mut messages = Vec::new();
        for mon in &monitors {
            let Some(assign) = cfg.monitors.get(&mon.id) else {
                continue;
            };
            let Some(ref wid) = assign.wallpaper_id else {
                continue;
            };
            let Some(wp) = lib.iter().find(|w| &w.id == wid) else {
                continue;
            };

            let frame_path = frames_dir.join(format!("{}.jpg", wp.id));
            let kind = if wp.media_kind.is_empty() {
                infer_media_kind(&wp.path)
            } else {
                wp.media_kind.as_str()
            };
            if kind == "image" {
                let thumb_path = frames_dir
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join("thumbs")
                    .join(format!("{}.jpg", wp.id));
                if process_static_image(Path::new(&wp.path), &frame_path, &thumb_path).is_ok() {
                    let mut st = lock.lock().unwrap();
                    if let Some(item) = st.library.items.iter_mut().find(|x| x.id == wp.id) {
                        item.frame_path = Some(frame_path.to_string_lossy().to_string());
                        save_library(&lib_file, &st.library);
                    }
                }
            } else if let Some(ref mpv) = mpv_opt {
                let _ = extract_frame_with_mpv(
                    mpv,
                    Path::new(&wp.path),
                    &frame_path,
                    cfg.sync_frame_seconds,
                    None,
                );
                let mut st = lock.lock().unwrap();
                if let Some(item) = st.library.items.iter_mut().find(|x| x.id == wp.id) {
                    item.frame_path = Some(frame_path.to_string_lossy().to_string());
                    save_library(&lib_file, &st.library);
                }
            }

            if frame_path.exists() {
                if cfg.sync_desktop {
                    update_restore_journal(&journal_file, &monitors, Some(&mon.id), &frame_path);
                    match set_desktop_wallpaper_for_monitor(Some(mon), &frame_path) {
                        Ok(_) => messages.push(format!("{} desktop", mon.label)),
                        Err(e) => messages.push(format!("desktop err: {e}")),
                    }
                }
                if cfg.sync_lockscreen && (mon.is_primary || monitors.len() == 1) {
                    match set_lockscreen_image(&frame_path) {
                        Ok(_) => messages.push("lock screen".to_string()),
                        Err(e) => messages.push(format!("lock err: {e}")),
                    }
                }
            }
        }

        {
            let mut st = lock.lock().unwrap();
            if messages.is_empty() {
                st.sync_state = "idle".to_string();
                st.sync_detail = "No assigned wallpaper".to_string();
                st.last_notice = "No assigned wallpaper to sync".to_string();
            } else {
                st.sync_state = "synced".to_string();
                st.sync_detail = format!("Synced ({})", messages.join(" · "));
                st.last_notice = format!("Synced: {}", messages.join(" · "));
            }
            st.needs_z_reassert = true;
        }
        wake_engine(&shared_clone);
    });
}

pub fn trigger_url_download(shared: &SharedEngine, url: String, title: Option<String>) {
    let (dl_progress, dest_dir, ytdlp_exe) = {
        let (lock, _) = &**shared;
        let st = lock.lock().unwrap();
        {
            // Claim the slot before spawning so a double-click cannot start two downloads
            let mut dl = st.download.lock().unwrap();
            if dl.active {
                return;
            }
            *dl = DownloadStatus {
                active: true,
                title: title.clone().unwrap_or_else(|| "Remote wallpaper".to_string()),
                detail: "Starting...".to_string(),
                ..DownloadStatus::default()
            };
        }
        (
            Arc::clone(&st.download),
            st.paths.wallpapers.clone(),
            st.ytdlp_exe.clone(),
        )
    };

    let shared_clone = Arc::clone(shared);
    std::thread::spawn(move || {
        let res = download_from_url(
            &url,
            title.as_deref(),
            &dest_dir,
            ytdlp_exe.as_deref(),
            dl_progress,
        );
        match res {
            Ok((saved_path, resolved_title, src_kind)) => {
                let _ = add_video_to_library(
                    &shared_clone,
                    saved_path,
                    Some(resolved_title),
                    &src_kind,
                    Some(url),
                );
            }
            Err(e) => {
                let (lock, _) = &*shared_clone;
                let mut st = lock.lock().unwrap();
                st.last_notice = format!("Download failed: {e}");
            }
        }
    });
}

pub fn apply_autostart_setting(enabled: bool, minimized: bool) -> Result<(), String> {
    set_autostart_enabled(enabled, minimized)
}

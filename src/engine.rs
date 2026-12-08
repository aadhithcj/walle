use crate::config::{
    load_config, load_library, save_config, save_library, AppConfig, AppPaths, LibraryStore,
    MonitorAssignment, WallpaperEntry,
};
use crate::downloader::{download_from_url, find_ytdlp_executable, DownloadStatus};
use crate::player::{extract_frame_with_mpv, find_mpv_executable, PlayerPool, PlayerRunState};
use crate::win32_wallpaper::{
    current_process_working_set_mb, ensure_progman_static_layer_visible, enumerate_monitors,
    get_power_state, get_windows_system_accent_rgb, inspect_monitor_occlusion,
    set_autostart_enabled, set_desktop_wallpaper_for_monitor, set_host_visible,
    set_lockscreen_image, spawn_window_event_watcher, MonitorInfo, PowerState,
};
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
    pub blocking_app: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySnapshot {
    pub daemon_mb: f64,
    pub players_mb: f64,
    pub total_backend_mb: f64,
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
    pub power: PowerState,
    pub memory: MemorySnapshot,
    pub download: DownloadStatus,
    pub tools: ToolsStatus,
    pub keyboard_available: bool,
    pub keyboard_status: String,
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

pub fn spawn_daemon_loop(shared: SharedEngine) -> std::thread::JoinHandle<()> {
    let hook_shared = Arc::clone(&shared);
    spawn_window_event_watcher(move || {
        wake_engine(&hook_shared);
    });

    std::thread::spawn(move || {
        ensure_progman_static_layer_visible();
        let mut pool = PlayerPool::new();
        let (lock, cvar) = &*shared;

        loop {
            // Query the OS outside the lock so the UI thread never waits on Win32 calls
            let fresh_monitors = enumerate_monitors();
            let fresh_power = get_power_state();

            let (cfg, lib_items, mpv_opt, monitors, power) = {
                let mut st = lock.lock().unwrap();
                if st.shutting_down {
                    drop(st);
                    pool.shutdown_all();
                    ensure_progman_static_layer_visible();
                    break;
                }
                st.monitors = fresh_monitors.clone();
                st.power = fresh_power.clone();
                (
                    st.config.clone(),
                    st.library.items.clone(),
                    st.mpv_exe.clone(),
                    fresh_monitors,
                    fresh_power,
                )
            };

            pool.sync_monitors(&monitors);

            let occlusion_map = if cfg.pause_on_fullscreen || cfg.pause_on_maximized {
                inspect_monitor_occlusion(&monitors)
            } else {
                HashMap::new()
            };

            let mut snapshots = Vec::with_capacity(monitors.len());

            for mon in &monitors {
                let assign = cfg.monitors.get(&mon.id).cloned().unwrap_or_default();
                let wp = assign
                    .wallpaper_id
                    .as_ref()
                    .and_then(|wid| lib_items.iter().find(|x| &x.id == wid));
                let occ = occlusion_map.get(&mon.id);

                let (should_pause, unload_immediately, pause_reason, blocking_app) = if wp.is_none() {
                    (true, true, "NO WALLPAPER ASSIGNED".to_string(), None)
                } else if cfg.global_paused {
                    (true, true, "PAUSED · GLOBAL HOLD".to_string(), None)
                } else if assign.paused_manual {
                    (true, true, "PAUSED · MANUAL".to_string(), None)
                } else if cfg.pause_on_battery_saver && power.battery_saver {
                    (true, true, "PAUSED · BATTERY SAVER".to_string(), None)
                } else if cfg.pause_on_battery && power.on_battery {
                    (true, true, "PAUSED · ON BATTERY".to_string(), None)
                } else if cfg.pause_on_fullscreen && occ.is_some_and(|o| o.has_fullscreen) {
                    let app = occ.and_then(|o| o.blocking_app.clone());
                    let label = match &app {
                        Some(a) => format!("PAUSED · FULLSCREEN [{}]", a),
                        None => "PAUSED · FULLSCREEN".to_string(),
                    };
                    (true, false, label, app)
                } else if cfg.pause_on_maximized && occ.is_some_and(|o| o.has_maximized) {
                    let app = occ.and_then(|o| o.blocking_app.clone());
                    let label = match &app {
                        Some(a) => format!("PAUSED · MAXIMIZED [{}]", a),
                        None => "PAUSED · MAXIMIZED".to_string(),
                    };
                    (true, false, label, app)
                } else {
                    (false, false, "RUNNING".to_string(), None)
                };

                let Some(worker) = pool.workers.get_mut(&mon.id) else {
                    continue;
                };
                if let Some(entry) = wp {
                    if should_pause {
                        worker.ensure_paused(cfg.aggressive_low_ram, unload_immediately);
                    } else if let Some(ref mpv) = mpv_opt {
                        let effective_mute = cfg.global_muted || assign.muted;
                        worker.ensure_playing(
                            mpv,
                            mon,
                            &entry.path,
                            &assign.scale_mode,
                            effective_mute,
                            assign.volume,
                            &cfg,
                        );
                    } else {
                        worker.state =
                            PlayerRunState::Error("mpv.exe not found on system".to_string());
                    }
                } else {
                    worker.ensure_idle();
                }

                let ram = worker.working_set_mb();
                let state_code = match &worker.state {
                    PlayerRunState::Idle => "IDLE",
                    PlayerRunState::Playing => "PLAYING",
                    PlayerRunState::PausedResident => "PAUSED",
                    PlayerRunState::UnloadedPaused => "UNLOADED",
                    PlayerRunState::Error(_) => "ERROR",
                }
                .to_string();

                let final_reason = if let PlayerRunState::Error(ref err) = worker.state {
                    err.clone()
                } else {
                    pause_reason
                };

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
                    blocking_app,
                });
            }

            let players_mb = pool.total_player_ram_mb();
            let daemon_mb = current_process_working_set_mb();

            let reassert_z = {
                let mut st = lock.lock().unwrap();
                let flag = st.needs_z_reassert;
                st.needs_z_reassert = false;
                st.monitor_snapshots = snapshots;
                st.memory = MemorySnapshot {
                    daemon_mb: (daemon_mb * 10.0).round() / 10.0,
                    players_mb: (players_mb * 10.0).round() / 10.0,
                    total_backend_mb: ((daemon_mb + players_mb) * 10.0).round() / 10.0,
                };
                // Reuse the copies taken at the top of this tick instead of re-cloning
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

            // Mirror the resolved accent onto the ASUS keyboard backlight. This is
            // intentionally done outside the state lock: the ioctl is fast but the
            // UI thread must never wait on it.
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
                        // Remember the attempted color so a failed write is retried on
                        // the next refresh interval instead of every daemon tick.
                        st.keyboard_applied_hex = hex.clone();
                        st.keyboard_status = format!("ERROR · {e}");
                    }
                }
            }

            let guard = lock.lock().unwrap();
            if !guard.shutting_down {
                // Foreground/minimize/move events wake us immediately; this timeout only
                // covers power and maximize changes, so it does not need to be tight.
                let _ = cvar.wait_timeout(guard, Duration::from_millis(1000));
            }
        }
    })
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
    }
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

    if let Some(ref mpv) = mpv_exe {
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
        source_url,
        thumb_path,
        frame_path,
        size_bytes,
        width,
        height,
        duration_secs: None,
        added_at: now,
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

    {
        let mut st = lock.lock().unwrap();
        let monitors = st.monitors.clone();
        let sync_desktop = st.config.sync_desktop;
        let sync_lockscreen = st.config.sync_lockscreen;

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
            if let Some(wp) = st.library.items.iter().find(|w| &w.id == wid) {
                notice = format!("Assigned \"{}\"", wp.title);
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
    }

    wake_engine(shared);

    if !sync_tasks.is_empty() {
        let shared_clone = Arc::clone(shared);
        std::thread::spawn(move || {
            let mut errs = Vec::new();
            let mut synced_desk = false;
            let mut synced_lock = false;

            for (mon, path, do_desk, do_lock) in sync_tasks {
                if do_desk {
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
        let (monitors, cfg, lib, mpv_opt, frames_dir, lib_file) = {
            let st = lock.lock().unwrap();
            (
                st.monitors.clone(),
                st.config.clone(),
                st.library.items.clone(),
                st.mpv_exe.clone(),
                st.paths.frames.clone(),
                st.paths.library_file.clone(),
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
            if let Some(ref mpv) = mpv_opt {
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

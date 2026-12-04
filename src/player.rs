use crate::config::AppConfig;
use crate::win32_wallpaper::{
    create_wallpaper_host_window, destroy_host_window, get_process_working_set_mb, set_host_visible,
    MonitorInfo,
};
use serde_json::json;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x08000000;

pub fn find_mpv_executable(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("mpv.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }

    if let Some(home) = dirs::home_dir() {
        let scoop = home.join(r"scoop\apps\mpv\current\mpv.exe");
        if scoop.is_file() {
            return Some(scoop);
        }
        let scoop_shim = home.join(r"scoop\shims\mpv.exe");
        if scoop_shim.is_file() {
            return Some(scoop_shim);
        }
    }

    for sys_path in [
        r"C:\Program Files\mpv\mpv.exe",
        r"C:\Program Files (x86)\mpv\mpv.exe",
    ] {
        let pb = PathBuf::from(sys_path);
        if pb.is_file() {
            return Some(pb);
        }
    }

    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerRunState {
    Idle,
    Playing,
    PausedResident,
    UnloadedPaused,
    Error(String),
}

pub struct MonitorWorker {
    pub geometry: (i32, i32, i32, i32),
    pub host_hwnd: isize,
    pub host_visible: bool,
    pub pipe_name: String,
    pub child: Option<Child>,
    pub paused_since: Option<Instant>,
    pub current_video: Option<String>,
    pub current_scale: String,
    pub current_hwdec: bool,
    pub current_fps_cap: u32,
    pub muted: bool,
    pub volume: u8,
    pub state: PlayerRunState,
    pub last_error: Option<String>,
}

impl MonitorWorker {
    pub fn new(monitor: &MonitorInfo) -> Self {
        let safe_id: String = monitor
            .id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let pipe_name = format!(r"\\.\pipe\monolith_{}_{}", std::process::id(), safe_id);
        let host_hwnd = create_wallpaper_host_window(monitor).unwrap_or(0);
        Self {
            geometry: (monitor.left, monitor.top, monitor.width, monitor.height),
            host_hwnd,
            host_visible: host_hwnd != 0,
            pipe_name,
            child: None,
            paused_since: None,
            current_video: None,
            current_scale: "cover".to_string(),
            current_hwdec: true,
            current_fps_cap: 0,
            muted: true,
            volume: 60,
            state: PlayerRunState::Idle,
            last_error: if host_hwnd == 0 {
                Some("Could not attach WorkerW host window".to_string())
            } else {
                None
            },
        }
    }

    pub fn working_set_mb(&mut self) -> f64 {
        if let Some(child) = self.child.as_mut() {
            if let Ok(Some(_)) = child.try_wait() {
                self.child = None;
                return 0.0;
            }
            return get_process_working_set_mb(child.id());
        }
        0.0
    }

    fn send_ipc(&self, payload: serde_json::Value) -> bool {
        let Ok(mut pipe) = OpenOptions::new().write(true).open(&self.pipe_name) else {
            return false;
        };
        let line = format!("{}\n", payload);
        pipe.write_all(line.as_bytes()).is_ok()
    }

    pub fn stop_process(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = self.send_ipc(json!({ "command": ["quit"] }));
            let deadline = Instant::now() + Duration::from_millis(250);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
        if self.host_visible {
            set_host_visible(self.host_hwnd, false);
            self.host_visible = false;
        }
    }

    pub fn ensure_playing(
        &mut self,
        mpv_exe: &Path,
        monitor: &MonitorInfo,
        video_path: &str,
        scale_mode: &str,
        muted: bool,
        volume: u8,
        cfg: &AppConfig,
    ) {
        self.paused_since = None;
        if self.host_hwnd == 0 {
            self.host_hwnd = create_wallpaper_host_window(monitor).unwrap_or(0);
            self.host_visible = self.host_hwnd != 0;
        }
        if self.host_hwnd == 0 {
            self.state = PlayerRunState::Error("WorkerW host unavailable".to_string());
            return;
        }

        let needs_respawn = self.child.as_mut().map_or(true, |c| {
            c.try_wait().ok().flatten().is_some()
        }) || self.current_video.as_deref() != Some(video_path)
            || self.current_scale != scale_mode
            || self.current_hwdec != cfg.hw_decode
            || self.current_fps_cap != cfg.fps_cap;

        if needs_respawn {
            self.stop_process();
            set_host_visible(self.host_hwnd, true);
            self.host_visible = true;

            let mut cmd = Command::new(mpv_exe);
            cmd.creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .arg("--no-config")
                .arg(format!("--wid={}", self.host_hwnd))
                .arg(format!("--input-ipc-server={}", self.pipe_name))
                .arg("--loop-file=inf")
                .arg("--vo=gpu")
                .arg("--gpu-api=d3d11")
                .arg("--gpu-context=d3d11")
                .arg("--d3d11-sync-interval=1")
                .arg("--media-controls=no")
                .arg("--input-media-keys=no")
                .arg("--no-osc")
                .arg("--no-osd-bar")
                .arg("--no-input-default-bindings")
                .arg("--input-vo-keyboard=no")
                .arg("--no-terminal")
                .arg("--msg-level=all=no")
                .arg("--demuxer-max-bytes=12M")
                .arg("--demuxer-max-back-bytes=2M")
                .arg("--vd-lavc-threads=2")
                .arg("--sws-fast=yes")
                .arg(if cfg.hw_decode {
                    "--hwdec=auto-safe"
                } else {
                    "--hwdec=no"
                })
                .arg(format!("--mute={}", if muted { "yes" } else { "no" }))
                .arg(format!("--volume={}", volume));

            match scale_mode {
                "contain" => {
                    cmd.arg("--keepaspect=yes").arg("--panscan=0.0");
                }
                "stretch" => {
                    cmd.arg("--keepaspect=no");
                }
                _ => {
                    cmd.arg("--keepaspect=yes").arg("--panscan=1.0");
                }
            }

            if cfg.fps_cap > 0 {
                cmd.arg(format!("--vf=fps={}", cfg.fps_cap));
            }

            cmd.arg(video_path);

            match cmd.spawn() {
                Ok(child) => {
                    self.child = Some(child);
                    self.current_video = Some(video_path.to_string());
                    self.current_scale = scale_mode.to_string();
                    self.current_hwdec = cfg.hw_decode;
                    self.current_fps_cap = cfg.fps_cap;
                    self.muted = muted;
                    self.volume = volume;
                    self.last_error = None;
                    self.state = PlayerRunState::Playing;
                }
                Err(e) => {
                    self.state = PlayerRunState::Error(format!("Failed to launch mpv: {e}"));
                    self.last_error = Some(format!("Failed to launch mpv: {e}"));
                }
            }
            return;
        }

        // Already spawned with matching parameters: ensure unpaused and audio synced
        self.paused_since = None;
        if self.state != PlayerRunState::Playing {
            let _ = self.send_ipc(json!({ "command": ["set_property", "pause", false] }));
        }
        if !self.host_visible {
            set_host_visible(self.host_hwnd, true);
            self.host_visible = true;
        }
        if self.muted != muted {
            let _ = self.send_ipc(json!({ "command": ["set_property", "mute", muted] }));
            self.muted = muted;
        }
        if self.volume != volume {
            let _ = self.send_ipc(json!({ "command": ["set_property", "volume", volume] }));
            self.volume = volume;
        }
        self.state = PlayerRunState::Playing;
    }

    pub fn ensure_paused(&mut self, aggressive_low_ram: bool, unload_immediately: bool) {
        if self.paused_since.is_none() {
            self.paused_since = Some(Instant::now());
        }
        let grace_elapsed = self
            .paused_since
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(8));

        if aggressive_low_ram && (unload_immediately || grace_elapsed) {
            self.stop_process();
            self.state = PlayerRunState::UnloadedPaused;
        } else if self.child.is_some() {
            if self.state != PlayerRunState::PausedResident {
                let _ = self.send_ipc(json!({ "command": ["set_property", "pause", true] }));
            }
            if self.host_visible {
                set_host_visible(self.host_hwnd, false);
                self.host_visible = false;
            }
            self.state = PlayerRunState::PausedResident;
        } else {
            if self.host_visible {
                set_host_visible(self.host_hwnd, false);
                self.host_visible = false;
            }
            self.state = PlayerRunState::UnloadedPaused;
        }
    }

    pub fn ensure_idle(&mut self) {
        self.stop_process();
        self.current_video = None;
        self.state = PlayerRunState::Idle;
    }
}

impl Drop for MonitorWorker {
    fn drop(&mut self) {
        self.stop_process();
        destroy_host_window(self.host_hwnd);
        self.host_hwnd = 0;
    }
}

pub struct PlayerPool {
    pub workers: HashMap<String, MonitorWorker>,
}

impl PlayerPool {
    pub fn new() -> Self {
        Self {
            workers: HashMap::new(),
        }
    }

    pub fn sync_monitors(&mut self, monitors: &[MonitorInfo]) {
        // Drop workers for unplugged displays and for displays whose resolution or
        // position changed, so the host window is recreated at the new geometry.
        self.workers.retain(|id, w| {
            monitors.iter().any(|m| {
                &m.id == id && w.geometry == (m.left, m.top, m.width, m.height)
            })
        });
        for mon in monitors {
            self.workers
                .entry(mon.id.clone())
                .or_insert_with(|| MonitorWorker::new(mon));
        }
    }

    pub fn total_player_ram_mb(&mut self) -> f64 {
        self.workers.values_mut().map(|w| w.working_set_mb()).sum()
    }

    pub fn shutdown_all(&mut self) {
        self.workers.clear();
    }
}

pub fn extract_frame_with_mpv(
    mpv_exe: &Path,
    video_path: &Path,
    out_jpg: &Path,
    seconds: f64,
    scale_width: Option<u32>,
) -> Result<(Option<u32>, Option<u32>), String> {
    // Unique per call: imports, downloads and manual syncs can extract concurrently
    static EXTRACT_SEQ: AtomicU32 = AtomicU32::new(0);
    let temp_dir = out_jpg
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(
            "_tmp_{}_{}",
            std::process::id(),
            EXTRACT_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
    let _ = fs::remove_dir_all(&temp_dir);
    fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;

    let attempt = |start_sec: f64| -> Result<(), String> {
        let mut cmd = Command::new(mpv_exe);
        cmd.creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .arg("--no-config")
            .arg("--vo=image")
            .arg("--vo-image-format=jpg")
            .arg("--vo-image-jpeg-quality=92")
            .arg(format!("--vo-image-outdir={}", temp_dir.display()))
            .arg("--frames=1")
            .arg(format!("--start={:.2}", start_sec.max(0.0)))
            .arg("--ao=null")
            .arg("--no-audio")
            .arg("--hwdec=no");

        if let Some(w) = scale_width {
            cmd.arg(format!("--vf=scale={}:-2", w));
        }

        cmd.arg(video_path);
        let status = cmd.status().map_err(|e| format!("mpv frame extract failed: {e}"))?;
        if !status.success() {
            return Err("mpv exited with non-zero status".to_string());
        }
        Ok(())
    };

    let _ = attempt(seconds);
    let candidate = temp_dir.join("00000001.jpg");
    if !candidate.exists() && seconds > 0.0 {
        let _ = attempt(0.0);
    }

    if candidate.exists() {
        let dims = read_jpeg_dimensions(&candidate);
        let _ = fs::remove_file(out_jpg);
        fs::rename(&candidate, out_jpg)
            .or_else(|_| fs::copy(&candidate, out_jpg).map(|_| ()))
            .map_err(|e| e.to_string())?;
        let _ = fs::remove_dir_all(&temp_dir);
        Ok(dims)
    } else {
        let _ = fs::remove_dir_all(&temp_dir);
        Err("No frame image generated by mpv".to_string())
    }
}

fn read_jpeg_dimensions(path: &Path) -> (Option<u32>, Option<u32>) {
    let Ok(data) = fs::read(path) else {
        return (None, None);
    };
    let mut i = 2usize;
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return (None, None);
    }
    while i + 8 < data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let marker = data[i];
        i += 1;
        if marker == 0xD8 || marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            break;
        }
        if matches!(marker, 0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB)
            && seg_len >= 7
        {
            let h = u16::from_be_bytes([data[i + 3], data[i + 4]]) as u32;
            let w = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            return (Some(w), Some(h));
        }
        i += seg_len;
    }
    (None, None)
}

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorAssignment {
    pub wallpaper_id: Option<String>,
    pub muted: bool,
    pub volume: u8,
    pub paused_manual: bool,
    pub scale_mode: String, // "cover" | "contain" | "stretch"
}

impl Default for MonitorAssignment {
    fn default() -> Self {
        Self {
            wallpaper_id: None,
            muted: true,
            volume: 60,
            paused_manual: false,
            scale_mode: "cover".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme: String,  // "obsidian" | "concrete"
    pub accent: String, // "auto" | "cobalt" | "emerald" | "violet" | "amber" | "rose"
    pub pause_on_fullscreen: bool,
    pub pause_on_maximized: bool,
    pub pause_on_battery: bool,
    pub pause_on_battery_saver: bool,
    pub aggressive_low_ram: bool,
    pub hw_decode: bool,
    pub fps_cap: u32,
    pub sync_desktop: bool,
    pub sync_lockscreen: bool,
    pub sync_frame_seconds: f64,
    pub global_muted: bool,
    pub global_paused: bool,
    pub start_with_windows: bool,
    pub start_minimized: bool,
    pub keyboard_sync: bool,
    pub mpv_path: Option<String>,
    pub ytdlp_path: Option<String>,
    pub monitors: HashMap<String, MonitorAssignment>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: "obsidian".to_string(),
            accent: "auto".to_string(),
            pause_on_fullscreen: true,
            pause_on_maximized: true,
            pause_on_battery: true,
            pause_on_battery_saver: true,
            aggressive_low_ram: true,
            hw_decode: true,
            fps_cap: 0,
            sync_desktop: true,
            sync_lockscreen: true,
            sync_frame_seconds: 1.5,
            global_muted: true,
            global_paused: false,
            start_with_windows: false,
            start_minimized: false,
            keyboard_sync: false,
            mpv_path: None,
            ytdlp_path: None,
            monitors: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallpaperEntry {
    pub id: String,
    pub title: String,
    pub path: String,
    pub source: String, // "local" | "url" | "yt-dlp" | "catalog"
    pub source_url: Option<String>,
    pub thumb_path: Option<String>,
    pub frame_path: Option<String>,
    pub size_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<f64>,
    pub added_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LibraryStore {
    pub items: Vec<WallpaperEntry>,
}

pub struct AppPaths {
    pub root: PathBuf,
    pub wallpapers: PathBuf,
    pub thumbs: PathBuf,
    pub frames: PathBuf,
    pub config_file: PathBuf,
    pub library_file: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let base = dirs::data_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let root = base.join("walle");
        let legacy_root = base.join("monolith");
        let wallpapers = root.join("wallpapers");
        let thumbs = root.join("thumbs");
        let frames = root.join("frames");
        let _ = fs::create_dir_all(&wallpapers);
        let _ = fs::create_dir_all(&thumbs);
        let _ = fs::create_dir_all(&frames);

        let config_file = root.join("config.json");
        let library_file = root.join("library.json");

        // Migrate existing monolith config/library once if walle has no data yet
        if !config_file.exists() && legacy_root.join("config.json").exists() {
            if let Ok(raw) = fs::read_to_string(legacy_root.join("config.json")) {
                if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&raw) {
                    cfg.accent = "auto".to_string();
                    save_config(&config_file, &cfg);
                }
            }
        }
        if !library_file.exists() && legacy_root.join("library.json").exists() {
            for sub in ["wallpapers", "thumbs", "frames"] {
                let src_dir = legacy_root.join(sub);
                let dst_dir = root.join(sub);
                if let Ok(entries) = fs::read_dir(&src_dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_file() {
                            if let Some(name) = p.file_name() {
                                let _ = fs::copy(&p, dst_dir.join(name));
                            }
                        }
                    }
                }
            }
            if let Ok(raw) = fs::read_to_string(legacy_root.join("library.json")) {
                let migrated = raw.replace(
                    &legacy_root.to_string_lossy().replace('\\', "\\\\"),
                    &root.to_string_lossy().replace('\\', "\\\\"),
                );
                let _ = fs::write(&library_file, migrated);
            }
        }

        Self {
            config_file,
            library_file,
            root,
            wallpapers,
            thumbs,
            frames,
        }
    }
}

pub fn load_config(path: &Path) -> AppConfig {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => AppConfig::default(),
    }
}

// Write to a sibling temp file then rename, so a crash mid-write never leaves a
// truncated JSON file that would silently reset settings on next launch.
fn write_atomic(path: &Path, contents: &str) {
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, contents).is_ok() && fs::rename(&tmp, path).is_err() {
        let _ = fs::write(path, contents);
        let _ = fs::remove_file(&tmp);
    }
}

pub fn save_config(path: &Path, cfg: &AppConfig) {
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        write_atomic(path, &json);
    }
}

pub fn load_library(path: &Path) -> LibraryStore {
    let mut store: LibraryStore = match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => LibraryStore::default(),
    };
    store.items.retain(|item| Path::new(&item.path).exists());
    store
}

pub fn save_library(path: &Path, store: &LibraryStore) {
    if let Ok(json) = serde_json::to_string_pretty(store) {
        write_atomic(path, &json);
    }
}

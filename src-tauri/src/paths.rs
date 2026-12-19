use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub custom_export_dir: Option<String>,
    pub auto_copy_clipboard: bool,
    pub loop_selection: bool,
    pub default_export_mode: String,      // "lossless" | "compress"
    pub default_compress_preset: String,  // "limit_25mb" | "limit_50mb" | "limit_100mb" | "quality_1080p" | "quality_720p"
    pub prefer_nvenc: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            custom_export_dir: None,
            auto_copy_clipboard: true,
            loop_selection: true,
            default_export_mode: "lossless".to_string(),
            default_compress_preset: "limit_25mb".to_string(),
            prefer_nvenc: true,
        }
    }
}

pub fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir());
    base.join("QuickVideoSlicer").join("config.json")
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => AppConfig::default(),
    }
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建配置目录: {e}"))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化配置失败: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("保存配置失败: {e}"))
}

/// Search common candidate locations for bundled binaries (ffmpeg.exe, ffprobe.exe, libmpv-2.dll)
pub fn find_binary(name: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join("bin").join(name));
            candidates.push(exe_dir.join(name));
            candidates.push(exe_dir.join("resources").join("bin").join(name));
            // In `cargo run` / `tauri dev`, exe is at `src-tauri/target/debug/quick-video-slicer.exe`
            if let Some(target_dir) = exe_dir.parent() {
                if let Some(src_tauri_dir) = target_dir.parent() {
                    candidates.push(src_tauri_dir.join("bin").join(name));
                }
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("bin").join(name));
        candidates.push(cwd.join("src-tauri").join("bin").join(name));
    }

    for path in candidates {
        if path.is_file() {
            return Some(path);
        }
    }

    // Fallback: search PATH
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

pub fn is_supported_video_file(path: &str) -> bool {
    let lower = path.to_lowercase();
    const EXTS: &[&str] = &[
        ".mp4", ".mkv", ".mov", ".avi", ".webm", ".flv", ".ts", ".m4v", ".wmv", ".mts", ".m2ts",
    ];
    EXTS.iter().any(|ext| lower.ends_with(ext))
}

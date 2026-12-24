mod media;
mod mpv_player;
mod paths;
mod windows_integration;

use media::{
    ExportRequest, ExportResult, MultiExportRequest, MultiExportResult, ThumbnailFrame, VideoInfo,
};
use mpv_player::{MpvManager, MpvStatus};
use paths::{is_supported_video_file, load_config, save_config, AppConfig};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use windows_integration::ContextMenuStatus;

struct AppState {
    initial_file: Mutex<Option<String>>,
    mpv: MpvManager,
    export_cancel: Arc<AtomicBool>,
}

fn extract_video_arg(args: &[String]) -> Option<String> {
    for arg in args.iter().skip(1) {
        if arg.starts_with('-') {
            continue;
        }
        let cleaned = arg.trim_matches('"');
        if std::path::Path::new(cleaned).is_file() && is_supported_video_file(cleaned) {
            return Some(cleaned.to_string());
        }
    }
    None
}

#[tauri::command]
fn get_initial_file(state: State<'_, AppState>) -> Option<String> {
    state.initial_file.lock().unwrap().take()
}

#[tauri::command]
fn get_config() -> AppConfig {
    load_config()
}

#[tauri::command]
fn update_config(config: AppConfig) -> Result<(), String> {
    save_config(&config)
}

#[tauri::command]
async fn probe_video(path: String) -> Result<VideoInfo, String> {
    tauri::async_runtime::spawn_blocking(move || media::probe_video(&path))
        .await
        .map_err(|e| format!("任务执行异常: {e}"))?
}

#[tauri::command]
async fn generate_thumbnails(
    path: String,
    duration: f64,
    count: usize,
) -> Result<Vec<ThumbnailFrame>, String> {
    tauri::async_runtime::spawn_blocking(move || media::generate_thumbnails(&path, duration, count))
        .await
        .map_err(|e| format!("生成缩略图异常: {e}"))?
}

#[tauri::command]
async fn export_clip(
    app: AppHandle,
    state: State<'_, AppState>,
    request: ExportRequest,
) -> Result<ExportResult, String> {
    let cancel_flag = state.export_cancel.clone();
    tauri::async_runtime::spawn_blocking(move || media::export_clip(&app, &request, &cancel_flag))
        .await
        .map_err(|e| format!("导出任务异常: {e}"))?
}

#[tauri::command]
async fn export_multi_clips(
    app: AppHandle,
    state: State<'_, AppState>,
    request: MultiExportRequest,
) -> Result<MultiExportResult, String> {
    let cancel_flag = state.export_cancel.clone();
    tauri::async_runtime::spawn_blocking(move || {
        media::export_multi_clips(&app, &request, &cancel_flag)
    })
    .await
    .map_err(|e| format!("多段导出任务异常: {e}"))?
}

#[tauri::command]
fn cancel_export(state: State<'_, AppState>) {
    state.export_cancel.store(true, Ordering::Relaxed);
}

#[tauri::command]
fn mpv_init(app: AppHandle, state: State<'_, AppState>) -> MpvStatus {
    if let Some(window) = app.get_webview_window("main") {
        state.mpv.init(&app, &window)
    } else {
        MpvStatus {
            available: false,
            initialized: false,
            message: "未找到主窗口".to_string(),
        }
    }
}

#[tauri::command]
fn mpv_set_bounds(
    app: AppHandle,
    state: State<'_, AppState>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    visible: bool,
) {
    if let Some(window) = app.get_webview_window("main") {
        state.mpv.set_bounds(&window, x, y, width, height, visible);
    }
}

#[tauri::command]
fn mpv_load_file(
    state: State<'_, AppState>,
    path: String,
    audio_mode: String,
    audio_track_count: usize,
) -> Result<(), String> {
    state.mpv.load_file(&path, &audio_mode, audio_track_count)
}

#[tauri::command]
fn mpv_set_audio_mode(
    state: State<'_, AppState>,
    audio_mode: String,
    audio_track_count: usize,
) -> Result<(), String> {
    state.mpv.set_audio_mode(&audio_mode, audio_track_count)
}

#[tauri::command]
fn mpv_set_pause(state: State<'_, AppState>, paused: bool) -> Result<(), String> {
    state.mpv.set_pause(paused)
}

#[tauri::command]
fn mpv_seek(state: State<'_, AppState>, seconds: f64, exact: bool) -> Result<(), String> {
    state.mpv.seek(seconds, exact)
}

#[tauri::command]
fn mpv_frame_step(state: State<'_, AppState>, forward: bool) -> Result<(), String> {
    state.mpv.frame_step(forward)
}

#[tauri::command]
fn mpv_set_volume(state: State<'_, AppState>, volume: f64) -> Result<(), String> {
    state.mpv.set_volume(volume)
}

#[tauri::command]
fn mpv_set_mute(state: State<'_, AppState>, muted: bool) -> Result<(), String> {
    state.mpv.set_mute(muted)
}

#[tauri::command]
fn copy_file_to_clipboard(path: String) -> Result<(), String> {
    windows_integration::copy_file_to_clipboard(&path)
}

#[tauri::command]
fn copy_files_to_clipboard(paths: Vec<String>) -> Result<(), String> {
    windows_integration::copy_files_to_clipboard(&paths)
}

#[tauri::command]
fn reveal_in_explorer(path: String) -> Result<(), String> {
    windows_integration::reveal_in_explorer(&path)
}

#[tauri::command]
fn get_context_menu_status() -> ContextMenuStatus {
    windows_integration::get_context_menu_status()
}

#[tauri::command]
fn install_classic_context_menu() -> Result<ContextMenuStatus, String> {
    windows_integration::install_classic_context_menu()
}

#[tauri::command]
fn uninstall_classic_context_menu() -> Result<ContextMenuStatus, String> {
    windows_integration::uninstall_classic_context_menu()
}

#[tauri::command]
async fn install_win11_modern_context_menu() -> Result<ContextMenuStatus, String> {
    tauri::async_runtime::spawn_blocking(|| windows_integration::run_win11_modern_script(true))
        .await
        .map_err(|e| format!("任务执行异常: {e}"))?
}

#[tauri::command]
async fn uninstall_win11_modern_context_menu() -> Result<ContextMenuStatus, String> {
    tauri::async_runtime::spawn_blocking(|| windows_integration::run_win11_modern_script(false))
        .await
        .map_err(|e| format!("任务执行异常: {e}"))?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let initial = extract_video_arg(&args);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
            if let Some(file) = extract_video_arg(&argv) {
                let _ = app.emit("app:open-file", file);
            }
        }))
        .manage(AppState {
            initial_file: Mutex::new(initial),
            mpv: MpvManager::new(),
            export_cancel: Arc::new(AtomicBool::new(false)),
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                let state = window.state::<AppState>();
                state.mpv.shutdown();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_file,
            get_config,
            update_config,
            probe_video,
            generate_thumbnails,
            export_clip,
            export_multi_clips,
            cancel_export,
            mpv_init,
            mpv_set_bounds,
            mpv_load_file,
            mpv_set_audio_mode,
            mpv_set_pause,
            mpv_seek,
            mpv_frame_step,
            mpv_set_volume,
            mpv_set_mute,
            copy_file_to_clipboard,
            copy_files_to_clipboard,
            reveal_in_explorer,
            get_context_menu_status,
            install_classic_context_menu,
            uninstall_classic_context_menu,
            install_win11_modern_context_menu,
            uninstall_win11_modern_context_menu,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Quick Video Slicer");
}

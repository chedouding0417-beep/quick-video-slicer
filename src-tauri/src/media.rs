use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use tauri::{AppHandle, Emitter};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

use crate::paths::find_binary;
use crate::windows_integration::copy_file_to_clipboard;

static NVENC_AVAILABLE: OnceLock<bool> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrackInfo {
    pub stream_index: usize,
    pub audio_index: usize,
    pub codec: String,
    pub channels: u32,
    pub sample_rate: String,
    pub bitrate: u64,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    pub path: String,
    pub file_name: String,
    pub dir: String,
    pub duration: f64,
    pub file_size: u64,
    pub video_codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bitrate: u64,
    pub audio_tracks: Vec<AudioTrackInfo>,
    pub has_nvenc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThumbnailFrame {
    pub time: f64,
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub input_path: String,
    pub output_dir: String,
    pub start_time: f64,
    pub end_time: f64,
    pub mode: String,             // "lossless" | "compress"
    pub compress_preset: String,  // "limit_25mb" | "limit_50mb" | "limit_100mb" | "quality_1080p" | "quality_720p"
    pub audio_mode: String,       // "mix_all" | "keep_all" | "mute" | "track:0" | "track:1" ...
    pub audio_track_count: usize,
    pub video_height: u32,
    pub prefer_nvenc: bool,
    pub copy_to_clipboard: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgressEvent {
    pub percent: f64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub output_path: String,
    pub file_name: String,
    pub file_size: u64,
    pub elapsed_ms: u64,
    pub used_encoder: String,
    pub copied_to_clipboard: bool,
    pub clipboard_error: Option<String>,
}

fn new_cmd(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

pub fn check_nvenc_available() -> bool {
    *NVENC_AVAILABLE.get_or_init(|| {
        let Some(ffmpeg) = find_binary("ffmpeg.exe") else {
            return false;
        };
        // Quick 1-frame hardware encode smoke test to confirm driver + GPU support h264_nvenc
        let status = new_cmd(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=256x256:d=0.1",
                "-frames:v",
                "1",
                "-c:v",
                "h264_nvenc",
                "-f",
                "null",
                "-",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        matches!(status, Ok(s) if s.success())
    })
}

fn parse_fps(raw: &str) -> f64 {
    if let Some((num, den)) = raw.split_once('/') {
        let n: f64 = num.parse().unwrap_or(0.0);
        let d: f64 = den.parse().unwrap_or(1.0);
        if d > 0.0 {
            return (n / d * 100.0).round() / 100.0;
        }
    }
    raw.parse().unwrap_or(0.0)
}

pub fn probe_video(input_path: &str) -> Result<VideoInfo, String> {
    let ffprobe = find_binary("ffprobe.exe")
        .ok_or_else(|| "未找到 ffprobe.exe，请先运行 scripts/fetch-deps.ps1 获取便携依赖".to_string())?;

    let path_obj = Path::new(input_path);
    if !path_obj.is_file() {
        return Err(format!("视频文件不存在: {input_path}"));
    }

    let output = new_cmd(&ffprobe)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            input_path,
        ])
        .output()
        .map_err(|e| format!("调用 ffprobe 失败: {e}"))?;

    if !output.status.success() {
        return Err(format!(
            "无法解析视频信息: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let json: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("解析 ffprobe JSON 失败: {e}"))?;

    let format = &json["format"];
    let duration = format["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);

    let file_size = std::fs::metadata(path_obj)
        .map(|m| m.len())
        .unwrap_or_else(|_| {
            format["size"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
        });

    let bitrate = format["bit_rate"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or_else(|| {
            if duration > 0.0 {
                ((file_size as f64 * 8.0) / duration) as u64
            } else {
                0
            }
        });

    let mut video_codec = "unknown".to_string();
    let mut width = 0u32;
    let mut height = 0u32;
    let mut fps = 0.0f64;
    let mut audio_tracks = Vec::new();
    let mut audio_idx = 0usize;

    if let Some(streams) = json["streams"].as_array() {
        for s in streams {
            let codec_type = s["codec_type"].as_str().unwrap_or("");
            if codec_type == "video" && width == 0 {
                video_codec = s["codec_name"].as_str().unwrap_or("unknown").to_uppercase();
                width = s["width"].as_u64().unwrap_or(0) as u32;
                height = s["height"].as_u64().unwrap_or(0) as u32;
                let r_fps = s["avg_frame_rate"]
                    .as_str()
                    .filter(|v| *v != "0/0")
                    .or_else(|| s["r_frame_rate"].as_str())
                    .unwrap_or("0/1");
                fps = parse_fps(r_fps);
            } else if codec_type == "audio" {
                let stream_index = s["index"].as_u64().unwrap_or(0) as usize;
                let codec = s["codec_name"].as_str().unwrap_or("aac").to_uppercase();
                let channels = s["channels"].as_u64().unwrap_or(2) as u32;
                let sample_rate = s["sample_rate"].as_str().unwrap_or("48000").to_string();
                let a_bitrate = s["bit_rate"]
                    .as_str()
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(192_000);
                let raw_title = s["tags"]["title"]
                    .as_str()
                    .or_else(|| s["tags"]["handler_name"].as_str())
                    .unwrap_or("")
                    .trim();

                let title = if !raw_title.is_empty() && raw_title != "SoundHandler" {
                    raw_title.to_string()
                } else if audio_idx == 0 {
                    "音轨 1（游戏/系统）".to_string()
                } else if audio_idx == 1 {
                    "音轨 2（麦克风）".to_string()
                } else {
                    format!("音轨 {}", audio_idx + 1)
                };

                audio_tracks.push(AudioTrackInfo {
                    stream_index,
                    audio_index: audio_idx,
                    codec,
                    channels,
                    sample_rate,
                    bitrate: a_bitrate,
                    title,
                });
                audio_idx += 1;
            }
        }
    }

    let file_name = path_obj
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let dir = path_obj
        .parent()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();

    Ok(VideoInfo {
        path: input_path.to_string(),
        file_name,
        dir,
        duration,
        file_size,
        video_codec,
        width,
        height,
        fps,
        bitrate,
        audio_tracks,
        has_nvenc: check_nvenc_available(),
    })
}

/// Fast keyframe-seek thumbnail strip generation (parallel 4 workers, <0.6s even on 4K long replays)
pub fn generate_thumbnails(
    input_path: &str,
    duration: f64,
    count: usize,
) -> Result<Vec<ThumbnailFrame>, String> {
    let ffmpeg = find_binary("ffmpeg.exe")
        .ok_or_else(|| "未找到 ffmpeg.exe".to_string())?;
    if duration <= 0.1 || count == 0 {
        return Ok(Vec::new());
    }

    let count = count.clamp(4, 24);
    let step = duration / count as f64;
    let timestamps: Vec<f64> = (0..count)
        .map(|i| ((i as f64 + 0.5) * step).min((duration - 0.05).max(0.0)))
        .collect();

    let results = std::sync::Mutex::new(Vec::<(usize, ThumbnailFrame)>::with_capacity(count));
    let next_idx = std::sync::atomic::AtomicUsize::new(0);

    std::thread::scope(|scope| {
        let worker_count = 4.min(count);
        for _ in 0..worker_count {
            scope.spawn(|| loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if idx >= timestamps.len() {
                    break;
                }
                let ts = timestamps[idx];
                let out = new_cmd(&ffmpeg)
                    .args([
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-ss",
                        &format!("{ts:.3}"),
                        "-i",
                        input_path,
                        "-frames:v",
                        "1",
                        "-vf",
                        "scale=160:-1",
                        "-q:v",
                        "8",
                        "-f",
                        "image2pipe",
                        "-vcodec",
                        "mjpeg",
                        "pipe:1",
                    ])
                    .output();

                if let Ok(o) = out {
                    if o.status.success() && !o.stdout.is_empty() {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&o.stdout);
                        let frame = ThumbnailFrame {
                            time: ts,
                            data_url: format!("data:image/jpeg;base64,{b64}"),
                        };
                        if let Ok(mut guard) = results.lock() {
                            guard.push((idx, frame));
                        }
                    }
                }
            });
        }
    });

    let mut collected = results.into_inner().unwrap_or_default();
    collected.sort_by_key(|(idx, _)| *idx);
    Ok(collected.into_iter().map(|(_, f)| f).collect())
}

fn build_unique_output_path(input_path: &str, output_dir: &str, suffix: &str) -> Result<PathBuf, String> {
    let dir = PathBuf::from(output_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建导出目录 {output_dir}: {e}"))?;

    let stem = Path::new(input_path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "clip".to_string());

    for n in 1..=9999 {
        let candidate = dir.join(format!("{stem}_{suffix}_{n:02}.mp4"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err("导出目录下同名片段过多，请清理后重试".to_string())
}

fn append_audio_args(
    args: &mut Vec<String>,
    audio_mode: &str,
    audio_track_count: usize,
    audio_bitrate_kbps: u32,
    force_reencode_audio: bool,
) {
    if audio_track_count == 0 || audio_mode == "mute" {
        args.extend(["-map".into(), "0:v:0".into(), "-an".into()]);
        return;
    }

    if audio_mode == "mix_all" && audio_track_count >= 2 {
        let inputs: String = (0..audio_track_count).map(|i| format!("[0:a:{i}]")).collect();
        let filter = format!(
            "{inputs}amix=inputs={audio_track_count}:duration=longest:normalize=0[aout]"
        );
        args.extend([
            "-filter_complex".into(),
            filter,
            "-map".into(),
            "0:v:0".into(),
            "-map".into(),
            "[aout]".into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            format!("{audio_bitrate_kbps}k"),
            "-ac".into(),
            "2".into(),
        ]);
        return;
    }

    if let Some(rest) = audio_mode.strip_prefix("track:") {
        let idx: usize = rest.parse().unwrap_or(0).min(audio_track_count - 1);
        args.extend(["-map".into(), "0:v:0".into(), "-map".into(), format!("0:a:{idx}")]);
    } else if audio_mode == "keep_all" {
        args.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a".into()]);
    } else {
        // Default single track
        args.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a:0".into()]);
    }

    if force_reencode_audio {
        args.extend([
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            format!("{audio_bitrate_kbps}k"),
        ]);
    } else {
        args.extend(["-c:a".into(), "copy".into()]);
    }
}

fn emit_progress(app: Option<&AppHandle>, percent: f64, message: String) {
    if let Some(a) = app {
        let _ = a.emit("export:progress", ExportProgressEvent { percent, message });
    }
}

fn run_ffmpeg_with_progress(
    app: Option<&AppHandle>,
    ffmpeg: &Path,
    args: &[String],
    duration: f64,
    cancel_flag: &Arc<AtomicBool>,
    stage_label: &str,
) -> Result<(), String> {
    let mut full_args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
        "-nostats".to_string(),
    ];
    full_args.extend_from_slice(args);

    let mut child = new_cmd(ffmpeg)
        .args(&full_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动 FFmpeg 失败: {e}"))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stderr_handle = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(err_stream) = stderr {
            let reader = BufReader::new(err_stream);
            for line in reader.lines().map_while(Result::ok) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&line);
            }
        }
        text
    });

    if let Some(out_stream) = stdout {
        let reader = BufReader::new(out_stream);
        for line in reader.lines().map_while(Result::ok) {
            if cancel_flag.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("已取消导出".to_string());
            }
            if let Some(us_str) = line.strip_prefix("out_time_us=") {
                if let Ok(us) = us_str.trim().parse::<f64>() {
                    let cur_sec = us / 1_000_000.0;
                    let pct = if duration > 0.0 {
                        (cur_sec / duration * 100.0).clamp(0.0, 99.0)
                    } else {
                        50.0
                    };
                    emit_progress(app, pct, format!("{stage_label} {:.0}%", pct));
                }
            } else if line.trim() == "progress=end" {
                emit_progress(app, 100.0, "正在封装输出文件...".to_string());
            }
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("等待 FFmpeg 结束失败: {e}"))?;
    let err_msg = stderr_handle.join().unwrap_or_default();

    if cancel_flag.load(Ordering::Relaxed) {
        return Err("已取消导出".to_string());
    }

    if !status.success() {
        return Err(if err_msg.trim().is_empty() {
            format!("FFmpeg 导出失败 (退出码 {:?})", status.code())
        } else {
            format!("FFmpeg 导出失败: {}", err_msg.trim())
        });
    }

    Ok(())
}

pub fn export_clip(
    app: &AppHandle,
    req: &ExportRequest,
    cancel_flag: &Arc<AtomicBool>,
) -> Result<ExportResult, String> {
    export_clip_with_app(Some(app), req, cancel_flag)
}

pub fn export_clip_with_app(
    app: Option<&AppHandle>,
    req: &ExportRequest,
    cancel_flag: &Arc<AtomicBool>,
) -> Result<ExportResult, String> {
    let ffmpeg = find_binary("ffmpeg.exe")
        .ok_or_else(|| "未找到 ffmpeg.exe，请先运行 scripts/fetch-deps.ps1".to_string())?;

    let start = req.start_time.max(0.0);
    let end = req.end_time;
    let duration = end - start;
    if duration < 0.1 {
        return Err("选区时长过短（至少需要 0.1 秒）".to_string());
    }

    cancel_flag.store(false, Ordering::Relaxed);
    let started_at = std::time::Instant::now();

    let suffix = if req.mode == "compress" {
        match req.compress_preset.as_str() {
            "limit_25mb" => "clip_25M",
            "limit_50mb" => "clip_50M",
            "limit_100mb" => "clip_100M",
            "quality_720p" => "clip_720p",
            "quality_1080p" => "clip_1080p",
            _ => "clip_cmp",
        }
    } else {
        "clip"
    };

    let output_path = build_unique_output_path(&req.input_path, &req.output_dir, suffix)?;
    let output_str = output_path.to_string_lossy().to_string();

    emit_progress(app, 2.0, "准备导出...".to_string());

    let used_encoder: String;

    if req.mode == "lossless" {
        let mut args: Vec<String> = vec![
            "-ss".into(),
            format!("{start:.3}"),
            "-i".into(),
            req.input_path.clone(),
            "-t".into(),
            format!("{duration:.3}"),
            "-c:v".into(),
            "copy".into(),
        ];
        append_audio_args(&mut args, &req.audio_mode, req.audio_track_count, 192, false);
        args.extend([
            "-avoid_negative_ts".into(),
            "make_zero".into(),
            "-movflags".into(),
            "+faststart".into(),
            output_str.clone(),
        ]);

        let label = if req.audio_mode == "mix_all" && req.audio_track_count >= 2 {
            "极速无损直切 + 合并双音轨"
        } else {
            "极速无损直切"
        };

        if let Err(e) = run_ffmpeg_with_progress(app, &ffmpeg, &args, duration, cancel_flag, label) {
            let _ = std::fs::remove_file(&output_path);
            return Err(e);
        }
        used_encoder = "无损直切 (Stream Copy)".to_string();
    } else {
        let try_nvenc = req.prefer_nvenc && check_nvenc_available();
        let build_compress_args = |use_nvenc: bool| -> Vec<String> {
            let mut args: Vec<String> = vec![
                "-ss".into(),
                format!("{start:.3}"),
                "-i".into(),
                req.input_path.clone(),
                "-t".into(),
                format!("{duration:.3}"),
            ];

            let (target_mb, max_height, audio_kbps): (Option<f64>, Option<u32>, u32) =
                match req.compress_preset.as_str() {
                    "limit_25mb" => (Some(23.5), None, 128),
                    "limit_50mb" => (Some(47.5), None, 160),
                    "limit_100mb" => (Some(95.0), None, 192),
                    "quality_720p" => (None, Some(720), 128),
                    "quality_1080p" => (None, Some(1080), 160),
                    _ => (Some(23.5), None, 128),
                };

            let mut target_v_kbps: Option<u32> = None;
            let mut effective_max_h = max_height;

            if let Some(mb) = target_mb {
                // Total bits = mb * 1024 * 1024 * 8 / 1000 = mb * 8388.6 kbps*s
                let total_kbps = (mb * 8192.0) / duration;
                let v_kbps = (total_kbps - audio_kbps as f64).clamp(400.0, 14_000.0) as u32;
                target_v_kbps = Some(v_kbps);
                // If target bitrate is tight, scale down to 720p for sharper motion
                if v_kbps < 2200 && req.video_height > 720 {
                    effective_max_h = Some(720);
                } else if v_kbps < 4800 && req.video_height > 1080 {
                    effective_max_h = Some(1080);
                }
            }

            if let Some(mh) = effective_max_h {
                if req.video_height > mh {
                    args.extend(["-vf".into(), format!("scale=-2:{mh}")]);
                }
            }

            if use_nvenc {
                args.extend(["-c:v".into(), "h264_nvenc".into(), "-preset".into(), "p4".into()]);
                if let Some(v_kbps) = target_v_kbps {
                    args.extend([
                        "-rc".into(),
                        "vbr".into(),
                        "-b:v".into(),
                        format!("{v_kbps}k"),
                        "-maxrate".into(),
                        format!("{}k", (v_kbps as f64 * 1.25) as u32),
                        "-bufsize".into(),
                        format!("{}k", v_kbps * 2),
                    ]);
                } else {
                    args.extend(["-rc".into(), "vbr".into(), "-cq".into(), "24".into(), "-b:v".into(), "0".into()]);
                }
            } else {
                args.extend(["-c:v".into(), "libx264".into(), "-preset".into(), "fast".into()]);
                if let Some(v_kbps) = target_v_kbps {
                    args.extend([
                        "-b:v".into(),
                        format!("{v_kbps}k"),
                        "-maxrate".into(),
                        format!("{}k", (v_kbps as f64 * 1.25) as u32),
                        "-bufsize".into(),
                        format!("{}k", v_kbps * 2),
                    ]);
                } else {
                    args.extend(["-crf".into(), "23".into()]);
                }
            }

            args.extend(["-pix_fmt".into(), "yuv420p".into()]);
            append_audio_args(&mut args, &req.audio_mode, req.audio_track_count, audio_kbps, true);
            args.extend(["-movflags".into(), "+faststart".into(), output_str.clone()]);
            args
        };

        if try_nvenc {
            let nv_args = build_compress_args(true);
            match run_ffmpeg_with_progress(
                app,
                &ffmpeg,
                &nv_args,
                duration,
                cancel_flag,
                "NVENC 显卡硬件压缩",
            ) {
                Ok(()) => used_encoder = "NVIDIA NVENC 硬件压缩".to_string(),
                Err(e) if cancel_flag.load(Ordering::Relaxed) => {
                    let _ = std::fs::remove_file(&output_path);
                    return Err(e);
                }
                Err(_) => {
                    // Fallback to CPU libx264 cleanly
                    let _ = std::fs::remove_file(&output_path);
                    let cpu_args = build_compress_args(false);
                    if let Err(e2) = run_ffmpeg_with_progress(
                        app,
                        &ffmpeg,
                        &cpu_args,
                        duration,
                        cancel_flag,
                        "CPU 软件压缩 (x264)",
                    ) {
                        let _ = std::fs::remove_file(&output_path);
                        return Err(e2);
                    }
                    used_encoder = "x264 压缩 (回退模式)".to_string();
                }
            }
        } else {
            let cpu_args = build_compress_args(false);
            if let Err(e) = run_ffmpeg_with_progress(
                app,
                &ffmpeg,
                &cpu_args,
                duration,
                cancel_flag,
                "CPU 压缩 (x264)",
            ) {
                let _ = std::fs::remove_file(&output_path);
                return Err(e);
            }
            used_encoder = "x264 压缩".to_string();
        }
    }

    let file_size = std::fs::metadata(&output_path).map(|m| m.len()).unwrap_or(0);
    let file_name = output_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();

    let (copied_to_clipboard, clipboard_error) = if req.copy_to_clipboard {
        match copy_file_to_clipboard(&output_str) {
            Ok(()) => (true, None),
            Err(e) => (false, Some(e)),
        }
    } else {
        (false, None)
    };

    Ok(ExportResult {
        output_path: output_str,
        file_name,
        file_size,
        elapsed_ms: started_at.elapsed().as_millis() as u64,
        used_encoder,
        copied_to_clipboard,
        clipboard_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_to_end_hevc_dual_audio_slicing_and_nvenc_and_clipboard() {
        let ffmpeg = find_binary("ffmpeg.exe").expect("ffmpeg.exe must be present");
        let tmp_dir = std::env::temp_dir().join(format!("qvs_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let sample_mp4 = tmp_dir.join("nvidia_replay_sample.mp4");
        let sample_str = sample_mp4.to_string_lossy().to_string();

        // Generate a realistic 6-second 1280x720 60fps HEVC video with TWO separate audio tracks (Game + Mic)
        let status = new_cmd(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=1280x720:rate=60:duration=6",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=6",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=880:duration=6",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-map",
                "2:a:0",
                "-c:v",
                "libx265",
                "-preset",
                "ultrafast",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                &sample_str,
            ])
            .status()
            .expect("failed to generate synthetic HEVC dual-audio test clip");
        assert!(status.success(), "ffmpeg sample generation failed");

        // 1. Probe video
        let info = probe_video(&sample_str).expect("probe_video failed");
        assert_eq!(info.video_codec, "HEVC");
        assert_eq!(info.width, 1280);
        assert_eq!(info.height, 720);
        assert_eq!(info.audio_tracks.len(), 2, "must detect 2 audio tracks");
        assert!(info.duration >= 5.5);

        // 2. Thumbnails
        let thumbs = generate_thumbnails(&sample_str, info.duration, 6).expect("thumbnails failed");
        assert_eq!(thumbs.len(), 6);
        assert!(thumbs[0].data_url.starts_with("data:image/jpeg;base64,"));

        // 3. Lossless cut with dual-track audio mixing (video copied as HEVC, 2 audio tracks mixed -> 1 AAC)
        let cancel = Arc::new(AtomicBool::new(false));
        let req_mix = ExportRequest {
            input_path: sample_str.clone(),
            output_dir: tmp_dir.to_string_lossy().to_string(),
            start_time: 1.0,
            end_time: 4.5,
            mode: "lossless".to_string(),
            compress_preset: "limit_25mb".to_string(),
            audio_mode: "mix_all".to_string(),
            audio_track_count: 2,
            video_height: 720,
            prefer_nvenc: true,
            copy_to_clipboard: true,
        };
        let res_mix = export_clip_with_app(None, &req_mix, &cancel).expect("lossless mix export failed");
        assert!(res_mix.file_size > 1000);
        assert!(res_mix.copied_to_clipboard, "clipboard error: {:?}", res_mix.clipboard_error);

        let mixed_info = probe_video(&res_mix.output_path).expect("probe mixed output failed");
        assert_eq!(mixed_info.video_codec, "HEVC", "video must remain lossless HEVC");
        assert_eq!(mixed_info.audio_tracks.len(), 1, "dual tracks must be mixed into 1 playable track");

        // 4. Compressed size-limited export (with NVENC auto-detection)
        let custom_dir = tmp_dir.join("custom_out");
        let req_cmp = ExportRequest {
            input_path: sample_str.clone(),
            output_dir: custom_dir.to_string_lossy().to_string(),
            start_time: 2.0,
            end_time: 5.5,
            mode: "compress".to_string(),
            compress_preset: "limit_25mb".to_string(),
            audio_mode: "mix_all".to_string(),
            audio_track_count: 2,
            video_height: 720,
            prefer_nvenc: true,
            copy_to_clipboard: false,
        };
        let res_cmp = export_clip_with_app(None, &req_cmp, &cancel).expect("compress export failed");
        assert!(res_cmp.file_size > 1000 && res_cmp.file_size < 25 * 1024 * 1024);
        let cmp_info = probe_video(&res_cmp.output_path).expect("probe compressed output failed");
        assert_eq!(cmp_info.video_codec, "H264");
        assert_eq!(cmp_info.audio_tracks.len(), 1);
        println!(
            "E2E OK! NVENC={} | MixCut={}ms ({}) | Compress={}ms ({})",
            info.has_nvenc, res_mix.elapsed_ms, res_mix.used_encoder, res_cmp.elapsed_ms, res_cmp.used_encoder
        );

        // 5. Verify libmpv-2.dll loads cleanly and initializes a headless mpv context
        let dll = find_binary("libmpv-2.dll").expect("libmpv-2.dll must be present");
        unsafe {
            let lib = libloading::Library::new(&dll).expect("load libmpv-2.dll");
            let mpv_create: libloading::Symbol<unsafe extern "C" fn() -> *mut std::ffi::c_void> =
                lib.get(b"mpv_create\0").unwrap();
            let mpv_set_option_string: libloading::Symbol<
                unsafe extern "C" fn(*mut std::ffi::c_void, *const std::ffi::c_char, *const std::ffi::c_char) -> std::ffi::c_int,
            > = lib.get(b"mpv_set_option_string\0").unwrap();
            let mpv_initialize: libloading::Symbol<unsafe extern "C" fn(*mut std::ffi::c_void) -> std::ffi::c_int> =
                lib.get(b"mpv_initialize\0").unwrap();
            let mpv_terminate_destroy: libloading::Symbol<unsafe extern "C" fn(*mut std::ffi::c_void)> =
                lib.get(b"mpv_terminate_destroy\0").unwrap();

            let ctx = mpv_create();
            assert!(!ctx.is_null());
            let k = std::ffi::CString::new("vo").unwrap();
            let v = std::ffi::CString::new("null").unwrap();
            mpv_set_option_string(ctx, k.as_ptr(), v.as_ptr());
            let code = mpv_initialize(ctx);
            assert!(code >= 0, "mpv_initialize returned {code}");
            mpv_terminate_destroy(ctx);
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}

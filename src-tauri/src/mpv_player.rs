use libloading::Library;
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use crate::paths::find_binary;

// libmpv ABI v2 constants (from mpv/client.h)
const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_FILE_LOADED: c_int = 8;
const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

const PROP_TIME_POS: u64 = 1;
const PROP_DURATION: u64 = 2;
const PROP_PAUSE: u64 = 3;
const PROP_EOF: u64 = 4;

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

type FnMpvCreate = unsafe extern "C" fn() -> *mut c_void;
type FnMpvInitialize = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMpvTerminateDestroy = unsafe extern "C" fn(*mut c_void);
type FnMpvSetOption = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
type FnMpvSetOptionString =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnMpvCommand = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
type FnMpvSetProperty =
    unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
type FnMpvSetPropertyString =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnMpvObserveProperty =
    unsafe extern "C" fn(*mut c_void, u64, *const c_char, c_int) -> c_int;
type FnMpvWaitEvent = unsafe extern "C" fn(*mut c_void, f64) -> *mut MpvEvent;
type FnMpvWakeup = unsafe extern "C" fn(*mut c_void);

struct MpvApi {
    _lib: Library,
    create: FnMpvCreate,
    initialize: FnMpvInitialize,
    terminate_destroy: FnMpvTerminateDestroy,
    set_option: FnMpvSetOption,
    set_option_string: FnMpvSetOptionString,
    command: FnMpvCommand,
    set_property: FnMpvSetProperty,
    set_property_string: FnMpvSetPropertyString,
    observe_property: FnMpvObserveProperty,
    wait_event: FnMpvWaitEvent,
    wakeup: FnMpvWakeup,
}

unsafe impl Send for MpvApi {}
unsafe impl Sync for MpvApi {}

impl MpvApi {
    fn load() -> Result<Arc<Self>, String> {
        let dll_path = find_binary("libmpv-2.dll")
            .ok_or_else(|| "未找到 libmpv-2.dll（将回退至内置浏览器播放）".to_string())?;

        unsafe {
            let lib = Library::new(&dll_path)
                .map_err(|e| format!("加载 {} 失败: {e}", dll_path.display()))?;

            let create = *lib.get::<FnMpvCreate>(b"mpv_create\0").map_err(|e| e.to_string())?;
            let initialize = *lib.get::<FnMpvInitialize>(b"mpv_initialize\0").map_err(|e| e.to_string())?;
            let terminate_destroy = *lib
                .get::<FnMpvTerminateDestroy>(b"mpv_terminate_destroy\0")
                .map_err(|e| e.to_string())?;
            let set_option = *lib.get::<FnMpvSetOption>(b"mpv_set_option\0").map_err(|e| e.to_string())?;
            let set_option_string = *lib
                .get::<FnMpvSetOptionString>(b"mpv_set_option_string\0")
                .map_err(|e| e.to_string())?;
            let command = *lib.get::<FnMpvCommand>(b"mpv_command\0").map_err(|e| e.to_string())?;
            let set_property = *lib
                .get::<FnMpvSetProperty>(b"mpv_set_property\0")
                .map_err(|e| e.to_string())?;
            let set_property_string = *lib
                .get::<FnMpvSetPropertyString>(b"mpv_set_property_string\0")
                .map_err(|e| e.to_string())?;
            let observe_property = *lib
                .get::<FnMpvObserveProperty>(b"mpv_observe_property\0")
                .map_err(|e| e.to_string())?;
            let wait_event = *lib.get::<FnMpvWaitEvent>(b"mpv_wait_event\0").map_err(|e| e.to_string())?;
            let wakeup = *lib.get::<FnMpvWakeup>(b"mpv_wakeup\0").map_err(|e| e.to_string())?;

            Ok(Arc::new(Self {
                _lib: lib,
                create,
                initialize,
                terminate_destroy,
                set_option,
                set_option_string,
                command,
                set_property,
                set_property_string,
                observe_property,
                wait_event,
                wakeup,
            }))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerStateEvent {
    pub current_time: f64,
    pub duration: f64,
    pub paused: bool,
    pub eof: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MpvStatus {
    pub available: bool,
    pub initialized: bool,
    pub message: String,
}

static CLICK_APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();
static HOST_HWND_GLOBAL: AtomicIsize = AtomicIsize::new(0);
static PARENT_HWND_GLOBAL: AtomicIsize = AtomicIsize::new(0);

#[cfg(windows)]
unsafe extern "system" fn mpv_host_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, PAINTSTRUCT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, MA_NOACTIVATE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE,
        WM_PAINT, WM_PARENTNOTIFY,
    };

    match msg {
        WM_MOUSEACTIVATE => {
            // Never steal keyboard focus from the WebView2 UI when clicking the video
            LRESULT(MA_NOACTIVATE as isize)
        }
        WM_LBUTTONDOWN => {
            if let Some(app) = CLICK_APP_HANDLE.get() {
                let _ = app.emit("mpv:clicked", ());
            }
            LRESULT(0)
        }
        WM_PARENTNOTIFY => {
            let low = (wparam.0 & 0xFFFF) as u32;
            if low == WM_LBUTTONDOWN {
                if let Some(app) = CLICK_APP_HANDLE.get() {
                    let _ = app.emit("mpv:clicked", ());
                    // Keep focus on main window so keyboard shortcuts keep working
                    if let Some(win) = app.get_webview_window("main") {
                        let _ = win.set_focus();
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_ERASEBKGND => {
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            // Matte dark stage matching #141414 -> BGR 0x00141414
            let brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00141414));
            FillRect(hdc, &ps.rcPaint, brush);
            let _ = DeleteObject(brush);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(windows)]
fn create_host_child_window(parent_hwnd: isize) -> Result<isize, String> {
    use windows::core::w;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, RegisterClassW, CS_DBLCLKS, HMENU, WINDOW_EX_STYLE, WNDCLASSW,
        WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    };

    unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW 失败: {e}"))?;
        let class_name = w!("QuickVideoSlicerMpvHost");

        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(mpv_host_wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("MpvHost"),
            WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            0,
            0,
            1,
            1,
            HWND(parent_hwnd as *mut c_void),
            HMENU(ptr::null_mut()),
            hinstance,
            None,
        )
        .map_err(|e| format!("创建视频宿主子窗口失败: {e}"))?;

        Ok(hwnd.0 as isize)
    }
}

struct MpvInstance {
    api: Arc<MpvApi>,
    handle: *mut c_void,
    host_hwnd: isize,
    running: Arc<AtomicBool>,
    event_thread: Option<std::thread::JoinHandle<()>>,
}

unsafe impl Send for MpvInstance {}
unsafe impl Sync for MpvInstance {}

pub struct MpvManager {
    inner: Mutex<Option<MpvInstance>>,
    init_error: Mutex<Option<String>>,
}

impl MpvManager {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
            init_error: Mutex::new(None),
        }
    }

    pub fn init(&self, app: &AppHandle, window: &WebviewWindow) -> MpvStatus {
        {
            let guard = self.inner.lock().unwrap();
            if guard.is_some() {
                return MpvStatus {
                    available: true,
                    initialized: true,
                    message: "libmpv 硬件解码引擎就绪".to_string(),
                };
            }
        }

        let _ = CLICK_APP_HANDLE.set(app.clone());

        let api = match MpvApi::load() {
            Ok(a) => a,
            Err(e) => {
                *self.init_error.lock().unwrap() = Some(e.clone());
                return MpvStatus {
                    available: false,
                    initialized: false,
                    message: e,
                };
            }
        };

        #[cfg(windows)]
        let parent_hwnd = match window.hwnd() {
            Ok(h) => h.0 as isize,
            Err(e) => {
                let msg = format!("无法获取主窗口句柄: {e}");
                *self.init_error.lock().unwrap() = Some(msg.clone());
                return MpvStatus {
                    available: false,
                    initialized: false,
                    message: msg,
                };
            }
        };

        #[cfg(not(windows))]
        let parent_hwnd: isize = 0;

        PARENT_HWND_GLOBAL.store(parent_hwnd, Ordering::Relaxed);

        // Create child HWND on the main UI thread
        #[cfg(windows)]
        let host_hwnd = {
            let (tx, rx) = std::sync::mpsc::channel();
            let res = window.run_on_main_thread(move || {
                let _ = tx.send(create_host_child_window(parent_hwnd));
            });
            if let Err(e) = res {
                let msg = format!("主线程调度失败: {e}");
                *self.init_error.lock().unwrap() = Some(msg.clone());
                return MpvStatus {
                    available: false,
                    initialized: false,
                    message: msg,
                };
            }
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ok(h)) => h,
                Ok(Err(e)) => {
                    *self.init_error.lock().unwrap() = Some(e.clone());
                    return MpvStatus {
                        available: false,
                        initialized: false,
                        message: e,
                    };
                }
                Err(_) => {
                    let msg = "创建视频宿主窗口超时".to_string();
                    *self.init_error.lock().unwrap() = Some(msg.clone());
                    return MpvStatus {
                        available: false,
                        initialized: false,
                        message: msg,
                    };
                }
            }
        };

        #[cfg(not(windows))]
        let host_hwnd: isize = 0;

        HOST_HWND_GLOBAL.store(host_hwnd, Ordering::Relaxed);

        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            let msg = "mpv_create 返回空句柄".to_string();
            *self.init_error.lock().unwrap() = Some(msg.clone());
            return MpvStatus {
                available: false,
                initialized: false,
                message: msg,
            };
        }

        // Configure libmpv before initialize
        let set_opt = |k: &str, v: &str| {
            let ck = CString::new(k).unwrap();
            let cv = CString::new(v).unwrap();
            unsafe { (api.set_option_string)(handle, ck.as_ptr(), cv.as_ptr()) };
        };

        unsafe {
            let mut wid: i64 = host_hwnd as i64;
            let ck = CString::new("wid").unwrap();
            (api.set_option)(
                handle,
                ck.as_ptr(),
                MPV_FORMAT_INT64,
                &mut wid as *mut i64 as *mut c_void,
            );
        }

        set_opt("vo", "gpu");
        set_opt("gpu-context", "d3d11");
        set_opt("hwdec", "auto-safe");
        set_opt("keep-open", "yes");
        set_opt("idle", "yes");
        set_opt("osc", "no");
        set_opt("osd-level", "0");
        set_opt("input-default-bindings", "no");
        set_opt("input-vo-keyboard", "no");
        set_opt("hr-seek", "yes");
        set_opt("hr-seek-framedrop", "no");
        set_opt("audio-file-auto", "no");
        set_opt("sub-auto", "no");
        set_opt("background-color", "#141414");

        let init_code = unsafe { (api.initialize)(handle) };
        if init_code < 0 {
            unsafe { (api.terminate_destroy)(handle) };
            let msg = format!("mpv_initialize 失败 (错误码 {init_code})");
            *self.init_error.lock().unwrap() = Some(msg.clone());
            return MpvStatus {
                available: false,
                initialized: false,
                message: msg,
            };
        }

        // Observe playback properties
        let observe = |name: &str, id: u64, fmt: c_int| {
            let cname = CString::new(name).unwrap();
            unsafe { (api.observe_property)(handle, id, cname.as_ptr(), fmt) };
        };
        observe("time-pos", PROP_TIME_POS, MPV_FORMAT_DOUBLE);
        observe("duration", PROP_DURATION, MPV_FORMAT_DOUBLE);
        observe("pause", PROP_PAUSE, MPV_FORMAT_FLAG);
        observe("eof-reached", PROP_EOF, MPV_FORMAT_FLAG);

        let running = Arc::new(AtomicBool::new(true));
        let running_clone = running.clone();
        let api_clone = api.clone();
        let app_clone = app.clone();
        let handle_addr = handle as usize;

        let event_thread = std::thread::spawn(move || {
            let mut state = PlayerStateEvent {
                current_time: 0.0,
                duration: 0.0,
                paused: true,
                eof: false,
            };
            let mut last_emit = Instant::now() - Duration::from_secs(1);

            while running_clone.load(Ordering::Relaxed) {
                let ev_ptr = unsafe { (api_clone.wait_event)(handle_addr as *mut c_void, 0.2) };
                if ev_ptr.is_null() {
                    continue;
                }
                let ev = unsafe { &*ev_ptr };
                match ev.event_id {
                    MPV_EVENT_NONE => {}
                    MPV_EVENT_SHUTDOWN => break,
                    MPV_EVENT_FILE_LOADED => {
                        let _ = app_clone.emit("mpv:loaded", ());
                        let _ = app_clone.emit("mpv:state", state.clone());
                        last_emit = Instant::now();
                    }
                    MPV_EVENT_PROPERTY_CHANGE => {
                        if !ev.data.is_null() {
                            let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
                            let mut force_emit = false;
                            match ev.reply_userdata {
                                PROP_TIME_POS => {
                                    if prop.format == MPV_FORMAT_DOUBLE && !prop.data.is_null() {
                                        state.current_time = unsafe { *(prop.data as *const f64) };
                                    }
                                }
                                PROP_DURATION => {
                                    if prop.format == MPV_FORMAT_DOUBLE && !prop.data.is_null() {
                                        state.duration = unsafe { *(prop.data as *const f64) };
                                        force_emit = true;
                                    }
                                }
                                PROP_PAUSE => {
                                    if prop.format == MPV_FORMAT_FLAG && !prop.data.is_null() {
                                        state.paused = unsafe { *(prop.data as *const c_int) } != 0;
                                        force_emit = true;
                                    }
                                }
                                PROP_EOF => {
                                    if prop.format == MPV_FORMAT_FLAG && !prop.data.is_null() {
                                        state.eof = unsafe { *(prop.data as *const c_int) } != 0;
                                        force_emit = true;
                                    }
                                }
                                _ => {}
                            }
                            if force_emit || last_emit.elapsed() >= Duration::from_millis(33) {
                                let _ = app_clone.emit("mpv:state", state.clone());
                                last_emit = Instant::now();
                            }
                        }
                    }
                    _ => {}
                }
            }
        });

        *self.inner.lock().unwrap() = Some(MpvInstance {
            api,
            handle,
            host_hwnd,
            running,
            event_thread: Some(event_thread),
        });

        MpvStatus {
            available: true,
            initialized: true,
            message: "libmpv 硬件解码引擎就绪 (支持 H.264 / HEVC / AV1 / 双音轨混音)".to_string(),
        }
    }

    pub fn set_bounds(&self, window: &WebviewWindow, x: i32, y: i32, w: i32, h: i32, visible: bool) {
        let host_hwnd = {
            let guard = self.inner.lock().unwrap();
            match guard.as_ref() {
                Some(inst) => inst.host_hwnd,
                None => return,
            }
        };

        #[cfg(windows)]
        let _ = window.run_on_main_thread(move || unsafe {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, ShowWindow, HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
            };

            let hwnd = HWND(host_hwnd as *mut c_void);
            if !visible || w <= 2 || h <= 2 {
                let _ = ShowWindow(hwnd, SW_HIDE);
            } else {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOP,
                    x,
                    y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        });
    }

    fn set_prop_str(inst: &MpvInstance, name: &str, value: &str) {
        if let (Ok(cn), Ok(cv)) = (CString::new(name), CString::new(value)) {
            unsafe { (inst.api.set_property_string)(inst.handle, cn.as_ptr(), cv.as_ptr()) };
        }
    }

    fn run_cmd(inst: &MpvInstance, args: &[&str]) -> Result<(), String> {
        let cstrings: Vec<CString> = args
            .iter()
            .map(|s| CString::new(*s).map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;
        let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        let code = unsafe { (inst.api.command)(inst.handle, ptrs.as_ptr()) };
        if code < 0 {
            Err(format!("mpv 命令 {:?} 失败 (错误码 {code})", args.first()))
        } else {
            Ok(())
        }
    }

    fn apply_audio_mode_locked(inst: &MpvInstance, audio_mode: &str, audio_track_count: usize) {
        if audio_track_count == 0 || audio_mode == "mute" {
            Self::set_prop_str(inst, "lavfi-complex", "");
            Self::set_prop_str(inst, "aid", "no");
            return;
        }

        if audio_mode == "mix_all" && audio_track_count >= 2 {
            // Mix all audio tracks live so user hears both game audio and mic!
            let inputs: String = (1..=audio_track_count)
                .map(|i| format!("[aid{i}]"))
                .collect();
            let graph = format!(
                "{inputs}amix=inputs={audio_track_count}:duration=longest:normalize=0[ao]"
            );
            Self::set_prop_str(inst, "aid", "no");
            Self::set_prop_str(inst, "lavfi-complex", &graph);
            return;
        }

        // Clear any active audio filtergraph first
        Self::set_prop_str(inst, "lavfi-complex", "");
        if let Some(rest) = audio_mode.strip_prefix("track:") {
            let idx: usize = rest.parse().unwrap_or(0).min(audio_track_count - 1);
            Self::set_prop_str(inst, "aid", &(idx + 1).to_string());
        } else {
            Self::set_prop_str(inst, "aid", "1");
        }
    }

    pub fn load_file(
        &self,
        path: &str,
        audio_mode: &str,
        audio_track_count: usize,
    ) -> Result<(), String> {
        let guard = self.inner.lock().unwrap();
        let inst = guard
            .as_ref()
            .ok_or_else(|| "libmpv 未初始化".to_string())?;

        // Reset audio filtergraph before loading so it applies cleanly on open
        Self::set_prop_str(inst, "lavfi-complex", "");
        Self::set_prop_str(inst, "pause", "no");
        Self::apply_audio_mode_locked(inst, audio_mode, audio_track_count);
        Self::run_cmd(inst, &["loadfile", path, "replace"])?;
        Ok(())
    }

    pub fn set_audio_mode(&self, audio_mode: &str, audio_track_count: usize) -> Result<(), String> {
        let guard = self.inner.lock().unwrap();
        let inst = guard
            .as_ref()
            .ok_or_else(|| "libmpv 未初始化".to_string())?;
        Self::apply_audio_mode_locked(inst, audio_mode, audio_track_count);
        Ok(())
    }

    pub fn set_pause(&self, paused: bool) -> Result<(), String> {
        let guard = self.inner.lock().unwrap();
        let inst = guard
            .as_ref()
            .ok_or_else(|| "libmpv 未初始化".to_string())?;
        let mut flag: c_int = if paused { 1 } else { 0 };
        let cname = CString::new("pause").unwrap();
        unsafe {
            (inst.api.set_property)(
                inst.handle,
                cname.as_ptr(),
                MPV_FORMAT_FLAG,
                &mut flag as *mut c_int as *mut c_void,
            );
        }
        Ok(())
    }

    pub fn seek(&self, seconds: f64, exact: bool) -> Result<(), String> {
        let guard = self.inner.lock().unwrap();
        let inst = guard
            .as_ref()
            .ok_or_else(|| "libmpv 未初始化".to_string())?;
        let ts = format!("{:.3}", seconds.max(0.0));
        let mode = if exact {
            "absolute+exact"
        } else {
            "absolute+keyframes"
        };
        Self::run_cmd(inst, &["seek", &ts, mode])
    }

    pub fn frame_step(&self, forward: bool) -> Result<(), String> {
        let guard = self.inner.lock().unwrap();
        let inst = guard
            .as_ref()
            .ok_or_else(|| "libmpv 未初始化".to_string())?;
        if forward {
            Self::run_cmd(inst, &["frame-step"])
        } else {
            Self::run_cmd(inst, &["frame-back-step"])
        }
    }

    pub fn set_volume(&self, volume: f64) -> Result<(), String> {
        let guard = self.inner.lock().unwrap();
        let inst = guard
            .as_ref()
            .ok_or_else(|| "libmpv 未初始化".to_string())?;
        let mut vol = volume.clamp(0.0, 150.0);
        let cname = CString::new("volume").unwrap();
        unsafe {
            (inst.api.set_property)(
                inst.handle,
                cname.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut vol as *mut f64 as *mut c_void,
            );
        }
        Ok(())
    }

    pub fn set_mute(&self, muted: bool) -> Result<(), String> {
        let guard = self.inner.lock().unwrap();
        let inst = guard
            .as_ref()
            .ok_or_else(|| "libmpv 未初始化".to_string())?;
        let mut flag: c_int = if muted { 1 } else { 0 };
        let cname = CString::new("mute").unwrap();
        unsafe {
            (inst.api.set_property)(
                inst.handle,
                cname.as_ptr(),
                MPV_FORMAT_FLAG,
                &mut flag as *mut c_int as *mut c_void,
            );
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        let mut guard = self.inner.lock().unwrap();
        if let Some(mut inst) = guard.take() {
            inst.running.store(false, Ordering::Relaxed);
            unsafe { (inst.api.wakeup)(inst.handle) };
            if let Some(t) = inst.event_thread.take() {
                let _ = t.join();
            }
            unsafe { (inst.api.terminate_destroy)(inst.handle) };
        }
    }
}

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

pub const VIDEO_EXTENSIONS: &[&str] = &[
    ".mp4", ".mkv", ".mov", ".avi", ".webm", ".flv", ".ts", ".m4v", ".wmv",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextMenuStatus {
    pub classic_installed: bool,
    pub classic_exe_path: Option<String>,
    pub current_exe_path: String,
    pub modern_package_installed: bool,
    pub modern_script_available: bool,
    pub win11_classic_override_active: bool,
}

#[cfg(windows)]
pub fn copy_file_to_clipboard(file_path: &str) -> Result<(), String> {
    copy_files_to_clipboard(&[file_path.to_string()])
}

#[cfg(windows)]
pub fn copy_files_to_clipboard(file_paths: &[String]) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, POINT};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_HDROP;
    use windows::Win32::UI::Shell::DROPFILES;

    if file_paths.is_empty() {
        return Err("没有可复制到剪贴板的文件".to_string());
    }

    let mut wide: Vec<u16> = Vec::new();
    for file_path in file_paths {
        let canonical = std::fs::canonicalize(file_path)
            .map(|p| {
                let s = p.to_string_lossy().to_string();
                s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
            })
            .unwrap_or_else(|_| file_path.to_string());

        if !Path::new(&canonical).exists() {
            return Err(format!("文件不存在，无法复制到剪贴板: {canonical}"));
        }

        wide.extend(OsStr::new(&canonical).encode_wide());
        wide.push(0); // null-terminate each path
    }
    wide.push(0); // double-null terminate list

    let header_size = std::mem::size_of::<DROPFILES>();
    let total_bytes = header_size + wide.len() * std::mem::size_of::<u16>();

    unsafe {
        let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, total_bytes)
            .map_err(|e| format!("GlobalAlloc 失败: {e}"))?;

        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            return Err("GlobalLock 失败".to_string());
        }

        let drop_files = DROPFILES {
            pFiles: header_size as u32,
            pt: POINT { x: 0, y: 0 },
            fNC: false.into(),
            fWide: true.into(),
        };
        std::ptr::copy_nonoverlapping(
            &drop_files as *const DROPFILES as *const u8,
            ptr as *mut u8,
            header_size,
        );
        std::ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            (ptr as *mut u8).add(header_size),
            wide.len() * std::mem::size_of::<u16>(),
        );
        let _ = GlobalUnlock(hmem);

        // Retry OpenClipboard a few times in case another app briefly holds it
        let mut opened = false;
        for _ in 0..8 {
            if OpenClipboard(HWND(std::ptr::null_mut())).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        if !opened {
            let _ = GlobalFree(hmem);
            return Err("无法打开系统剪贴板（可能正被其他程序占用）".to_string());
        }

        let _ = EmptyClipboard();
        let res = SetClipboardData(CF_HDROP.0 as u32, HANDLE(hmem.0));
        let _ = CloseClipboard();

        if let Err(e) = res {
            let _ = GlobalFree(hmem);
            return Err(format!("写入剪贴板失败: {e}"));
        }
    }

    Ok(())
}

#[cfg(not(windows))]
pub fn copy_file_to_clipboard(_file_path: &str) -> Result<(), String> {
    Err("仅支持 Windows 平台".to_string())
}

#[cfg(not(windows))]
pub fn copy_files_to_clipboard(_file_paths: &[String]) -> Result<(), String> {
    Err("仅支持 Windows 平台".to_string())
}

pub fn reveal_in_explorer(file_path: &str) -> Result<(), String> {
    let normalized = file_path.replace('/', "\\");
    Command::new("explorer.exe")
        .arg(format!("/select,{normalized}"))
        .spawn()
        .map_err(|e| format!("打开资源管理器失败: {e}"))?;
    Ok(())
}

#[cfg(windows)]
fn current_exe_str() -> String {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[cfg(windows)]
pub fn install_classic_context_menu() -> Result<ContextMenuStatus, String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let exe = current_exe_str();
    if exe.is_empty() {
        return Err("无法获取当前可执行文件路径".to_string());
    }

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let command_val = format!("\"{exe}\" \"%1\"");
    let icon_val = format!("\"{exe}\",0");

    for ext in VIDEO_EXTENSIONS {
        let base_path = format!(
            r"Software\Classes\SystemFileAssociations\{ext}\shell\QuickVideoSlicer"
        );
        let (key, _) = hkcu
            .create_subkey(&base_path)
            .map_err(|e| format!("写入注册表 {base_path} 失败: {e}"))?;
        key.set_value("", &"快速裁切视频")
            .map_err(|e| format!("设置菜单标题失败: {e}"))?;
        key.set_value("Icon", &icon_val)
            .map_err(|e| format!("设置菜单图标失败: {e}"))?;

        let (cmd_key, _) = hkcu
            .create_subkey(format!(r"{base_path}\command"))
            .map_err(|e| format!("写入命令子项失败: {e}"))?;
        cmd_key
            .set_value("", &command_val)
            .map_err(|e| format!("设置菜单命令失败: {e}"))?;
    }

    Ok(get_context_menu_status())
}

#[cfg(windows)]
pub fn uninstall_classic_context_menu() -> Result<ContextMenuStatus, String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    for ext in VIDEO_EXTENSIONS {
        let base_path = format!(
            r"Software\Classes\SystemFileAssociations\{ext}\shell\QuickVideoSlicer"
        );
        let _ = hkcu.delete_subkey_all(&base_path);
    }

    Ok(get_context_menu_status())
}

#[cfg(windows)]
pub fn find_win11_modern_script(script_name: &str) -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join("win11-context-menu").join(script_name));
            if let Some(p1) = exe_dir.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) {
                candidates.push(p1.join("win11-context-menu").join(script_name));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("win11-context-menu").join(script_name));
        if let Some(parent) = cwd.parent() {
            candidates.push(parent.join("win11-context-menu").join(script_name));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(windows)]
pub fn get_context_menu_status() -> ContextMenuStatus {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let current_exe_path = current_exe_str();

    let cmd_path = r"Software\Classes\SystemFileAssociations\.mp4\shell\QuickVideoSlicer\command";
    let (classic_installed, classic_exe_path) = match hkcu.open_subkey(cmd_path) {
        Ok(k) => {
            let val: Result<String, _> = k.get_value("");
            match val {
                Ok(cmd) => {
                    let parsed = cmd
                        .trim()
                        .strip_prefix('"')
                        .and_then(|s| s.split('"').next())
                        .map(|s| s.to_string());
                    (true, parsed)
                }
                Err(_) => (false, None),
            }
        }
        Err(_) => (false, None),
    };

    // Detect if user enabled Win11 direct classic context menu (CLSID {86ca1aa0-34aa-4e8b-a509-50c905bae2a2})
    let win11_classic_override_active = hkcu
        .open_subkey(r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32")
        .is_ok();

    // Check if Win11 modern sparse package is installed
    let modern_package_installed = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-Command",
            "if (Get-AppxPackage -Name 'QuickVideoSlicer.ShellExt' -ErrorAction SilentlyContinue) { 'YES' } else { 'NO' }",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "YES")
        .unwrap_or(false);

    let modern_script_available = find_win11_modern_script("install-win11-menu.ps1").is_some();

    ContextMenuStatus {
        classic_installed,
        classic_exe_path,
        current_exe_path,
        modern_package_installed,
        modern_script_available,
        win11_classic_override_active,
    }
}

#[cfg(windows)]
pub fn run_win11_modern_script(install: bool) -> Result<ContextMenuStatus, String> {
    let script_name = if install {
        "install-win11-menu.ps1"
    } else {
        "uninstall-win11-menu.ps1"
    };
    let script = find_win11_modern_script(script_name)
        .ok_or_else(|| format!("未找到 Win11 新版菜单脚本 {script_name}"))?;

    let exe = current_exe_str();
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &script.to_string_lossy(),
            "-AppExePath",
            &exe,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("执行脚本失败: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!("Win11 新版右键菜单操作失败:\n{stderr}\n{stdout}"));
    }

    Ok(get_context_menu_status())
}

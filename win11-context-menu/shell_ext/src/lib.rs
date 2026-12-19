#![cfg(windows)]

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use windows::core::{implement, w, Error, GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, CLASS_E_CLASSNOTAVAILABLE, E_POINTER, HWND, S_FALSE, S_OK};
use windows::Win32::System::Com::{
    CoTaskMemAlloc, IBindCtx, IClassFactory, IClassFactory_Impl,
};
use windows::Win32::UI::Shell::{
    IExplorerCommand, IExplorerCommand_Impl, IEnumExplorerCommand, IShellItemArray,
    ShellExecuteW, ECS_ENABLED, ECF_DEFAULT, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

// {7C4E92D1-4B8A-4D6E-9F2A-8B1C6E3D5A01}
const CLSID_QVS_COMMAND: GUID = GUID::from_u128(0x7c4e92d1_4b8a_4d6e_9f2a_8b1c6e3d5a01);

fn alloc_com_wide_string(s: &str) -> windows::core::Result<PWSTR> {
    let mut wide: Vec<u16> = OsStr::new(s).encode_wide().collect();
    wide.push(0);
    let byte_len = wide.len() * std::mem::size_of::<u16>();
    unsafe {
        let ptr = CoTaskMemAlloc(byte_len) as *mut u16;
        if ptr.is_null() {
            return Err(Error::from(E_POINTER));
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        Ok(PWSTR(ptr))
    }
}

fn resolve_app_exe() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let cfg_file = PathBuf::from(appdata)
            .join("QuickVideoSlicer")
            .join("exe_path.txt");
        if let Ok(text) = std::fs::read_to_string(cfg_file) {
            let trimmed = text.trim();
            if !trimmed.is_empty() && PathBuf::from(trimmed).is_file() {
                return PathBuf::from(trimmed);
            }
        }
    }
    PathBuf::from("quick-video-slicer.exe")
}

#[implement(IExplorerCommand)]
struct QuickSliceCommand;

impl IExplorerCommand_Impl for QuickSliceCommand_Impl {
    fn GetTitle(&self, _psiitemarray: Option<&IShellItemArray>) -> windows::core::Result<PWSTR> {
        alloc_com_wide_string("快速裁切视频")
    }

    fn GetIcon(&self, _psiitemarray: Option<&IShellItemArray>) -> windows::core::Result<PWSTR> {
        let exe = resolve_app_exe();
        alloc_com_wide_string(&format!("{},0", exe.to_string_lossy()))
    }

    fn GetToolTip(&self, _psiitemarray: Option<&IShellItemArray>) -> windows::core::Result<PWSTR> {
        alloc_com_wide_string("使用快速视频裁切打开并框选片段导出")
    }

    fn GetCanonicalName(&self) -> windows::core::Result<GUID> {
        Ok(CLSID_QVS_COMMAND)
    }

    fn GetState(
        &self,
        _psiitemarray: Option<&IShellItemArray>,
        _foktobeslow: BOOL,
    ) -> windows::core::Result<u32> {
        Ok(ECS_ENABLED.0 as u32)
    }

    fn Invoke(
        &self,
        psiitemarray: Option<&IShellItemArray>,
        _pbc: Option<&IBindCtx>,
    ) -> windows::core::Result<()> {
        let Some(items) = psiitemarray else {
            return Ok(());
        };
        let count = unsafe { items.GetCount()? };
        if count == 0 {
            return Ok(());
        }
        let item = unsafe { items.GetItemAt(0)? };
        let display_name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH)? };
        let file_path = unsafe { display_name.to_string()? };

        let exe = resolve_app_exe();
        let mut exe_w: Vec<u16> = OsStr::new(&exe).encode_wide().collect();
        exe_w.push(0);
        let param_str = format!("\"{file_path}\"");
        let mut param_w: Vec<u16> = OsStr::new(&param_str).encode_wide().collect();
        param_w.push(0);

        unsafe {
            ShellExecuteW(
                HWND(std::ptr::null_mut()),
                w!("open"),
                PCWSTR(exe_w.as_ptr()),
                PCWSTR(param_w.as_ptr()),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
        Ok(())
    }

    fn GetFlags(&self) -> windows::core::Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }

    fn EnumSubCommands(&self) -> windows::core::Result<IEnumExplorerCommand> {
        Err(Error::from(windows::Win32::Foundation::E_NOTIMPL))
    }
}

#[implement(IClassFactory)]
struct CommandFactory;

impl IClassFactory_Impl for CommandFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Option<&IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        if punkouter.is_some() {
            return Err(Error::from(windows::Win32::Foundation::CLASS_E_NOAGGREGATION));
        }
        if riid.is_null() || ppvobject.is_null() {
            return Err(Error::from(E_POINTER));
        }
        let cmd: IExplorerCommand = QuickSliceCommand.into();
        unsafe { cmd.query(riid, ppvobject).ok() }
    }

    fn LockServer(&self, _flock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

#[no_mangle]
pub extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        if *rclsid != CLSID_QVS_COMMAND {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = CommandFactory.into();
        factory.query(riid, ppv)
    }
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

#[no_mangle]
pub extern "system" fn DllMain(_hinst: *mut c_void, _reason: u32, _reserved: *mut c_void) -> BOOL {
    BOOL(1)
}

#[allow(dead_code)]
fn _keep_ok() -> HRESULT {
    S_OK
}

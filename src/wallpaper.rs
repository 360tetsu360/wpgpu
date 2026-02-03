use std::{
    ffi::OsStr,
    fmt::Display,
    os::windows::prelude::OsStrExt,
    ptr::{null, null_mut},
};
use winapi::{
    shared::{
        minwindef::{BOOL, LPARAM, TRUE},
        windef::HWND,
    },
    um::{
        errhandlingapi::GetLastError,
        winuser::{EnumWindows, FindWindowExW, FindWindowW, SMTO_NORMAL, SendMessageTimeoutW},
    },
};

#[derive(Debug)]
pub struct WinapiError(u32);

impl Display for WinapiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "winapi error: error code {}", self.0)
    }
}

fn str_wide_vec(str: &str) -> Vec<u16> {
    OsStr::new(str).encode_wide().chain(Some(0)).collect()
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, l_param: LPARAM) -> BOOL {
    let wchar_shelldll_defview = str_wide_vec("SHELLDLL_DefView");
    let p = unsafe { FindWindowExW(hwnd, null_mut(), wchar_shelldll_defview.as_ptr(), null()) };
    let ret = l_param as *mut HWND;

    if !p.is_null() {
        let wchar_worker_w = str_wide_vec("WorkerW");
        unsafe { *ret = FindWindowExW(null_mut(), hwnd, wchar_worker_w.as_ptr(), null()) };
    }
    TRUE
}

pub unsafe fn get_wallpaper_window() -> Result<HWND, WinapiError> {
    let wchar_progman = str_wide_vec("ProgMan");
    let progman = unsafe { FindWindowW(wchar_progman.as_ptr(), null()) };
    let err = unsafe { GetLastError() };
    if err != 0 {
        return Err(WinapiError(err));
    }

    unsafe { SendMessageTimeoutW(progman, 0x052C, 0, 0, SMTO_NORMAL, 1000, null_mut()) };
    let err = unsafe { GetLastError() };
    if err != 0 {
        return Err(WinapiError(err));
    }

    let mut wallpaper_hwnd: HWND = null_mut();
    let wallpaper_hwnd_ptr: *mut HWND = &mut wallpaper_hwnd;
    unsafe { EnumWindows(Some(enum_windows_proc), wallpaper_hwnd_ptr as LPARAM) };
    let err = unsafe { GetLastError() };
    if err != 0 {
        return Err(WinapiError(err));
    }

    Ok(wallpaper_hwnd)
}

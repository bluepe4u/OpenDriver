//! Which program a window belongs to. Used by the helper to follow the app
//! in front, and by the window to offer the running apps when adding a rule.
//!
//! Programs are identified by their executable's file name in lower case
//! ("cs2.exe"). Nothing here polls: callers ask once, when they need to.

use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
};

fn file_name(path: &str) -> Option<String> {
    Some(Path::new(path).file_name()?.to_string_lossy().to_lowercase())
}

/// This program's own executable name.
pub fn own() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| file_name(&path.to_string_lossy()))
        .unwrap_or_else(|| "opendriver.exe".to_owned())
}

/// The program that owns a window, or `None` when Windows will not say
/// (some protected system processes).
pub fn exe_of(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
        file_name(&String::from_utf16_lossy(&buffer[..len as usize]))
    }
}

/// The program whose window is in front right now.
pub fn foreground() -> Option<String> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() { None } else { exe_of(hwnd) }
}

/// Programs that currently have a visible, titled window, sorted by name.
pub fn running() -> Vec<String> {
    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) != 0
                && GetWindowTextLengthW(hwnd) > 0
                && let Some(exe) = exe_of(hwnd)
            {
                (*(found as *mut Vec<String>)).push(exe);
            }
        }
        1
    }
    let mut found: Vec<String> = Vec::new();
    unsafe { EnumWindows(Some(visit), &mut found as *mut _ as LPARAM) };
    let own = own();
    found.retain(|exe| *exe != own);
    found.sort();
    found.dedup();
    found
}

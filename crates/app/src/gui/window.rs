//! Finds the window a first copy of the program has open.

use windows_sys::Win32::Foundation::{CloseHandle, HWND};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetSystemMetrics, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    PostMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE,
};

use super::geometry::Desktop;

/// The file a process runs, or None when it cannot be asked.
fn image(process: u32) -> Option<String> {
    let mut name = [0u16; 1024];
    let mut length = name.len() as u32;
    // SAFETY: the handle is checked and closed; the length matches the buffer.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        if handle.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(handle, 0, name.as_mut_ptr(), &mut length);
        CloseHandle(handle);
        (ok != 0).then(|| String::from_utf16_lossy(&name[..length as usize]).to_lowercase())
    }
}

/// A visible window with this title that belongs to this program: a folder window can carry the
/// same title.
fn find(title: &str) -> Option<HWND> {
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: no preconditions.
    let ours = image(unsafe { GetCurrentProcessId() })?;
    let mut window: HWND = std::ptr::null_mut();
    loop {
        // SAFETY: the title is NUL-terminated; the process id is written before it is read.
        let process = unsafe {
            window = FindWindowExW(
                std::ptr::null_mut(),
                window,
                std::ptr::null(),
                title.as_ptr(),
            );
            if window.is_null() {
                return None;
            }
            if IsWindowVisible(window) == 0 {
                continue;
            }
            let mut process = 0;
            GetWindowThreadProcessId(window, &mut process);
            process
        };
        if image(process).as_deref() == Some(ours.as_str()) {
            return Some(window);
        }
    }
}

pub fn bring_to_front(title: &str) -> bool {
    let Some(window) = find(title) else {
        return false;
    };
    // SAFETY: a stale handle only makes these calls fail.
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
    true
}

/// All monitors together, in points of the system scale.
pub fn desktop() -> Option<Desktop> {
    // SAFETY: no preconditions.
    let (scale, left, top, width, height) = unsafe {
        (
            GetDpiForSystem() as f32 / 96.0,
            GetSystemMetrics(SM_XVIRTUALSCREEN) as f32,
            GetSystemMetrics(SM_YVIRTUALSCREEN) as f32,
            GetSystemMetrics(SM_CXVIRTUALSCREEN) as f32,
            GetSystemMetrics(SM_CYVIRTUALSCREEN) as f32,
        )
    };
    (scale > 0.0 && width > 0.0 && height > 0.0).then_some(Desktop {
        left: left / scale,
        top: top / scale,
        width: width / scale,
        height: height / scale,
    })
}

/// Asks the open window to close, as its close button does.
pub fn close(title: &str) -> bool {
    let Some(window) = find(title) else {
        return false;
    };
    // SAFETY: a stale handle only makes the call fail.
    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_window_of_this_program_counts() {
        // SAFETY: no preconditions.
        assert!(image(unsafe { GetCurrentProcessId() }).is_some());
        assert!(image(0).is_none());
        assert!(!bring_to_front("AI-DNS no such window"));
        // The taskbar's desktop window belongs to Explorer.
        assert!(!bring_to_front("Program Manager"));
        assert!(!close("Program Manager"));
        assert!(desktop().is_some_and(|d| d.width > 0.0 && d.height > 0.0));
    }
}

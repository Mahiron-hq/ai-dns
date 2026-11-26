//! One run at a time: two runs changing the network together would undo each other.

pub struct Guard {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(unix)]
    _file: std::fs::File,
}

#[cfg(windows)]
impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateMutexW and is released and closed once.
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.handle);
            windows_sys::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

/// Takes the machine-wide lock, or returns None when another run holds it.
#[cfg(windows)]
pub fn acquire(name: &str) -> Option<Guard> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
    let wide: Vec<u16> = format!("Global\\{name}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: the name is NUL-terminated; the handle is checked and closed on every path.
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
        if handle.is_null() {
            return None;
        }
        let state = WaitForSingleObject(handle, 0);
        if state == WAIT_OBJECT_0 || state == WAIT_ABANDONED {
            Some(Guard { handle })
        } else {
            CloseHandle(handle);
            None
        }
    }
}

#[cfg(unix)]
pub fn acquire(name: &str) -> Option<Guard> {
    use std::os::unix::io::AsRawFd;
    let dir = if std::path::Path::new("/run").is_dir() && crate::elevate::is_elevated() {
        "/run".to_string()
    } else {
        std::env::temp_dir().to_string_lossy().into_owned()
    };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(format!("{dir}/{name}.lock"))
        .ok()?;
    // SAFETY: flock on a file descriptor this process owns.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    locked.then_some(Guard { _file: file })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_holder_is_refused_until_release() {
        let name = format!("ai-dns-test-{}", std::process::id());
        let first = acquire(&name).unwrap();
        let other = std::thread::spawn({
            let name = name.clone();
            move || acquire(&name).is_some()
        });
        assert!(!other.join().unwrap());
        drop(first);
        assert!(acquire(&name).is_some());
    }
}

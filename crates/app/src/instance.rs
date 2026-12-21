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

/// A namespace only administrators can open, so that a program without rights cannot take the
/// lock first. Kept open for the life of the process; None without administrator rights.
#[cfg(windows)]
fn private_namespace() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        CreateWellKnownSid, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE,
        WinBuiltinAdministratorsSid,
    };
    use windows_sys::Win32::System::Threading::{
        AddSIDToBoundaryDescriptor, CreateBoundaryDescriptorW, CreatePrivateNamespaceW,
        DeleteBoundaryDescriptor, OpenPrivateNamespaceW,
    };
    static NAMESPACE: OnceLock<usize> = OnceLock::new();
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let handle = *NAMESPACE.get_or_init(|| {
        let (boundary_name, alias, sddl) = (
            wide("AI-DNS"),
            wide("AI-DNS"),
            wide("D:P(A;;GA;;;BA)(A;;GA;;;SY)"),
        );
        // SAFETY: every buffer outlives its call; the descriptor and SD are freed on every path.
        unsafe {
            let mut boundary = CreateBoundaryDescriptorW(boundary_name.as_ptr(), 0);
            if boundary.is_null() {
                return 0;
            }
            let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
            let mut size = sid.len() as u32;
            let mut namespace = std::ptr::null_mut();
            if CreateWellKnownSid(
                WinBuiltinAdministratorsSid,
                std::ptr::null_mut(),
                sid.as_mut_ptr().cast(),
                &mut size,
            ) != 0
                && AddSIDToBoundaryDescriptor(&mut boundary, sid.as_mut_ptr().cast()) != 0
            {
                let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
                if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    std::ptr::null_mut(),
                ) != 0
                {
                    let attributes = SECURITY_ATTRIBUTES {
                        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                        lpSecurityDescriptor: descriptor,
                        bInheritHandle: 0,
                    };
                    namespace = CreatePrivateNamespaceW(&attributes, boundary, alias.as_ptr());
                    if namespace.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
                        namespace = OpenPrivateNamespaceW(boundary, alias.as_ptr());
                    }
                    LocalFree(descriptor);
                }
            }
            DeleteBoundaryDescriptor(boundary);
            namespace as usize
        }
    });
    (handle != 0).then_some(handle as windows_sys::Win32::Foundation::HANDLE)
}

/// Takes the machine-wide lock, or returns None when another run holds it.
#[cfg(windows)]
pub fn acquire(name: &str) -> Option<Guard> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
    // Without administrator rights only reading runs take the lock; the old name serves them.
    let full = if private_namespace().is_some() {
        format!("AI-DNS\\{name}")
    } else {
        format!("Global\\{name}")
    };
    let wide: Vec<u16> = full.encode_utf16().chain(std::iter::once(0)).collect();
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

/// Root keeps the lock where only root can open it, so no other user can take it first.
#[cfg(unix)]
pub fn acquire(name: &str) -> Option<Guard> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::os::unix::io::AsRawFd;
    let shared = std::path::Path::new("/run/ai-dns");
    let path = if crate::elevate::is_elevated() && std::path::Path::new("/run").is_dir() {
        if aidns_system::files::is_link(shared) {
            return None;
        }
        let _ = std::fs::DirBuilder::new().mode(0o700).create(shared);
        shared.join(format!("{name}.lock"))
    } else {
        std::env::temp_dir().join(format!("{name}.lock"))
    };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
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

//! Windows folders from the system itself, not from the environment of the process.

use std::path::PathBuf;

/// The Windows folder, such as C:\Windows.
pub fn windows_dir() -> PathBuf {
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buffer = [0u16; 512];
    // SAFETY: the buffer length is passed with the buffer.
    let length = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    match length as usize {
        1..512 => PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize])),
        _ => PathBuf::from("C:\\Windows"),
    }
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let mut path = std::ptr::null_mut();
    // SAFETY: the returned string is read up to its NUL and freed once, also on failure.
    unsafe {
        let result =
            SHGetKnownFolderPath(id, KF_FLAG_DEFAULT as u32, std::ptr::null_mut(), &mut path);
        let folder = (result == 0 && !path.is_null()).then(|| {
            let length = (0..).take_while(|&i| *path.add(i) != 0).count();
            PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(
                path, length,
            )))
        });
        CoTaskMemFree(path.cast());
        folder
    }
}

pub fn program_data() -> PathBuf {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_ProgramData)
        .unwrap_or_else(|| PathBuf::from("C:\\ProgramData"))
}

/// Program Files and Program Files (x86).
pub fn program_files() -> Vec<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86};
    [FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86]
        .iter()
        .filter_map(known_folder)
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn folders_exist() {
        assert!(super::windows_dir().join("System32").is_dir());
        assert!(super::program_data().is_dir());
        assert!(super::program_files().iter().all(|p| p.is_dir()));
        assert!(!super::program_files().is_empty());
    }
}

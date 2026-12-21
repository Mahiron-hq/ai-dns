//! Safe file replacement: never through links or reparse points, atomic, flushed to disk.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use aidns_core::platform::{SysError, SysResult};

fn failed(path: &Path, error: impl std::fmt::Display) -> SysError {
    SysError::Failed(format!("{}: {error}", path.display()))
}

/// True for symbolic links, junctions and other reparse points.
pub fn is_link(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Refuses a path whose file or any parent directory is a link.
pub fn check_path(path: &Path) -> SysResult<()> {
    let mut current = Some(path);
    while let Some(p) = current {
        if is_link(p) {
            return Err(failed(path, "a link or reparse point is in the way"));
        }
        current = p.parent().filter(|parent| !parent.as_os_str().is_empty());
    }
    Ok(())
}

pub fn read(path: &str) -> SysResult<Option<Vec<u8>>> {
    let p = Path::new(path);
    if is_link(p) {
        return Err(failed(p, "a link or reparse point"));
    }
    match fs::read(p) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(p, e)),
    }
}

fn temp_name(path: &Path) -> PathBuf {
    let mut random = [0u8; 8];
    let _ = getrandom::fill(&mut random);
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.{suffix}.tmp"))
}

/// Writes through a new temporary file next to the target and moves it into place, so a crash
/// leaves either the old or the new content. A read-only target stays read-only.
pub fn write(path: &str, content: &[u8]) -> SysResult<()> {
    let target = Path::new(path);
    check_path(target)?;
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| failed(parent, e))?;
    }
    let temp = temp_name(target);
    let result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(content)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // The mode must not depend on the umask: a 0600 resolv.conf breaks name lookups.
            let mode = fs::metadata(target)
                .map(|m| m.permissions().mode() & 0o7777)
                .unwrap_or(0o644);
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        file.sync_all()?;
        drop(file);
        let readonly = fs::metadata(target)
            .map(|m| m.permissions().readonly())
            .unwrap_or(false);
        if readonly {
            let mut permissions = fs::metadata(target)?.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            fs::set_permissions(target, permissions)?;
        }
        fs::rename(&temp, target)?;
        if readonly {
            let mut permissions = fs::metadata(target)?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(target, permissions)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|e| failed(target, e))
}

pub fn read_link(path: &str) -> SysResult<Option<String>> {
    let p = Path::new(path);
    if !fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
        return Ok(None);
    }
    let target = fs::read_link(p).map_err(|e| failed(p, e))?;
    Ok(Some(target.to_string_lossy().into_owned()))
}

/// Puts a symbolic link in place of the file at `path`, atomically.
#[cfg(unix)]
pub fn make_link(path: &str, target: &str) -> SysResult<()> {
    let p = Path::new(path);
    check_path(p.parent().unwrap_or(p))?;
    let temp = temp_name(p);
    let result = std::os::unix::fs::symlink(target, &temp).and_then(|()| fs::rename(&temp, p));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|e| failed(p, e))
}

pub fn remove(path: &str) -> SysResult<()> {
    let p = Path::new(path);
    check_path(p.parent().unwrap_or(p))?;
    match fs::remove_file(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(failed(p, e)),
    }
}

/// Removes a directory tree without following links inside it.
pub fn remove_tree(path: &str) -> SysResult<()> {
    let p = Path::new(path);
    if is_link(p) {
        return fs::remove_dir(p)
            .or_else(|_| fs::remove_file(p))
            .map_err(|e| failed(p, e));
    }
    match fs::remove_dir_all(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(failed(p, e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(dir: &tempfile::TempDir, name: &str) -> String {
        dir.path().join(name).to_string_lossy().into_owned()
    }

    #[test]
    fn writes_reads_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(&dir, "sub/a.json");
        assert_eq!(read(&file).unwrap(), None);
        write(&file, b"one").unwrap();
        write(&file, b"two").unwrap();
        assert_eq!(read(&file).unwrap(), Some(b"two".to_vec()));
        assert_eq!(
            fs::read_dir(dir.path().join("sub")).unwrap().count(),
            1,
            "no temporary files are left"
        );
        remove(&file).unwrap();
        remove(&file).unwrap();
        assert_eq!(read(&file).unwrap(), None);
        remove_tree(&path(&dir, "sub")).unwrap();
        remove_tree(&path(&dir, "sub")).unwrap();
    }

    #[test]
    fn keeps_read_only_files_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(&dir, "hosts");
        write(&file, b"old").unwrap();
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions).unwrap();
        write(&file, b"new").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert!(fs::metadata(&file).unwrap().permissions().readonly());
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&file, permissions).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn modes_do_not_depend_on_the_umask() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = path(&dir, "resolv.conf");
        // SAFETY: umask has no preconditions; tests in this crate do not depend on it otherwise.
        let old = unsafe { libc::umask(0o077) };
        write(&file, b"one").unwrap();
        let fresh = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        write(&file, b"two").unwrap();
        let kept = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        unsafe { libc::umask(old) };
        assert_eq!(fresh, 0o644);
        assert_eq!(kept, 0o640);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_read_and_made() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(&dir, "resolv.conf");
        assert_eq!(read_link(&file).unwrap(), None);
        write(&file, b"ours").unwrap();
        assert_eq!(read_link(&file).unwrap(), None);
        make_link(&file, "../run/stub.conf").unwrap();
        assert_eq!(
            read_link(&file).unwrap().as_deref(),
            Some("../run/stub.conf")
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn refuses_links() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real");
        fs::create_dir(&target).unwrap();
        let link = dir.path().join("link");
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_dir(&target, &link).is_ok();
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&target, &link).is_ok();
        if !made {
            return;
        }
        let through = link.join("x.json").to_string_lossy().into_owned();
        assert!(write(&through, b"x").is_err());
        assert!(read(&link.to_string_lossy()).is_err());
        assert!(remove(&through).is_err());
        remove_tree(&link.to_string_lossy()).unwrap();
        assert!(target.exists(), "the link is removed, not its target");
    }
}

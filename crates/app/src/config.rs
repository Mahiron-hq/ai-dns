//! Values fixed at build time.

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPOSITORY: &str = "https://github.com/Mahiron-hq/ai-dns";
pub fn release_url(version: &str) -> String {
    format!("{REPOSITORY}/releases/tag/v{version}")
}

/// Opens a web page in the user's browser. On Windows it goes through Explorer, so the browser
/// does not inherit the administrator rights of the window.
pub fn open_link(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    open(url);
}

#[cfg(windows)]
fn open(target: &str) {
    let explorer = aidns_system::windows::paths::windows_dir().join("explorer.exe");
    let _ = std::process::Command::new(explorer).arg(target).spawn();
}

#[cfg(not(windows))]
fn open(target: &str) {
    let _ = std::process::Command::new("xdg-open")
        .arg(target)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// The notices of the components AI-DNS is built from, next to the program.
pub fn notices_file() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut places = vec![dir.join(NOTICES), dir.join("..").join(NOTICES)];
    if cfg!(not(windows)) {
        places.push(std::path::PathBuf::from("/usr/share/doc/ai-dns").join(NOTICES));
    }
    places.into_iter().find(|p| p.is_file())
}

pub const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";

/// Opens the notices file; false when this copy has none.
pub fn open_notices() -> bool {
    notices_file().is_some_and(|file| {
        open(&file.to_string_lossy());
        true
    })
}

/// The folder for what belongs to the user of the window: its place and the notification icon.
pub fn user_dir() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|d| std::path::PathBuf::from(d).join("AI-DNS").join("data"))
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
            })?;
        Some(base.join("ai-dns"))
    }
}

/// The provider list shipped with this build.
pub const BUNDLED_CATALOG: &[u8] = include_bytes!("../../../catalog/providers.json");

/// Public keys the remote provider list may be signed with: the main one, then the offline backup.
pub fn catalog_keys() -> Vec<[u8; 32]> {
    aidns_core::catalog::public_keys(include_str!("../../../catalog/signing-keys.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_catalog_is_valid_and_signed_by_the_embedded_key() {
        let catalog = aidns_core::catalog::parse_catalog(BUNDLED_CATALOG, "bundled").unwrap();
        assert!(catalog.providers.len() >= 10 && catalog.issues.is_empty());
        let signature = include_str!("../../../catalog/providers.json.sig");
        let keys = catalog_keys();
        let lines = include_str!("../../../catalog/signing-keys.txt")
            .lines()
            .count();
        assert!(!keys.is_empty() && keys.len() == lines);
        assert_eq!(
            aidns_core::catalog::verify_signature_any(BUNDLED_CATALOG, signature, &keys),
            Ok(())
        );
    }

    #[test]
    fn release_links_point_at_the_found_tag() {
        assert_eq!(
            release_url("2.1.0"),
            "https://github.com/Mahiron-hq/ai-dns/releases/tag/v2.1.0"
        );
    }
}

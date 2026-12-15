//! Values fixed at build time.

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPOSITORY: &str = "https://github.com/Mahiron-hq/ai-dns";
pub fn release_url(version: &str) -> String {
    format!("{REPOSITORY}/releases/tag/v{version}")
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

/// The key the remote provider list must be signed with (Ed25519, base64
/// 9WI0JboBmp7/xDS2/Ddi9+JLa673SA1sg7op6+guvbk=).
pub const CATALOG_KEY: [u8; 32] = [
    0xf5, 0x62, 0x34, 0x25, 0xba, 0x01, 0x9a, 0x9e, 0xff, 0xc4, 0x34, 0xb6, 0xfc, 0x37, 0x62, 0xf7,
    0xe2, 0x4b, 0x6b, 0xae, 0xf7, 0x48, 0x0d, 0x6c, 0x83, 0xba, 0x29, 0xeb, 0xe8, 0x2e, 0xbd, 0xb9,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_catalog_is_valid_and_signed_by_the_embedded_key() {
        let catalog = aidns_core::catalog::parse_catalog(BUNDLED_CATALOG, "bundled").unwrap();
        assert!(catalog.providers.len() >= 10 && catalog.issues.is_empty());
        let signature = include_str!("../../../catalog/providers.json.sig");
        assert_eq!(
            aidns_core::catalog::verify_signature(BUNDLED_CATALOG, signature, &CATALOG_KEY),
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

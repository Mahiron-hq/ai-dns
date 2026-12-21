/// The key of the hidden picture: the AIDNS_SECRET_KEY variable in CI, a file outside the
/// repository on a developer's computer. Without it the picture is left out.
fn secret_key() {
    println!("cargo:rerun-if-env-changed=AIDNS_SECRET_KEY");
    let file = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|home| {
            std::path::PathBuf::from(home)
                .join(".ai-dns")
                .join("secret.key")
        });
    if let Some(file) = &file {
        println!("cargo:rerun-if-changed={}", file.display());
    }
    let key = std::env::var("AIDNS_SECRET_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
        .or_else(|| file.and_then(|f| std::fs::read_to_string(f).ok()))
        .map(|k| k.trim().to_string())
        .filter(|k| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()));
    if let Some(key) = key {
        println!("cargo:rustc-env=AIDNS_SECRET_KEY={key}");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=assets");
    secret_key();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    for (bin, manifest) in [("AI-DNS", "gui.manifest"), ("ai-dns-cli", "cli.manifest")] {
        println!("cargo:rustc-link-arg-bin={bin}=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin={bin}=/MANIFESTUAC:NO");
        println!("cargo:rustc-link-arg-bin={bin}=/MANIFESTINPUT:{dir}/assets/{manifest}");
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/icon.ico")
        .set("ProductName", "AI-DNS")
        .set("FileDescription", "AI-DNS: smart DNS for AI services")
        .set("CompanyName", "Lev Burmistrov (Mahiron-hq)")
        .set(
            "LegalCopyright",
            "Copyright (c) 2026 Lev Burmistrov (Mahiron-hq). Apache-2.0",
        )
        .set("ProductVersion", &version)
        .set("FileVersion", &version);
    if let Err(e) = resource.compile() {
        println!("cargo:warning=resources were not embedded: {e}");
    }
}

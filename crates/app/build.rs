fn main() {
    println!("cargo:rerun-if-changed=assets");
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

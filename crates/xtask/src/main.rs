//! Maintainer tasks: `cargo run -p xtask -- <task>`.
//!
//! keygen        creates the catalog signing key in %USERPROFILE%\.ai-dns (or ~/.ai-dns) once
//! sign-catalog  validates and signs catalog/providers.json and copies it for AI-DNS 3.x

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn key_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or("no home directory")?;
    Ok(PathBuf::from(home)
        .join(".ai-dns")
        .join("catalog-signing.key"))
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn load_key() -> Result<SigningKey, String> {
    let path = key_path()?;
    let text = fs::read_to_string(&path).map_err(|e| {
        format!(
            "{}: {e}; run `cargo run -p xtask -- keygen` first",
            path.display()
        )
    })?;
    let seed: [u8; 32] = B64
        .decode(text.trim())
        .map_err(|e| e.to_string())?
        .try_into()
        .map_err(|_| "the key file must hold 32 bytes")?;
    Ok(SigningKey::from_bytes(&seed))
}

fn keygen() -> Result<(), String> {
    let path = key_path()?;
    if path.exists() {
        return Err(format!(
            "{} already exists; it is never overwritten",
            path.display()
        ));
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&path, format!("{}\n", B64.encode(seed))).map_err(|e| e.to_string())?;
    let public = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
    println!(
        "Key written to {}. Back it up; anyone with it can sign provider lists.",
        path.display()
    );
    println!(
        "Public key for crates/app/src/config.rs: {}",
        B64.encode(public)
    );
    Ok(())
}

fn sign_catalog() -> Result<(), String> {
    let root = repo_root();
    let catalog = root.join("catalog").join("providers.json");
    let content = fs::read(&catalog).map_err(|e| format!("{}: {e}", catalog.display()))?;
    let parsed =
        aidns_core::catalog::parse_catalog(&content, "catalog").map_err(|e| e.to_string())?;
    if !parsed.issues.is_empty() {
        return Err(format!(
            "the catalog has problems:\n{}",
            parsed.issues.join("\n")
        ));
    }
    let key = load_key()?;
    let signature = B64.encode(key.sign(&content).to_bytes());
    fs::write(
        root.join("catalog").join("providers.json.sig"),
        format!("{signature}\n"),
    )
    .map_err(|e| e.to_string())?;
    fs::write(root.join("src").join("providers.json"), &content).map_err(|e| e.to_string())?;
    println!(
        "Signed {} providers; src/providers.json updated for AI-DNS 3.x.",
        parsed.providers.len()
    );
    Ok(())
}

fn main() -> ExitCode {
    let task = std::env::args().nth(1).unwrap_or_default();
    let result = match task.as_str() {
        "keygen" => keygen(),
        "sign-catalog" => sign_catalog(),
        _ => Err("usage: cargo run -p xtask -- keygen | sign-catalog".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

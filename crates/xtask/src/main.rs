//! Maintainer tasks: `cargo run -p xtask -- <task>`.
//!
//! keygen        creates the catalog signing key in %USERPROFILE%\.ai-dns (or ~/.ai-dns) once
//! sign-catalog  validates and signs catalog/providers.json and copies it for AI-DNS 1.x
//! secret-keygen creates the key of the hidden picture in %USERPROFILE%\.ai-dns (or ~/.ai-dns) once
//! encrypt-picture <file.webp>  encrypts the hidden picture into crates/app/assets/cat.bin
//! dist          builds the release files for this system into dist/ with SHA256SUMS.txt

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

fn secret_key_path() -> Result<PathBuf, String> {
    Ok(key_path()?.with_file_name("secret.key"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn secret_keygen() -> Result<(), String> {
    let path = secret_key_path()?;
    if path.exists() {
        return Err(format!(
            "{} already exists; it is never overwritten",
            path.display()
        ));
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&path, format!("{}\n", hex(&key))).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    println!(
        "Key written to {}. Put the same text into the AIDNS_SECRET_KEY secret of the repository.",
        path.display()
    );
    Ok(())
}

fn encrypt_picture(input: Option<&String>) -> Result<(), String> {
    use chacha20poly1305::aead::Aead;
    use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
    let input = input.ok_or("usage: cargo run -p xtask -- encrypt-picture <file.webp>")?;
    let picture = fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    if picture.len() < 16 || &picture[..4] != b"RIFF" || &picture[8..12] != b"WEBP" {
        return Err(format!("{input} is not a WebP file"));
    }
    let path = secret_key_path()?;
    let text = fs::read_to_string(&path).map_err(|e| {
        format!(
            "{}: {e}; run `cargo run -p xtask -- secret-keygen` first",
            path.display()
        )
    })?;
    let key = aidns_secret_key(text.trim()).ok_or("the key file must hold 64 hex digits")?;
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
    let sealed = XChaCha20Poly1305::new(&key.into())
        .encrypt(&XNonce::from(nonce), picture.as_slice())
        .map_err(|e| e.to_string())?;
    let out = repo_root()
        .join("crates")
        .join("app")
        .join("assets")
        .join("cat.bin");
    let mut bytes = nonce.to_vec();
    bytes.extend_from_slice(&sealed);
    fs::write(&out, &bytes).map_err(|e| e.to_string())?;
    println!("{} written, {} bytes.", out.display(), bytes.len());
    Ok(())
}

fn aidns_secret_key(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (i, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(key)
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

/// Days a signed list stays trusted.
const CATALOG_LIFETIME_DAYS: u64 = 90;

/// Sets "updated" to today, "expires" to today plus the lifetime and "serial" one higher, keeping
/// the rest of the text as it is.
fn stamp_catalog(text: &str, now: u64) -> Result<String, String> {
    let root: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let serial = root.get("serial").and_then(|v| v.as_u64()).unwrap_or(0) + 1;
    let today = aidns_core::catalog::date_of(now);
    let expires = aidns_core::catalog::date_of(now + CATALOG_LIFETIME_DAYS * 86_400);
    let mut lines = Vec::new();
    let mut stamped = false;
    for line in text.lines() {
        let key = line.trim_start();
        if key.starts_with("\"serial\":") || key.starts_with("\"expires\":") {
            continue;
        }
        if key.starts_with("\"updated\":") {
            let indent = &line[..line.len() - key.len()];
            lines.push(format!("{indent}\"updated\": \"{today}\","));
            lines.push(format!("{indent}\"serial\": {serial},"));
            lines.push(format!("{indent}\"expires\": \"{expires}\","));
            stamped = true;
            continue;
        }
        lines.push(line.to_string());
    }
    if !stamped {
        return Err("the catalog has no \"updated\" line".into());
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Ok(out)
}

fn sign_catalog() -> Result<(), String> {
    let root = repo_root();
    let catalog = root.join("catalog").join("providers.json");
    let text = fs::read_to_string(&catalog).map_err(|e| format!("{}: {e}", catalog.display()))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let content = stamp_catalog(&text, now)?.into_bytes();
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
    fs::write(&catalog, &content).map_err(|e| e.to_string())?;
    fs::write(root.join("src").join("providers.json"), &content).map_err(|e| e.to_string())?;
    println!(
        "Signed {} providers, serial {}, trusted until {}; src/providers.json updated for AI-DNS 1.x.",
        parsed.providers.len(),
        parsed.serial,
        parsed.expires.as_deref().unwrap_or("?")
    );
    Ok(())
}

const PAYLOAD: &[&str] = &["LICENSE", "NOTICE", "README.md", "CHANGELOG.md"];

fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let status = std::process::Command::new(program)
        .args(args)
        .current_dir(repo_root())
        .status()
        .map_err(|e| format!("{program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} {} failed: {status}", args.join(" ")))
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    use sha2::Digest;
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(sha2::Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn write_zip(folder: &Path, files: &[PathBuf], target: &Path) -> Result<(), String> {
    use std::io::Write;
    let out = fs::File::create(target).map_err(|e| format!("{}: {e}", target.display()))?;
    let mut zip = zip::ZipWriter::new(out);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o755);
    let prefix = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    for file in files {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        zip.start_file(format!("{prefix}/{name}"), options)
            .map_err(|e| e.to_string())?;
        zip.write_all(&fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?)
            .map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// Copies the binaries and documents of one target into dist/<name>/ and returns the files.
fn stage(
    target: &str,
    name: &str,
    binaries: &[(&str, &str)],
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let root = repo_root();
    let folder = root.join("dist").join(name);
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    let built = root.join("target").join(target).join("release");
    for (binary, installed) in binaries {
        let to = folder.join(installed);
        fs::copy(built.join(binary), &to).map_err(|e| format!("{binary}: {e}"))?;
        files.push(to);
    }
    for doc in PAYLOAD {
        let to = folder.join(doc);
        fs::copy(root.join(doc), &to).map_err(|e| format!("{doc}: {e}"))?;
        files.push(to);
    }
    Ok((folder, files))
}

fn inno_compiler() -> Option<PathBuf> {
    [
        std::env::var_os("ISCC").map(PathBuf::from),
        Some(PathBuf::from(
            r"C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        )),
        Some(PathBuf::from(r"C:\Program Files\Inno Setup 6\ISCC.exe")),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file())
}

fn dist_windows(arches: &[&str]) -> Result<Vec<PathBuf>, String> {
    let iscc = inno_compiler().ok_or("Inno Setup 6 (ISCC.exe) not found; set ISCC")?;
    let mut outputs = Vec::new();
    for arch in arches {
        let target = match *arch {
            "x64" => "x86_64-pc-windows-msvc",
            "arm64" => "aarch64-pc-windows-msvc",
            other => return Err(format!("unknown architecture {other}")),
        };
        run(
            "cargo",
            &[
                "build",
                "--release",
                "--locked",
                "-p",
                "ai-dns",
                "--target",
                target,
            ],
        )?;
        let name = format!("ai-dns-{}-windows-{arch}", version());
        let (folder, files) = stage(
            target,
            &name,
            &[
                ("AI-DNS.exe", "AI-DNS.exe"),
                ("ai-dns-cli.exe", "ai-dns-cli.exe"),
            ],
        )?;
        let zip = repo_root().join("dist").join(format!("{name}.zip"));
        write_zip(&folder, &files, &zip)?;
        outputs.push(zip);
        let dist = repo_root().join("dist");
        run(
            &iscc.to_string_lossy(),
            &[
                "/Q",
                &format!("/DVersion={}", version()),
                &format!("/DArch={arch}"),
                &format!("/DSourceDir={}", folder.display()),
                &format!("/DOutputDir={}", dist.display()),
                &repo_root()
                    .join("installer")
                    .join("ai-dns.iss")
                    .to_string_lossy(),
            ],
        )?;
        outputs.push(dist.join(format!("{name}-setup.exe")));
    }
    Ok(outputs)
}

fn dist_linux(arch: &str) -> Result<Vec<PathBuf>, String> {
    let target = match arch {
        "x64" => "x86_64-unknown-linux-gnu",
        "arm64" => "aarch64-unknown-linux-gnu",
        other => return Err(format!("unknown architecture {other}")),
    };
    run(
        "cargo",
        &[
            "build",
            "--release",
            "--locked",
            "-p",
            "ai-dns",
            "--target",
            target,
        ],
    )?;
    let name = format!("ai-dns-{}-linux-{arch}", version());
    // On Linux the command line is `ai-dns`, as the systemd check unit expects.
    let (_, _) = stage(
        target,
        &name,
        &[("AI-DNS", "ai-dns-gui"), ("ai-dns-cli", "ai-dns")],
    )?;
    let archive = format!("{name}.tar.gz");
    run(
        "tar",
        &["-C", "dist", "-czf", &format!("dist/{archive}"), &name],
    )?;
    Ok(vec![repo_root().join("dist").join(archive)])
}

/// Writes SHA256SUMS.txt for every release file in dist/.
fn checksums() -> Result<(), String> {
    let dist = repo_root().join("dist");
    let prefix = format!("ai-dns-{}-", version());
    let mut names: Vec<String> = fs::read_dir(&dist)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(&prefix))
        .collect();
    names.sort();
    let mut lines = String::new();
    for name in names {
        lines.push_str(&format!("{}  {name}\n", sha256_file(&dist.join(&name))?));
    }
    fs::write(dist.join("SHA256SUMS.txt"), &lines).map_err(|e| e.to_string())?;
    print!("{lines}");
    Ok(())
}

fn dist(args: &[String]) -> Result<(), String> {
    let arches: Vec<&str> = if args.is_empty() {
        vec!["x64"]
    } else {
        args.iter().map(String::as_str).collect()
    };
    let outputs = if cfg!(windows) {
        dist_windows(&arches)?
    } else {
        let mut all = Vec::new();
        for arch in &arches {
            all.extend(dist_linux(arch)?);
        }
        all
    };
    for path in &outputs {
        if !path.is_file() {
            return Err(format!("{} was not created", path.display()));
        }
    }
    checksums()
}

fn main() -> ExitCode {
    let task = std::env::args().nth(1).unwrap_or_default();
    let result = match task.as_str() {
        "keygen" => keygen(),
        "sign-catalog" => sign_catalog(),
        "secret-keygen" => secret_keygen(),
        "encrypt-picture" => encrypt_picture(std::env::args().nth(2).as_ref()),
        "dist" => dist(&std::env::args().skip(2).collect::<Vec<_>>()),
        "checksums" => checksums(),
        _ => Err(
            "usage: cargo run -p xtask -- keygen | sign-catalog | secret-keygen | encrypt-picture <file.webp> | dist [x64] [arm64] | checksums"
                .into(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_signed_catalog_gets_a_higher_serial_and_a_new_expiry() {
        let text =
            "{\n  \"schemaVersion\": 1,\n  \"updated\": \"2026-12-01\",\n  \"providers\": []\n}\n";
        let day = 20_819 * 86_400;
        let once = super::stamp_catalog(text, day).unwrap();
        assert!(once.contains(
            "  \"updated\": \"2027-01-01\",\n  \"serial\": 1,\n  \"expires\": \"2027-04-01\",\n"
        ));
        let twice = super::stamp_catalog(&once, day).unwrap();
        assert!(twice.contains("\"serial\": 2,") && !twice.contains("\"serial\": 1,"));
        assert_eq!(twice.matches("expires").count(), 1);
        assert!(super::stamp_catalog("{}", day).is_err());
    }
}

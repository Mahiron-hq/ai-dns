//! Maintainer tasks: `cargo run -p xtask -- <task>`.
//!
//! keygen        creates the catalog signing key in %USERPROFILE%\.ai-dns (or ~/.ai-dns) once
//! keygen-backup <file>  creates the offline backup signing key and adds it to catalog/signing-keys.txt
//! protect-key   puts a password on an older catalog signing key file
//! sign-catalog [key file]  validates and signs catalog/providers.json and copies it for AI-DNS 1.x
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

const SEALED_KEY: &str = "aidns-key-1";
/// scrypt cost: 2^17 rounds, about 128 MiB.
const KEY_LOG_N: u8 = 17;
const MIN_PASSWORD: usize = 12;

fn password_key(password: &str, salt: &[u8], log_n: u8) -> Result<[u8; 32], String> {
    let params = scrypt::Params::new(log_n, 8, 1).map_err(|e| e.to_string())?;
    let mut key = [0u8; 32];
    scrypt::scrypt(password.as_bytes(), salt, &params, &mut key).map_err(|e| e.to_string())?;
    Ok(key)
}

/// The key file text: format, scrypt cost, salt, nonce and the sealed seed.
fn seal_seed(seed: &[u8; 32], password: &str, log_n: u8) -> Result<String, String> {
    use chacha20poly1305::aead::Aead;
    use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
    getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
    let key = password_key(password, &salt, log_n)?;
    let sealed = XChaCha20Poly1305::new(&key.into())
        .encrypt(&XNonce::from(nonce), seed.as_slice())
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "{SEALED_KEY} {log_n} {} {} {}\n",
        B64.encode(salt),
        B64.encode(nonce),
        B64.encode(sealed)
    ))
}

fn open_seed(text: &str, password: &str) -> Result<[u8; 32], String> {
    use chacha20poly1305::aead::Aead;
    use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
    let parts: Vec<&str> = text.split_whitespace().collect();
    let [SEALED_KEY, log_n, salt, nonce, sealed] = parts[..] else {
        return Err("the key file is damaged".into());
    };
    let log_n: u8 = log_n.parse().map_err(|_| "the key file is damaged")?;
    let decode = |s: &str| {
        B64.decode(s)
            .map_err(|_| "the key file is damaged".to_string())
    };
    let nonce: [u8; 24] = decode(nonce)?
        .try_into()
        .map_err(|_| "the key file is damaged")?;
    let key = password_key(password, &decode(salt)?, log_n)?;
    let seed = XChaCha20Poly1305::new(&key.into())
        .decrypt(&XNonce::from(nonce), decode(sealed)?.as_slice())
        .map_err(|_| "wrong password or damaged key file")?;
    seed.try_into()
        .map_err(|_| "the key file must hold 32 bytes".into())
}

fn plain_seed(text: &str) -> Result<[u8; 32], String> {
    B64.decode(text.trim())
        .map_err(|e| e.to_string())?
        .try_into()
        .map_err(|_| "the key file must hold 32 bytes".into())
}

fn ask_password(prompt: &str) -> Result<String, String> {
    rpassword::prompt_password(prompt).map_err(|e| e.to_string())
}

fn ask_new_password() -> Result<String, String> {
    let password = ask_password("New password for the key: ")?;
    if password.chars().count() < MIN_PASSWORD {
        return Err(format!(
            "the password needs at least {MIN_PASSWORD} characters"
        ));
    }
    if ask_password("Repeat the password: ")? != password {
        return Err("the passwords differ".into());
    }
    Ok(password)
}

/// Writes a new file only: an existing key is never replaced.
fn write_new_key(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!("{} already exists; it is never overwritten", path.display())
        } else {
            format!("{}: {e}", path.display())
        }
    })?;
    std::io::Write::write_all(&mut file, text.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn signing_keys_path() -> PathBuf {
    repo_root().join("catalog").join("signing-keys.txt")
}

fn load_key(path: &Path) -> Result<SigningKey, String> {
    let text = fs::read_to_string(path).map_err(|e| {
        format!(
            "{}: {e}; run `cargo run -p xtask -- keygen` first",
            path.display()
        )
    })?;
    if !text.starts_with(SEALED_KEY) {
        return Err(format!(
            "{} has no password; run `cargo run -p xtask -- protect-key` first",
            path.display()
        ));
    }
    let password = ask_password(&format!("Password for {}: ", path.display()))?;
    Ok(SigningKey::from_bytes(&open_seed(&text, &password)?))
}

fn new_seed() -> Result<[u8; 32], String> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| e.to_string())?;
    Ok(seed)
}

fn keygen() -> Result<(), String> {
    let path = key_path()?;
    if path.exists() {
        return Err(format!(
            "{} already exists; it is never overwritten",
            path.display()
        ));
    }
    let seed = new_seed()?;
    write_new_key(&path, &seal_seed(&seed, &ask_new_password()?, KEY_LOG_N)?)?;
    let public = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
    println!(
        "Key written to {}. Back it up; with its password anyone can sign provider lists.",
        path.display()
    );
    println!(
        "Public key for catalog/signing-keys.txt: {}",
        B64.encode(public)
    );
    Ok(())
}

fn keygen_backup(file: Option<&String>) -> Result<(), String> {
    let file = file.ok_or("usage: cargo run -p xtask -- keygen-backup <file>")?;
    let path = Path::new(file);
    if path.exists() {
        return Err(format!(
            "{} already exists; it is never overwritten",
            path.display()
        ));
    }
    let seed = new_seed()?;
    write_new_key(path, &seal_seed(&seed, &ask_new_password()?, KEY_LOG_N)?)?;
    let public = B64.encode(SigningKey::from_bytes(&seed).verifying_key().to_bytes());
    let list = signing_keys_path();
    let added = fs::read_to_string(&list).and_then(|mut keys| {
        if !keys.ends_with('\n') {
            keys.push('\n');
        }
        keys.push_str(&public);
        keys.push('\n');
        fs::write(&list, keys)
    });
    if let Err(e) = added {
        return Err(format!(
            "backup key written to {}, but catalog/signing-keys.txt could not be updated ({e}); add this line to it by hand: {public}",
            path.display()
        ));
    }
    println!(
        "Backup key written to {}; its public key {public} was added to catalog/signing-keys.txt.",
        path.display()
    );
    println!(
        "Keep the file offline (a USB stick or a password manager) and remove it from this computer."
    );
    Ok(())
}

fn protect_key() -> Result<(), String> {
    let path = key_path()?;
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if text.starts_with(SEALED_KEY) {
        return Err(format!("{} already has a password", path.display()));
    }
    let seed = plain_seed(&text)?;
    let sealed = seal_seed(&seed, &ask_new_password()?, KEY_LOG_N)?;
    let temporary = path.with_extension("key.new");
    let _ = fs::remove_file(&temporary);
    write_new_key(&temporary, &sealed)?;
    fs::rename(&temporary, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("{} now needs the password.", path.display());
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

fn sign_catalog(key_file: Option<&String>) -> Result<(), String> {
    let key_file = match key_file {
        Some(file) => PathBuf::from(file),
        None => key_path()?,
    };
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
    let key = load_key(&key_file)?;
    let public = key.verifying_key().to_bytes();
    if !aidns_core::catalog::public_keys(
        &fs::read_to_string(signing_keys_path()).map_err(|e| e.to_string())?,
    )
    .contains(&public)
    {
        return Err(format!(
            "the key {} is not in catalog/signing-keys.txt",
            B64.encode(public)
        ));
    }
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
    files.push(write_notices(target, &folder)?);
    Ok((folder, files))
}

/// Writes the names, licenses and license texts of every crate built into AI-DNS for `target`.
fn notices(target: &str) -> Result<String, String> {
    use std::collections::{BTreeMap, BTreeSet};
    let output = std::process::Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            target,
        ])
        .current_dir(repo_root())
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let meta: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let packages: BTreeMap<&str, &serde_json::Value> = meta["packages"]
        .as_array()
        .ok_or("no packages")?
        .iter()
        .filter_map(|p| Some((p["id"].as_str()?, p)))
        .collect();
    let nodes: BTreeMap<&str, &serde_json::Value> = meta["resolve"]["nodes"]
        .as_array()
        .ok_or("no resolve")?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let root = packages
        .iter()
        .find(|(_, p)| p["name"] == "ai-dns")
        .map(|(id, _)| *id)
        .ok_or("ai-dns not found")?;
    // Only what ends up in the program: normal dependencies, not build or test ones.
    let mut seen = BTreeSet::new();
    let mut todo = vec![root];
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        for dep in nodes
            .get(id)
            .and_then(|n| n["deps"].as_array())
            .into_iter()
            .flatten()
        {
            let normal = dep["dep_kinds"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k["kind"].is_null()));
            if normal && let Some(next) = dep["pkg"].as_str() {
                todo.push(next);
            }
        }
    }
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut list = String::new();
    let mut crates: Vec<&serde_json::Value> = seen
        .iter()
        .filter_map(|id| packages.get(id).copied())
        .filter(|p| p["source"].is_string())
        .collect();
    crates.sort_by_key(|p| (p["name"].as_str(), p["version"].as_str()));
    for p in &crates {
        let name = format!(
            "{} {}",
            p["name"].as_str().unwrap_or_default(),
            p["version"].as_str().unwrap_or_default()
        );
        let license = p["license"].as_str().unwrap_or("see the license file");
        let place = p["repository"].as_str().unwrap_or_default();
        list.push_str(&format!("{name}  {license}  {place}\n"));
        let dir = Path::new(p["manifest_path"].as_str().unwrap_or_default())
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut files: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|path| {
                let file = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_uppercase())
                    .unwrap_or_default();
                path.is_file()
                    && ["LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"]
                        .iter()
                        .any(|start| file.starts_with(start))
            })
            .collect();
        // Font licenses sit next to the fonts.
        if let Ok(fonts) = fs::read_dir(dir.join("fonts")) {
            files.extend(
                fonts
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "txt")),
            );
        }
        files.sort();
        let before = texts.values().flatten().filter(|n| **n == name).count();
        for file in files {
            let text = fs::read_to_string(&file).unwrap_or_default();
            let text = text.replace("\r\n", "\n").trim().to_string();
            if !text.is_empty() {
                texts.entry(text).or_default().push(name.clone());
            }
        }
        // A crate shipped without its license file gets the standard text of its license.
        if texts.values().flatten().filter(|n| **n == name).count() == before {
            let authors = p["authors"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| format!("the {} authors", p["name"].as_str().unwrap_or("")));
            let mut standard = Vec::new();
            if license.contains("MIT") {
                standard.push(MIT.replace("{holders}", &authors));
            }
            if license.contains("Apache-2.0") {
                standard.push(
                    fs::read_to_string(root_license())
                        .map_err(|e| e.to_string())?
                        .replace("\r\n", "\n")
                        .trim()
                        .to_string(),
                );
            }
            if license.contains("BSL-1.0") {
                standard.push(BOOST.to_string());
            }
            if standard.is_empty() {
                return Err(format!("{name}: no license text for {license}"));
            }
            for text in standard {
                texts.entry(text).or_default().push(name.clone());
            }
        }
    }
    let rule = "=".repeat(78);
    let mut out = format!(
        "AI-DNS {} is built from these third-party components.\n\
         Each is used under the license named after it; the texts follow.\n\n{list}",
        version()
    );
    for (text, users) in texts {
        let mut users = users;
        users.dedup();
        out.push_str(&format!(
            "\n{rule}\n{}\n{rule}\n\n{text}\n",
            users.join(", ")
        ));
    }
    Ok(out)
}

fn write_notices(target: &str, folder: &Path) -> Result<PathBuf, String> {
    let text = notices(target)?;
    let file = folder.join(NOTICES);
    fs::write(&file, &text).map_err(|e| format!("{}: {e}", file.display()))?;
    // cargo-deb and cargo-generate-rpm take it from the release folder of the target.
    let built = repo_root().join("target").join(target).join("release");
    fs::write(built.join(NOTICES), &text).map_err(|e| e.to_string())?;
    Ok(file)
}

const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";

fn root_license() -> PathBuf {
    repo_root().join("LICENSE")
}

const MIT: &str = "MIT License

Copyright (c) {holders}

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the \"Software\"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.";

const BOOST: &str = "Boost Software License - Version 1.0 - August 17th, 2003

Permission is hereby granted, free of charge, to any person or organization
obtaining a copy of the software and accompanying documentation covered by
this license (the \"Software\") to use, reproduce, display, distribute,
execute, and transmit the Software, and to prepare derivative works of the
Software, and to permit third-parties to whom the Software is furnished to
do so, all subject to the following:

The copyright notices in the Software and this entire statement, including
the above license grant, this restriction and the following disclaimer,
must be included in all copies of the Software, in whole or in part, and
all derivative works of the Software, unless such copies or derivative
works are solely in the form of machine-executable object code generated by
a source language processor.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE, TITLE AND NON-INFRINGEMENT. IN NO EVENT
SHALL THE COPYRIGHT HOLDERS OR ANYONE DISTRIBUTING THE SOFTWARE BE LIABLE
FOR ANY DAMAGES OR OTHER LIABILITY, WHETHER IN CONTRACT, TORT OR OTHERWISE,
ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.";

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
        "keygen-backup" => keygen_backup(std::env::args().nth(2).as_ref()),
        "protect-key" => protect_key(),
        "sign-catalog" => sign_catalog(std::env::args().nth(2).as_ref()),
        "secret-keygen" => secret_keygen(),
        "encrypt-picture" => encrypt_picture(std::env::args().nth(2).as_ref()),
        "dist" => dist(&std::env::args().skip(2).collect::<Vec<_>>()),
        "checksums" => checksums(),
        "notices" => std::env::args()
            .nth(2)
            .ok_or_else(|| "usage: notices <target triple>".to_string())
            .and_then(|target| notices(&target))
            .map(|text| print!("{text}")),
        _ => Err(
            "usage: cargo run -p xtask -- keygen | keygen-backup <file> | protect-key | sign-catalog [key file] | secret-keygen | encrypt-picture <file.webp> | dist [x64] [arm64] | checksums | notices <target>"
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

    #[test]
    fn a_sealed_key_opens_only_with_its_password() {
        let seed = [9u8; 32];
        let text = super::seal_seed(&seed, "correct horse battery", 4).unwrap();
        assert!(text.starts_with("aidns-key-1 4 "));
        assert_eq!(super::open_seed(&text, "correct horse battery"), Ok(seed));
        assert!(super::open_seed(&text, "wrong horse battery").is_err());
        assert!(super::open_seed("aidns-key-1 4 AAAA", "x").is_err());
        let other = super::seal_seed(&seed, "correct horse battery", 4).unwrap();
        assert_ne!(text, other);
        let plain = base64::Engine::encode(&super::B64, seed);
        assert_eq!(super::plain_seed(&format!("{plain}\n")), Ok(seed));
    }
}

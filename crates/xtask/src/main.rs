//! Maintainer tasks: `cargo run -p xtask -- <task>`.
//!
//! keygen        creates the catalog signing key in %USERPROFILE%\.ai-dns (or ~/.ai-dns) once
//! sign-catalog  validates and signs catalog/providers.json and copies it for AI-DNS 1.x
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
        "Signed {} providers; src/providers.json updated for AI-DNS 1.x.",
        parsed.providers.len()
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
        "dist" => dist(&std::env::args().skip(2).collect::<Vec<_>>()),
        "checksums" => checksums(),
        _ => Err(
            "usage: cargo run -p xtask -- keygen | sign-catalog | dist [x64] [arm64] | checksums"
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

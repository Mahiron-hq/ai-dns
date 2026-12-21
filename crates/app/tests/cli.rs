#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn cli(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ai-dns-cli"))
        .args(["--language", "en", "--non-interactive"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn the_cat_answers() {
    let out = cli(&["meow"], "");
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("meow"));
}

#[test]
fn wrong_input_fails_without_changes() {
    let out = cli(&["delegated", "frobnicate", "{}"], "");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown action"));
    let out = cli(&["save-settings"], "{not json");
    assert_eq!(out.status.code(), Some(1));
    assert!(!out.stderr.is_empty());
    assert_eq!(cli(&["frobnicate"], "").status.code(), Some(2));
}

#[test]
fn status_prints_json() {
    let out = cli(&["status", "--json"], "");
    // Another run holds the lock.
    if out.status.code() == Some(4) {
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let start = text.find('{').expect("no JSON in the output");
    let status: serde_json::Value = serde_json::from_str(text[start..].trim()).unwrap();
    assert!(status.get("services").is_some(), "{status}");
}

fn bare(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ai-dns-cli"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn no_command_shows_the_short_help() {
    let out = bare(&["--language", "ru"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("ai-dns enable") && text.contains("ai-dns --help"),
        "{text}"
    );
    let out = bare(&["-v"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains(env!("CARGO_PKG_VERSION")));
    let out = bare(&["--language", "en", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Commands:"));
    let out = bare(&["--language", "ru", "--frob"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("неизвестный параметр"));
}

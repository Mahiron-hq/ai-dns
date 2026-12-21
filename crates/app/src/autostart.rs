//! Tasks that start the program at sign-in with administrator rights, so no prompt is shown: the
//! icon for "Start with Windows", and turning AI-DNS off after a restart when the icon will not
//! be there. Both are allowed only for a copy in Program Files: elsewhere another program could
//! replace the file and get those rights.

use std::path::{Path, PathBuf};

use aidns_core::text::{self, Lang};

const TASK_NAME: &str = "AI-DNS\\Autostart";
const CLEANUP_NAME: &str = "AI-DNS\\Cleanup";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Autostart {
    pub on: bool,
    /// Only administrators can replace the program's file.
    pub allowed: bool,
}

pub fn task_xml(exe: &str, argument: &str, user: &str, description: &str) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>{description}</Description></RegistrationInfo>
  <Triggers>
    <LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger>
  </Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd></IdleSettings>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author"><Exec><Command>"{exe}"</Command><Arguments>{argument}</Arguments></Exec></Actions>
</Task>
"#,
        exe = escape(exe),
        user = escape(user),
        description = escape(description),
    )
}

/// Whether `exe` lies in one of the folders only administrators can write to.
pub fn is_protected(exe: &Path, roots: &[PathBuf]) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let exe = lower(exe);
    roots.iter().any(|root| exe.starts_with(lower(root)))
}

fn program_folders() -> Vec<PathBuf> {
    #[cfg(windows)]
    return aidns_system::windows::paths::program_files();
    #[cfg(not(windows))]
    Vec::new()
}

fn schtasks(args: &[&str]) -> Result<aidns_system::exec::Output, String> {
    #[cfg(windows)]
    let program = aidns_system::windows::paths::windows_dir().join("System32\\schtasks.exe");
    #[cfg(not(windows))]
    let program = PathBuf::from("schtasks");
    aidns_system::exec::run(
        &program.to_string_lossy(),
        args,
        None,
        std::time::Duration::from_secs(30),
    )
    .map_err(|e| e.to_string())
}

fn exists(name: &str) -> bool {
    schtasks(&["/Query", "/TN", name]).is_ok_and(|out| out.success())
}

fn create(name: &str, xml: &str) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!("ai-dns-task-{}.xml", std::process::id()));
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(xml.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    std::fs::write(&path, utf16).map_err(|e| e.to_string())?;
    let out = schtasks(&[
        "/Create",
        "/TN",
        name,
        "/XML",
        &path.to_string_lossy(),
        "/F",
    ]);
    let _ = std::fs::remove_file(&path);
    let out = out?;
    if out.success() {
        Ok(())
    } else {
        Err(out.describe("schtasks"))
    }
}

fn delete(name: &str) -> Result<(), String> {
    if !exists(name) {
        return Ok(());
    }
    let out = schtasks(&["/Delete", "/TN", name, "/F"])?;
    if out.success() {
        Ok(())
    } else {
        Err(out.describe("schtasks"))
    }
}

fn allowed() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_protected(&exe, &program_folders()))
}

/// None where there is no icon to start (Linux).
pub fn current() -> Option<Autostart> {
    cfg!(windows).then(|| Autostart {
        on: exists(TASK_NAME),
        allowed: allowed(),
    })
}

fn user() -> String {
    format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    )
}

/// The window's program beside `exe`: the command line may be the one running, and it knows
/// neither argument and would show a console.
fn window_program(exe: &Path) -> PathBuf {
    exe.with_file_name("AI-DNS.exe")
}

/// Creates a sign-in task that starts this copy of the program with one argument.
fn install(name: &str, argument: &str, description: &str, lang: Lang) -> Result<(), String> {
    if !allowed() {
        return Err(text::get(lang, "Gui.Autostart.NeedsInstall"));
    }
    let exe = window_program(&std::env::current_exe().map_err(|e| e.to_string())?);
    let description = text::get(lang, description);
    create(
        name,
        &task_xml(&exe.to_string_lossy(), argument, &user(), &description),
    )
}

pub fn set(on: bool, lang: Lang) -> Result<(), String> {
    if on {
        install(TASK_NAME, "--tray", "Autostart.Description", lang)
    } else {
        delete(TASK_NAME)
    }
}

/// Keeps the cleanup task only while it has work: AI-DNS is on, is meant to stop with the
/// program, and the icon does not start by itself.
pub fn sync_cleanup(wanted: bool, lang: Lang) -> Result<(), String> {
    if wanted && allowed() && !exists(TASK_NAME) {
        install(CLEANUP_NAME, "--after-restart", "Autostart.Cleanup", lang)
    } else {
        delete(CLEANUP_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_definition_is_escaped_and_never_times_out() {
        let xml = task_xml(
            "C:\\Program Files\\AI-DNS\\AI-DNS.exe",
            "--tray",
            "PC\\Lev & Co",
            "Icon <here>",
        );
        assert!(xml.contains("Lev &amp; Co") && xml.contains("Icon &lt;here&gt;"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<Arguments>--tray</Arguments>"));
        assert_eq!(xml.matches("Trigger><Enabled>").count(), 1, "sign-in only");
    }

    #[test]
    fn only_program_folders_are_protected() {
        let roots = [PathBuf::from("/Program Files")];
        assert!(is_protected(
            Path::new("/program files/AI-DNS/AI-DNS.exe"),
            &roots
        ));
        for outside in ["/Program Files Evil/a.exe", "/home/me/a.exe"] {
            assert!(!is_protected(Path::new(outside), &roots), "{outside}");
        }
        assert_eq!(current().is_some(), cfg!(windows));
    }

    #[test]
    fn tasks_always_start_the_window_program() {
        for running in ["ai-dns-cli.exe", "AI-DNS.exe"] {
            let exe = Path::new("/Program Files/AI-DNS").join(running);
            assert_eq!(
                window_program(&exe),
                Path::new("/Program Files/AI-DNS/AI-DNS.exe")
            );
        }
    }

    /// A test build lies outside Program Files, like an unpacked archive.
    #[test]
    fn a_copy_outside_program_files_gets_no_task() {
        assert!(!allowed());
        let refused = install("AI-DNS\\Never", "--tray", "Autostart.Description", Lang::En);
        assert_eq!(
            refused,
            Err(text::get(Lang::En, "Gui.Autostart.NeedsInstall"))
        );
        assert!(set(true, Lang::En).is_err());
    }

    /// The real Task Scheduler, with a task of the test's own.
    #[cfg(windows)]
    #[test]
    #[ignore = "creates and removes a scheduled task; needs administrator rights"]
    fn windows_accepts_the_task() {
        let name = "AI-DNS\\SelfTest";
        let user = format!(
            "{}\\{}",
            std::env::var("USERDOMAIN").unwrap(),
            std::env::var("USERNAME").unwrap()
        );
        let exe = std::env::current_exe().unwrap();
        let xml = task_xml(&exe.to_string_lossy(), "--tray", &user, "test");
        create(name, &xml).unwrap();
        let there = exists(name);
        delete(name).unwrap();
        assert!(there && !exists(name));
        delete(name).unwrap();
    }
}

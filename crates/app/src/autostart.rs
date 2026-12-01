//! "Start with Windows": a task that puts the icon in the notification area at sign-in with
//! administrator rights, so no prompt is shown.

use std::path::{Path, PathBuf};

use aidns_core::text::{self, Lang};

const TASK_NAME: &str = "AI-DNS\\Autostart";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Autostart {
    pub on: bool,
    /// Programs without administrator rights could replace the file the task starts.
    pub unprotected: bool,
}

pub fn task_xml(exe: &str, user: &str, description: &str) -> String {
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
  <Actions Context="Author"><Exec><Command>"{exe}"</Command><Arguments>--tray</Arguments></Exec></Actions>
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
    ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect()
}

fn schtasks(args: &[&str]) -> Result<aidns_system::exec::Output, String> {
    aidns_system::exec::run("schtasks", args, None, std::time::Duration::from_secs(30))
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

/// None where there is no icon to start (Linux).
pub fn current() -> Option<Autostart> {
    if !cfg!(windows) {
        return None;
    }
    let unprotected =
        std::env::current_exe().map_or(true, |exe| !is_protected(&exe, &program_folders()));
    Some(Autostart {
        on: exists(TASK_NAME),
        unprotected,
    })
}

pub fn set(on: bool, lang: Lang) -> Result<(), String> {
    if !on {
        return delete(TASK_NAME);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    );
    create(
        TASK_NAME,
        &task_xml(
            &exe.to_string_lossy(),
            &user,
            &text::get(lang, "Autostart.Description"),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_definition_is_escaped_and_never_times_out() {
        let xml = task_xml(
            "C:\\Program Files\\AI-DNS\\AI-DNS.exe",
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
        create(name, &task_xml(&exe.to_string_lossy(), &user, "test")).unwrap();
        let there = exists(name);
        delete(name).unwrap();
        assert!(there && !exists(name));
        delete(name).unwrap();
    }
}

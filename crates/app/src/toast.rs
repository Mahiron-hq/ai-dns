//! Toast notifications that carry the name and icon of AI-DNS and replace the older ones.

#[cfg(windows)]
const APP_ID: &str = "Mahiron-hq.AI-DNS";

#[cfg(windows)]
mod imp {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    use super::APP_ID;

    const ICON: &[u8] = include_bytes!("../assets/icon-256.png");
    const KEY: &str = r"Software\Classes\AppUserModelId\Mahiron-hq.AI-DNS";

    /// Tells Windows the name and icon to show for the toasts of this program.
    pub fn register() -> Option<()> {
        let dir = crate::config::user_dir()?;
        std::fs::create_dir_all(&dir).ok()?;
        let icon = dir.join("icon.png");
        if std::fs::read(&icon).ok().as_deref() != Some(ICON) {
            std::fs::write(&icon, ICON).ok()?;
        }
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(KEY).ok()?;
        key.set_value("DisplayName", &"AI-DNS").ok()?;
        key.set_value("IconUri", &icon.to_string_lossy().as_ref())
            .ok()?;
        Some(())
    }

    pub fn clear() {
        use windows::UI::Notifications::ToastNotificationManager;
        use windows::core::HSTRING;
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.ClearWithId(&HSTRING::from(APP_ID));
        }
    }
}

/// Shows a toast; the ones shown before by this program are taken away first.
pub fn show(title: &str, body: &str) {
    let mut toast = notify_rust::Notification::new();
    toast.summary(title).body(body).appname("AI-DNS");
    #[cfg(windows)]
    {
        let _ = imp::register();
        imp::clear();
        toast.app_id(APP_ID);
    }
    let _ = toast.show();
}

/// Takes away the toasts this program showed, such as a warning that is no longer true.
pub fn forget_old() {
    #[cfg(windows)]
    imp::clear();
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "writes to the registry of the current user and shows a toast"]
    fn the_real_toast_is_registered_and_shown() {
        assert!(imp::register().is_some());
        show("AI-DNS", "test");
        forget_old();
    }
}

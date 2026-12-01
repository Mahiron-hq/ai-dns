#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let has = |flag: &str| std::env::args().any(|a| a == flag);
    let code = if has("--tray") {
        ai_dns::gui::run_tray()
    } else if has("--after-restart") {
        ai_dns::gui::run_after_restart()
    } else {
        ai_dns::gui::run_window()
    };
    std::process::exit(code);
}

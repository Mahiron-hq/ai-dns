#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let code = if std::env::args().any(|a| a == "--background-check") {
        ai_dns::gui::run_background_check()
    } else {
        ai_dns::gui::run_window()
    };
    std::process::exit(code);
}

//! The notification area icon: a hidden window, its menu and its notifications.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, channel};

use aidns_core::flow::actions::Options;
use aidns_core::flow::{Outcome, load_ledger, save_settings};
use aidns_core::platform::Platform;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::{Command, Done, Host, Item, Look, Notice, Quiet, Snapshot, Tray, Work};
use crate::console::ConsoleReporter;
use crate::runner::{self, Action, Context};
use crate::timeline::{Shared, Timeline};

/// The icon of this signed-in user; one copy at a time.
fn lock_name() -> String {
    format!(
        "AI-DNS-Tray-{}",
        std::env::var("USERNAME").unwrap_or_default()
    )
}

/// Starts the icon in a process of its own, unless it is already there.
pub fn ensure_running() {
    if crate::instance::acquire(&lock_name()).is_none() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        // Without the icon the window still works.
        let _ = std::process::Command::new(exe).arg("--tray").spawn();
    }
}

struct SystemHost;

impl Host for SystemHost {
    fn snapshot(&self) -> Snapshot {
        let platform = aidns_system::current();
        let state = runner::settings(platform.as_ref());
        let ledger = load_ledger(platform.as_ref()).ok();
        let applied = ledger.as_ref().and_then(|l| l.applied.as_ref());
        Snapshot {
            on: applied.is_some(),
            leftovers: applied.is_none() && ledger.as_ref().is_some_and(|l| !l.is_empty()),
            stamp: applied.map(|a| a.time.clone()).unwrap_or_default(),
            auto_check: state.settings.auto_check.enabled,
            quit_turns_off: state.settings.quit_turns_off,
            interval_hours: state.settings.auto_check.interval_hours,
            lang: crate::lang::resolve(None, state.settings.language),
        }
    }

    fn network(&self) -> u64 {
        network_signature(aidns_system::current().as_ref())
    }

    fn start(&self, work: Work, stop: Arc<AtomicBool>) -> Receiver<Done> {
        let lang = self.snapshot().lang;
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            let platform = aidns_system::current();
            let Ok(network) = aidns_probe::LiveNetwork::system() else {
                return;
            };
            let context = Context {
                platform: platform.as_ref(),
                network: &network,
                lang,
                schedule: &crate::schedule::apply,
            };
            let done = match work {
                Work::Check { repair } => {
                    Done::Check(crate::schedule::run_check(&context, &stop, repair))
                }
                Work::Enable | Work::Disable => Done::Action(change(&context, work, stop)),
            };
            let _ = sender.send(done);
        });
        receiver
    }

    fn set_auto_check(&self, on: bool) -> Result<(), String> {
        let platform = aidns_system::current();
        crate::console::prepare(platform.as_ref())?;
        let mut state = runner::settings(platform.as_ref());
        state.settings.auto_check.enabled = on;
        // A damaged file is replaced only from the settings screen, where it is shown.
        match save_settings(platform.as_ref(), &mut state, false) {
            Ok(true) => Ok(()),
            Ok(false) => Err(state.damage.unwrap_or_default()),
            Err(e) => Err(e.to_string()),
        }
    }
}

fn change(context: &Context, work: Work, stop: Arc<AtomicBool>) -> Outcome {
    if crate::console::prepare(context.platform).is_err() {
        return Outcome::Failure;
    }
    let mut state = runner::settings(context.platform);
    let mut answers = Quiet {
        stop,
        confirm_wanted: state.settings.confirm_changes,
    };
    let mut reporter = ConsoleReporter {
        lang: context.lang,
        screen: Shared::new(Timeline::new(
            Box::new(std::io::sink()),
            context.lang,
            false,
        )),
        quiet: true,
    };
    let action = match work {
        Work::Disable => Action::Disable,
        _ => Action::Enable,
    };
    let options = Options {
        now: aidns_system::unix_now(),
        ..Options::default()
    };
    // A window that is closing can hold the run lock for a moment.
    let mut tries = 20;
    loop {
        let outcome = runner::run(
            action,
            options,
            context,
            &mut reporter,
            &mut answers,
            &mut state,
        )
        .outcome;
        tries -= 1;
        if outcome != Outcome::Busy || tries == 0 {
            return outcome;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// At the first sign-in after a restart: the icon is not going to run, so AI-DNS must not either.
pub fn turn_off_after_restart() -> i32 {
    let platform = aidns_system::current();
    let state = runner::settings(platform.as_ref());
    if !state.settings.quit_turns_off || !crate::schedule::is_on(platform.as_ref()) {
        return 0;
    }
    let lang = crate::lang::resolve(None, state.settings.language);
    let Ok(network) = aidns_probe::LiveNetwork::system() else {
        return 1;
    };
    let context = Context {
        platform: platform.as_ref(),
        network: &network,
        lang,
        schedule: &crate::schedule::apply,
    };
    let outcome = change(&context, Work::Disable, Arc::default());
    let key = if outcome == Outcome::Success {
        "Tray.Notice.OffAfterRestart"
    } else {
        "Tray.Notice.DisableFailed"
    };
    crate::schedule::notify("AI-DNS", &aidns_core::text::get(lang, key));
    outcome as i32
}

fn network_signature(platform: &dyn Platform) -> u64 {
    let mut hasher = DefaultHasher::new();
    for route in platform.default_routes().unwrap_or_default() {
        format!("{route:?}").hash(&mut hasher);
    }
    for adapter in platform.adapters().unwrap_or_default() {
        if adapter.up {
            (adapter.id, adapter.dns).hash(&mut hasher);
        }
    }
    hasher.finish()
}

const ICON_ID: u32 = 1;
const CALLBACK: u32 = WM_APP + 1;
const TIMER: usize = 1;
const CLASS: &str = "AI-DNS-Tray";

struct Shell {
    tray: Tray<Box<dyn Host>>,
    shown: Option<(Look, String)>,
    icon: HICON,
    taskbar_created: u32,
}

impl Host for Box<dyn Host> {
    fn snapshot(&self) -> Snapshot {
        (**self).snapshot()
    }
    fn network(&self) -> u64 {
        (**self).network()
    }
    fn start(&self, work: Work, stop: Arc<AtomicBool>) -> Receiver<Done> {
        (**self).start(work, stop)
    }
    fn set_auto_check(&self, on: bool) -> Result<(), String> {
        (**self).set_auto_check(on)
    }
}

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

/// Runs `f` on the icon's state, unless a message arrived while it is already in use.
fn with_shell<R>(f: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    SHELL.with(|shell| shell.try_borrow_mut().ok()?.as_mut().map(f))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copies text into a fixed field, cut to fit with its terminator.
fn fill(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    let mut length = 0;
    for (slot, unit) in field.iter_mut().zip(text.encode_utf16().take(room)) {
        *slot = unit;
        length += 1;
    }
    field[length] = 0;
}

fn make_icon(look: Look) -> HICON {
    let mut pixels = super::icon(include_bytes!("../../assets/icon-64.rgba"), look);
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let mask = [0u8; 64 * 64 / 8];
    // SAFETY: both buffers match a 64 by 64 icon, 32 and 1 bits per pixel.
    unsafe {
        CreateIcon(
            std::ptr::null_mut(),
            64,
            64,
            1,
            32,
            mask.as_ptr(),
            pixels.as_ptr(),
        )
    }
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    // SAFETY: the structure is plain data for which zero is valid.
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = window;
    data.uID = ICON_ID;
    data
}

fn notify_icon(message: u32, data: &NOTIFYICONDATAW) -> bool {
    // SAFETY: the structure carries its own size and lives through the call.
    unsafe { Shell_NotifyIconW(message, data) != 0 }
}

impl Shell {
    /// Draws the icon again when its look or tooltip changed.
    fn refresh(&mut self, window: HWND, add: bool) {
        let wanted = (self.tray.look(), self.tray.title());
        if !add && self.shown.as_ref() == Some(&wanted) {
            return;
        }
        let icon = make_icon(wanted.0);
        let mut data = data(window);
        data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = icon;
        fill(&mut data.szTip, &wanted.1);
        // At sign-in the taskbar may not be there yet; the next tick tries again.
        let done = notify_icon(if add { NIM_ADD } else { NIM_MODIFY }, &data)
            || notify_icon(NIM_ADD, &data);
        if !self.icon.is_null() {
            // SAFETY: the old icon came from CreateIcon and the taskbar holds its own copy.
            unsafe { DestroyIcon(self.icon) };
        }
        self.icon = icon;
        self.shown = done.then_some(wanted);
    }

    fn notify(window: HWND, notice: &Notice) {
        let mut data = data(window);
        data.uFlags = NIF_INFO;
        fill(&mut data.szInfoTitle, "AI-DNS");
        fill(&mut data.szInfo, notice);
        notify_icon(NIM_MODIFY, &data);
    }
}

fn run_command(window: HWND, command: Command) {
    let result = with_shell(|shell| {
        let result = shell.tray.command(command);
        shell.refresh(window, false);
        (result, shell.tray.is_leaving())
    });
    let Some(((open, notice), leaving)) = result else {
        return;
    };
    // Quitting means the whole program; a window busy changing the system refuses and stays.
    if command == Command::Quit && leaving {
        crate::gui::window::close("AI-DNS");
    }
    if let Some(notice) = notice {
        Shell::notify(window, &notice);
    }
    if open && let Ok(exe) = std::env::current_exe() {
        // A second copy only brings the open window to the front.
        let _ = std::process::Command::new(exe).spawn();
    }
}

fn show_menu(window: HWND) {
    let Some(items) = with_shell(|shell| shell.tray.menu()) else {
        return;
    };
    // SAFETY: the menu is created, shown and destroyed here; its strings are copied by the call.
    let chosen = unsafe {
        let menu = CreatePopupMenu();
        let mut commands = Vec::new();
        for item in items {
            match item {
                Item::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                }
                Item::Title(title) => {
                    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&title).as_ptr());
                }
                Item::Action {
                    command,
                    label,
                    enabled,
                    checked,
                } => {
                    commands.push(command);
                    let flags = MF_STRING
                        | if enabled { 0 } else { MF_GRAYED }
                        | if checked { MF_CHECKED } else { 0 };
                    AppendMenuW(menu, flags, commands.len(), wide(&label).as_ptr());
                    if command == Command::Open {
                        SetMenuDefaultItem(menu, commands.len() as u32, 0);
                    }
                }
            }
        }
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        // Without this the menu stays open after a click elsewhere.
        SetForegroundWindow(window);
        let id = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            window,
            std::ptr::null(),
        );
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
        commands.get((id as usize).wrapping_sub(1)).copied()
    };
    if let Some(command) = chosen {
        run_command(window, command);
    }
}

fn tick(window: HWND) {
    let result = with_shell(|shell| {
        let notice = shell.tray.tick(aidns_system::unix_now());
        shell.refresh(window, false);
        (notice, shell.tray.should_quit())
    });
    let Some((notice, quit)) = result else {
        return;
    };
    if let Some(notice) = notice {
        Shell::notify(window, &notice);
    }
    if quit {
        // SAFETY: the window belongs to this thread.
        unsafe { DestroyWindow(window) };
    }
}

/// # Safety
/// Called by Windows for the hidden window only.
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        CALLBACK => match lparam as u32 {
            WM_LBUTTONUP => run_command(window, Command::Open),
            WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(window),
            _ => {}
        },
        WM_TIMER => tick(window),
        // Asked to close: by the installer, or by taskkill without /F.
        WM_CLOSE => run_command(window, Command::Quit),
        WM_DESTROY => {
            notify_icon(NIM_DELETE, &data(window));
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
        }
        _ => {
            if with_shell(|shell| {
                let restarted = message == shell.taskbar_created;
                if restarted {
                    shell.refresh(window, true);
                }
                restarted
            }) != Some(true)
            {
                // SAFETY: unhandled messages go to the default procedure with their own values.
                return unsafe { DefWindowProcW(window, message, wparam, lparam) };
            }
        }
    }
    0
}

fn create_window(class: &str) -> HWND {
    let class = wide(class);
    let title = wide("AI-DNS tray");
    // SAFETY: the strings outlive the calls; the window is never shown.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let mut definition: WNDCLASSW = std::mem::zeroed();
        definition.lpfnWndProc = Some(procedure);
        definition.hInstance = instance;
        definition.lpszClassName = class.as_ptr();
        RegisterClassW(&definition);
        // A top-level window, not a message-only one: those miss the taskbar's restart.
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    }
}

/// Shows the icon and serves it until the window is destroyed.
fn serve(window: HWND, host: Box<dyn Host>) {
    // SAFETY: the name is NUL-terminated.
    let taskbar_created = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    SHELL.with(|shell| {
        *shell.borrow_mut() = Some(Shell {
            tray: Tray::new(host),
            shown: None,
            icon: std::ptr::null_mut(),
            taskbar_created,
        });
    });
    with_shell(|shell| shell.refresh(window, true));
    // SAFETY: a standard message loop for the window created on this thread.
    unsafe {
        SetTimer(window, TIMER, 1000, None);
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    SHELL.with(|shell| shell.borrow_mut().take());
}

/// The `--tray` process.
pub fn run() -> i32 {
    let Some(_guard) = crate::instance::acquire(&lock_name()) else {
        return 0;
    };
    let window = create_window(CLASS);
    if window.is_null() {
        return 1;
    }
    serve(window, Box::new(SystemHost));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_cut_to_the_field() {
        let mut field = [7u16; 5];
        fill(&mut field, "abcdefgh");
        assert_eq!(field, [97, 98, 99, 100, 0]);
        fill(&mut field, "a");
        assert_eq!(field[..2], [97, 0]);
        assert!(lock_name().starts_with("AI-DNS-Tray-"));
        let platform = aidns_system::current();
        assert_eq!(
            network_signature(platform.as_ref()),
            network_signature(platform.as_ref())
        );
        for look in [Look::Off, Look::On] {
            let icon = make_icon(look);
            assert!(!icon.is_null());
            // SAFETY: the icon was just created.
            unsafe { DestroyIcon(icon) };
        }
    }

    /// What the menu really does when asked to check: reads only.
    #[test]
    #[ignore = "needs the internet"]
    fn the_real_host_reads_and_checks() {
        let host = SystemHost;
        let snapshot = host.snapshot();
        let done = host
            .start(Work::Check { repair: false }, Arc::default())
            .recv_timeout(std::time::Duration::from_secs(120))
            .unwrap();
        let Done::Check(result) = done else {
            panic!("{done:?}")
        };
        assert_eq!(
            result == crate::schedule::CheckResult::NotEnabled,
            !snapshot.on
        );
    }

    /// The message loop with every message the icon handles, short of the menu, which waits for a
    /// click. It needs no taskbar.
    #[test]
    fn the_icon_serves_its_messages_until_closed() {
        let window = create_window("AI-DNS-Tray-messages");
        assert!(!window.is_null());
        // SAFETY: the name is NUL-terminated.
        let taskbar_created = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
        // SAFETY: posting to a window of this thread; the loop reads the queue later.
        unsafe {
            PostMessageW(window, WM_TIMER, TIMER, 0);
            PostMessageW(window, taskbar_created, 0, 0);
            PostMessageW(window, CALLBACK, 0, WM_MOUSEMOVE as LPARAM);
            PostMessageW(window, WM_APP + 2, 0, 0);
            SetTimer(window, 98, 200, Some(use_menu_commands));
        }
        serve(window, Box::new(Idle));
        assert!(with_shell(|_| ()).is_none(), "the state is gone");
    }

    /// # Safety
    /// A timer callback of the test window.
    unsafe extern "system" fn use_menu_commands(window: HWND, _: u32, id: usize, _: u32) {
        // SAFETY: the timer belongs to this window.
        unsafe { KillTimer(window, id) };
        run_command(window, Command::ToggleAutoCheck);
        run_command(window, Command::Check);
        tick(window);
        // SAFETY: posting to a window of this thread.
        unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
    }

    #[test]
    fn the_real_computer_can_be_read() {
        let host = SystemHost;
        assert!(host.snapshot().interval_hours > 0);
        assert_eq!(host.network(), host.network());
    }

    struct Idle;

    impl Host for Idle {
        fn snapshot(&self) -> Snapshot {
            Snapshot {
                on: false,
                leftovers: false,
                stamp: String::new(),
                auto_check: false,
                quit_turns_off: false,
                interval_hours: 1,
                lang: aidns_core::text::Lang::En,
            }
        }
        fn network(&self) -> u64 {
            0
        }
        fn start(&self, _: Work, _: Arc<AtomicBool>) -> Receiver<Done> {
            channel().1
        }
        fn set_auto_check(&self, _: bool) -> Result<(), String> {
            Err("read only".into())
        }
    }

    /// The real window, icon, timer and message loop; closing it must end the loop.
    #[test]
    #[ignore = "needs a desktop with a taskbar"]
    fn shows_a_real_icon_and_closes_on_request() {
        let window = create_window("AI-DNS-Tray-test");
        assert!(!window.is_null());
        let target = window as usize;
        let closer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(2500));
            // SAFETY: posting to a window of another thread is allowed.
            unsafe { PostMessageW(target as HWND, WM_CLOSE, 0, 0) };
        });
        // SAFETY: the timer runs on the thread that owns the window.
        unsafe { SetTimer(window, 99, 1500, Some(check_icon)) };
        serve(window, Box::new(Idle));
        closer.join().unwrap();
        assert!(SEEN.with(std::cell::Cell::get), "the taskbar took the icon");
    }

    thread_local!(static SEEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

    /// # Safety
    /// A timer callback of the test window.
    unsafe extern "system" fn check_icon(window: HWND, _: u32, _: usize, _: u32) {
        let shown = with_shell(|shell| shell.shown.is_some()) == Some(true);
        let mut probe = data(window);
        probe.uFlags = NIF_TIP;
        fill(&mut probe.szTip, "AI-DNS test");
        if shown && notify_icon(NIM_MODIFY, &probe) {
            SEEN.with(|seen| seen.set(true));
        }
        Shell::notify(window, &"AI-DNS test".to_string());
    }
}

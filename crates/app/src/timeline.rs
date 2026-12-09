//! Console output with a clock that keeps running while a step works, so a long step does not look
//! frozen. The running line is rewritten in place and becomes permanent when something else follows.

use std::io::Write;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use aidns_core::text::{self, Lang};
use anstyle::{AnsiColor, Style};

enum Running {
    /// The header of the current step, with the clock behind it.
    Header(String),
    /// The clock on a line of its own, below what the step has said.
    Clock,
}

pub struct Timeline {
    out: Box<dyn Write + Send>,
    lang: Lang,
    /// Whether lines can be rewritten, which needs a terminal.
    rewrites: bool,
    running: Option<Running>,
    drawn: usize,
}

impl Timeline {
    pub fn new(out: Box<dyn Write + Send>, lang: Lang, rewrites: bool) -> Timeline {
        Timeline {
            out,
            lang,
            rewrites,
            running: None,
            drawn: 0,
        }
    }

    fn seconds(&self, elapsed: Duration) -> String {
        let value = format!("{:.1}", elapsed.as_secs_f64());
        text::format(self.lang, "Gui.Time.Seconds", &[value])
    }

    fn ticking_line(&self, elapsed: Duration) -> Option<(String, Style)> {
        let clock = self.seconds(elapsed);
        let bold = Style::new().fg_color(Some(AnsiColor::Cyan.into())).bold();
        let dim = Style::new().fg_color(Some(AnsiColor::BrightBlack.into()));
        match self.running.as_ref()? {
            Running::Header(title) => Some((format!("==> {title}  ({clock})"), bold)),
            Running::Clock => Some((format!("      ({clock})"), dim)),
        }
    }

    fn unwrite(&mut self) {
        if self.drawn > 0 {
            let _ = write!(self.out, "\r{}\r", " ".repeat(self.drawn));
            self.drawn = 0;
        }
    }

    /// Redraws the running line with the current time.
    pub fn tick(&mut self, elapsed: Duration) {
        if !self.rewrites {
            return;
        }
        if let Some((line, style)) = self.ticking_line(elapsed) {
            self.unwrite();
            let _ = write!(self.out, "{style}{line}{style:#}");
            self.drawn = line.chars().count();
            let _ = self.out.flush();
        }
    }

    /// Fixes the time of the running line and leaves it on screen.
    pub fn freeze(&mut self, elapsed: Duration) {
        if self.running.is_some() {
            self.tick(elapsed);
            if self.rewrites {
                let _ = writeln!(self.out);
                self.drawn = 0;
            }
            self.running = None;
        }
    }

    pub fn step(&mut self, title: &str, elapsed: Duration) {
        self.freeze(elapsed);
        let _ = writeln!(self.out);
        self.running = Some(Running::Header(title.to_string()));
        if self.rewrites {
            self.tick(elapsed);
        } else if let Some((line, style)) = self.ticking_line(elapsed) {
            let _ = writeln!(self.out, "{style}{line}{style:#}");
        }
    }

    /// Prints a line of its own; during a step the clock moves below it.
    pub fn line(&mut self, line: &str, elapsed: Duration) {
        if !self.rewrites {
            let _ = writeln!(self.out, "{line}");
            return;
        }
        let in_step = self.running.is_some();
        match self.running {
            Some(Running::Header(_)) => self.freeze(elapsed),
            _ => self.unwrite(),
        }
        let _ = writeln!(self.out, "{line}");
        if in_step {
            self.running = Some(Running::Clock);
            self.tick(elapsed);
        }
    }
}

#[derive(Clone)]
pub struct Shared {
    timeline: Arc<Mutex<Timeline>>,
    started: Instant,
}

impl Shared {
    pub fn new(timeline: Timeline) -> Shared {
        Shared {
            timeline: Arc::new(Mutex::new(timeline)),
            started: Instant::now(),
        }
    }

    /// The standard output, with a thread that keeps the clock running while this value lives.
    pub fn stdout(lang: Lang) -> Shared {
        let rewrites = std::io::IsTerminal::is_terminal(&std::io::stdout());
        let shared = Shared::new(Timeline::new(Box::new(anstream::stdout()), lang, rewrites));
        if rewrites {
            let (weak, started) = (Arc::downgrade(&shared.timeline), shared.started);
            std::thread::spawn(move || {
                while let Some(timeline) = weak.upgrade() {
                    lock(&timeline).tick(started.elapsed());
                    drop(timeline);
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
        }
        shared
    }

    pub fn step(&self, title: &str) {
        lock(&self.timeline).step(title, self.started.elapsed());
    }

    pub fn line(&self, line: &str) {
        lock(&self.timeline).line(line, self.started.elapsed());
    }

    pub fn freeze(&self) {
        lock(&self.timeline).freeze(self.started.elapsed());
    }
}

fn lock(timeline: &Mutex<Timeline>) -> MutexGuard<'_, Timeline> {
    timeline
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[derive(Clone, Default)]
    pub(crate) struct Screen(pub Arc<Mutex<Vec<u8>>>);

    impl Write for Screen {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Screen {
        /// What a terminal would show: colours removed, carriage returns overwrite the line.
        pub(crate) fn shown(&self) -> Vec<String> {
            let raw = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
            let plain = anstream::adapter::strip_str(&raw).to_string();
            plain
                .split('\n')
                .map(|line| {
                    let mut visible: Vec<char> = Vec::new();
                    let mut column = 0;
                    for c in line.chars() {
                        if c == '\r' {
                            column = 0;
                            continue;
                        }
                        if column < visible.len() {
                            visible[column] = c;
                        } else {
                            visible.push(c);
                        }
                        column += 1;
                    }
                    visible
                        .into_iter()
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect()
        }
    }

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn the_clock_runs_with_the_step_and_stops_with_it() {
        let screen = Screen::default();
        let mut timeline = Timeline::new(Box::new(screen.clone()), Lang::En, true);
        timeline.line("before any step", at(0));
        timeline.step("Probe", at(1));
        assert_eq!(screen.shown()[2], "==> Probe  (1.0 s)");
        timeline.tick(at(9));
        assert_eq!(screen.shown()[2], "==> Probe  (9.0 s)");
        timeline.line("  [+] answers: 5", at(41));
        timeline.tick(at(42));
        assert_eq!(
            screen.shown()[2..],
            ["==> Probe  (41.0 s)", "  [+] answers: 5", "      (42.0 s)"]
        );
        timeline.step("Apply", at(43));
        timeline.step("Verify", at(50));
        timeline.freeze(at(55));
        timeline.tick(at(99));
        timeline.line("log", at(99));
        assert_eq!(
            screen.shown(),
            [
                "before any step",
                "",
                "==> Probe  (41.0 s)",
                "  [+] answers: 5",
                "      (43.0 s)",
                "",
                "==> Apply  (50.0 s)",
                "",
                "==> Verify  (55.0 s)",
                "log",
                "",
            ]
        );
    }

    #[test]
    fn redirected_output_has_no_running_line() {
        let screen = Screen::default();
        let mut timeline = Timeline::new(Box::new(screen.clone()), Lang::En, false);
        timeline.step("Probe", at(1));
        timeline.tick(at(5));
        timeline.line("  [+] done", at(6));
        timeline.freeze(at(7));
        assert_eq!(screen.shown(), ["", "==> Probe  (1.0 s)", "  [+] done", ""]);
        let shared = Shared::new(Timeline::new(Box::new(screen), Lang::Ru, false));
        shared.step("Шаг");
        shared.line("строка");
        shared.freeze();
    }
}

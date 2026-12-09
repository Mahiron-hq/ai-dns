//! Remembers where the window was and puts it back where the user can see it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const DEFAULT_SIZE: [f32; 2] = [560.0, 720.0];

const FILE: &str = "window.json";
const SETTLE: Duration = Duration::from_secs(1);
const TITLE_BAR: f32 = 40.0;
const GRAB: f32 = 100.0;
const LIMIT: f32 = 20_000.0;

fn data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("AI-DNS").join("data"))
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
        Some(base.join("ai-dns"))
    }
}

/// Where the window was, in points: outer position and inner size.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Geometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

/// The desktop in points, all monitors together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Desktop {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub size: [f32; 2],
    pub position: Option<[f32; 2]>,
    pub maximized: bool,
}

/// What the window reports about itself in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    pub position: [f32; 2],
    pub size: [f32; 2],
    pub minimized: bool,
    pub maximized: bool,
}

impl Geometry {
    fn usable(&self, min: [f32; 2]) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite() && v.abs() < LIMIT)
            && self.width >= min[0]
            && self.height >= min[1]
    }
}

/// The size and position to open with: what was saved when it still fits the desktop, else the
/// default size in the middle of the screen.
pub fn place(saved: Option<Geometry>, desktop: Option<Desktop>, min: [f32; 2]) -> Placement {
    let saved = saved.filter(|g| g.usable(min));
    let wanted = saved.map_or(DEFAULT_SIZE, |g| [g.width, g.height]);
    let fit = |value: f32, floor: f32, room: Option<f32>| match room {
        Some(room) => value.min(room).max(floor),
        None => value.max(floor),
    };
    let size = [
        fit(wanted[0], min[0], desktop.map(|d| d.width - 20.0)),
        fit(wanted[1], min[1], desktop.map(|d| d.height - 80.0)),
    ];
    let position = saved.and_then(|g| {
        let visible = match desktop {
            Some(d) => {
                g.x + size[0] - GRAB >= d.left
                    && g.x + GRAB <= d.left + d.width
                    && g.y >= d.top
                    && g.y + TITLE_BAR <= d.top + d.height
            }
            None => true,
        };
        visible.then_some([g.x, g.y])
    });
    Placement {
        size,
        position,
        maximized: saved.is_some_and(|g| g.maximized),
    }
}

/// Follows the window and writes its place down a moment after the user stops moving it.
pub struct Tracker {
    path: Option<PathBuf>,
    min: [f32; 2],
    current: Option<Geometry>,
    written: Option<Geometry>,
    changed: Instant,
}

impl Tracker {
    pub fn new(path: Option<PathBuf>, min: [f32; 2], saved: Option<Geometry>) -> Tracker {
        Tracker {
            path,
            min,
            current: saved,
            written: saved,
            changed: Instant::now(),
        }
    }

    /// The file in the program's data folder of the user. The state file of 4.0 builds that
    /// remembered a minimized window as a tiny one is removed.
    pub fn file() -> Option<PathBuf> {
        let dir = data_dir()?;
        let _ = std::fs::remove_file(dir.join("app.ron"));
        Some(dir.join(FILE))
    }

    pub fn load(path: Option<&PathBuf>) -> Option<Geometry> {
        let bytes = std::fs::read(path?).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// A minimized window reports a size of nothing at a place far off screen: ignored.
    pub fn observe(&mut self, seen: Seen, now: Instant) {
        if seen.minimized {
            return;
        }
        let mut next = self.current.unwrap_or(Geometry {
            x: seen.position[0],
            y: seen.position[1],
            width: seen.size[0],
            height: seen.size[1],
            maximized: false,
        });
        next.maximized = seen.maximized;
        if !seen.maximized {
            next.x = seen.position[0];
            next.y = seen.position[1];
            next.width = seen.size[0];
            next.height = seen.size[1];
        }
        if !next.usable(self.min) || Some(next) == self.current {
            return;
        }
        self.current = Some(next);
        self.changed = now;
    }

    pub fn pending(&self) -> bool {
        self.current != self.written
    }

    /// Writes the place when it has been the same for a moment, or at once when `force`.
    pub fn flush(&mut self, now: Instant, force: bool) {
        if self.current == self.written || !(force || now.duration_since(self.changed) >= SETTLE) {
            return;
        }
        let (Some(path), Some(current)) = (&self.path, self.current) else {
            return;
        };
        let written = path
            .parent()
            .is_none_or(|dir| std::fs::create_dir_all(dir).is_ok())
            && serde_json::to_vec(&current)
                .ok()
                .is_some_and(|bytes| std::fs::write(path, bytes).is_ok());
        if written {
            self.written = Some(current);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: [f32; 2] = [440.0, 480.0];

    fn desktop() -> Desktop {
        Desktop {
            left: 0.0,
            top: 0.0,
            width: 1536.0,
            height: 864.0,
        }
    }

    fn geometry(x: f32, y: f32, width: f32, height: f32) -> Geometry {
        Geometry {
            x,
            y,
            width,
            height,
            maximized: false,
        }
    }

    fn seen(position: [f32; 2], size: [f32; 2]) -> Seen {
        Seen {
            position,
            size,
            minimized: false,
            maximized: false,
        }
    }

    #[test]
    fn without_a_saved_place_the_default_size_fits_a_small_screen() {
        let roomy = place(None, Some(desktop()), MIN);
        assert_eq!(roomy.size, [560.0, 720.0]);
        assert_eq!(roomy.position, None);
        let small = Desktop {
            height: 600.0,
            ..desktop()
        };
        assert_eq!(place(None, Some(small), MIN).size, [560.0, 520.0]);
        let tiny = Desktop {
            width: 300.0,
            height: 300.0,
            ..desktop()
        };
        assert_eq!(place(None, Some(tiny), MIN).size, MIN);
        assert_eq!(place(None, None, MIN).size, DEFAULT_SIZE);
    }

    #[test]
    fn a_saved_place_is_used_when_it_is_visible_and_big_enough() {
        let kept = place(
            Some(geometry(100.0, 50.0, 600.0, 700.0)),
            Some(desktop()),
            MIN,
        );
        assert_eq!(kept.size, [600.0, 700.0]);
        assert_eq!(kept.position, Some([100.0, 50.0]));
        let mut maximized = geometry(100.0, 50.0, 600.0, 700.0);
        maximized.maximized = true;
        assert!(place(Some(maximized), Some(desktop()), MIN).maximized);
    }

    #[test]
    fn broken_or_off_screen_places_are_not_used() {
        let nothing = geometry(-16000.0, -16000.0, 0.0, 0.0);
        let placed = place(Some(nothing), Some(desktop()), MIN);
        assert_eq!((placed.size, placed.position), (DEFAULT_SIZE, None));
        let small = geometry(10.0, 10.0, 112.0, 112.0);
        assert_eq!(place(Some(small), Some(desktop()), MIN).size, DEFAULT_SIZE);
        let not_a_number = geometry(f32::NAN, 0.0, 600.0, 700.0);
        assert_eq!(place(Some(not_a_number), None, MIN).position, None);
        let gone = geometry(5000.0, 100.0, 600.0, 700.0);
        let placed = place(Some(gone), Some(desktop()), MIN);
        assert_eq!((placed.size, placed.position), ([600.0, 700.0], None));
        let above = geometry(100.0, -300.0, 600.0, 700.0);
        assert_eq!(place(Some(above), Some(desktop()), MIN).position, None);
        let huge = geometry(0.0, 0.0, 5000.0, 4000.0);
        assert_eq!(
            place(Some(huge), Some(desktop()), MIN).size,
            [1516.0, 784.0]
        );
    }

    #[test]
    fn a_minimized_window_does_not_overwrite_the_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("window.json");
        let start = Instant::now();
        let mut tracker = Tracker::new(Some(path.clone()), MIN, None);
        tracker.observe(seen([100.0, 80.0], [600.0, 700.0]), start);
        tracker.observe(
            Seen {
                position: [-32000.0, -32000.0],
                size: [0.0, 0.0],
                minimized: true,
                maximized: false,
            },
            start,
        );
        tracker.observe(seen([-32000.0, -32000.0], [0.0, 0.0]), start);
        tracker.flush(start, true);
        let saved = Tracker::load(Some(&path)).unwrap();
        assert_eq!(saved, geometry(100.0, 80.0, 600.0, 700.0));
    }

    #[test]
    fn the_place_is_written_after_a_moment_and_again_when_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deeper").join("window.json");
        let start = Instant::now();
        let mut tracker = Tracker::new(Some(path.clone()), MIN, None);
        tracker.observe(seen([10.0, 20.0], [500.0, 600.0]), start);
        tracker.flush(start, false);
        assert!(!path.exists(), "too early");
        tracker.flush(start + Duration::from_secs(2), false);
        assert_eq!(
            Tracker::load(Some(&path)),
            Some(geometry(10.0, 20.0, 500.0, 600.0))
        );
        let later = start + Duration::from_secs(3);
        tracker.observe(
            Seen {
                maximized: true,
                ..seen([0.0, 0.0], [1536.0, 864.0])
            },
            later,
        );
        tracker.flush(later, true);
        let saved = Tracker::load(Some(&path)).unwrap();
        assert!(saved.maximized);
        assert_eq!(
            (saved.width, saved.height),
            (500.0, 600.0),
            "the normal size stays"
        );
    }

    #[test]
    fn a_missing_or_damaged_file_means_no_saved_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("window.json");
        assert_eq!(Tracker::load(Some(&path)), None);
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(Tracker::load(Some(&path)), None);
        assert_eq!(Tracker::load(None), None);
        let mut tracker = Tracker::new(None, MIN, None);
        tracker.observe(seen([0.0, 0.0], [600.0, 700.0]), Instant::now());
        tracker.flush(Instant::now(), true);
    }
}

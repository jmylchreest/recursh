//! Only the indicator runs on a worker. History stays on the calling thread.
use super::{Position, Screen, clip};
use crate::config::{Config, Motion, Theme};
use crossterm::{
    cursor::{MoveTo, MoveToColumn},
    queue,
    terminal::{self, Clear, ClearType},
};
use std::{
    fs::OpenOptions,
    io::{self, Write},
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};

const DELAY: Duration = Duration::from_millis(120);

pub fn loading<T>(interactive: bool, work: impl FnOnce() -> T) -> T {
    if !interactive {
        return work();
    }
    let animate = Config::load().is_ok_and(|c| {
        c.ui.theme == Theme::Rich
            && super::session::Session::detect().motion(c.ui.motion) != Motion::Off
    }) && crate::color::rgb();
    run("Loading history", None, animate, work).0
}

impl Screen {
    pub(super) fn working<T>(&mut self, label: &'static str, work: impl FnOnce() -> T) -> T {
        let target = if self.expanded {
            let height = u16::try_from(self.lines.len()).unwrap_or(0);
            if height < self.panel_height + 5 {
                return work();
            }
            let row = if self.ui.position == Position::Above {
                height - self.panel_height.max(1) - 2
            } else {
                self.panel_height.max(1) + 1
            };
            Some(row)
        } else {
            None
        };
        let (value, shown) = run(
            label,
            target,
            self.glow
                .as_ref()
                .is_some_and(|g| g.effect() != Motion::Off),
            work,
        );
        if shown {
            self.lines.clear();
        }
        value
    }
}

fn run<T>(
    label: &'static str,
    row: Option<u16>,
    animate: bool,
    work: impl FnOnce() -> T,
) -> (T, bool) {
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel::<()>();
        let worker = std::thread::Builder::new().spawn_scoped(scope, move || {
            if rx.recv_timeout(DELAY) != Err(RecvTimeoutError::Timeout) {
                return false;
            }
            let Ok(mut tty) = OpenOptions::new().write(true).open("/dev/tty") else {
                return false;
            };
            let start = Instant::now();
            loop {
                if paint(&mut tty, label, row, animate.then(|| start.elapsed())).is_err() {
                    break;
                }
                if !animate {
                    let _ = rx.recv();
                    break;
                }
                if rx.recv_timeout(Duration::from_millis(50)) != Err(RecvTimeoutError::Timeout) {
                    break;
                }
            }
            let _ = paint(&mut tty, "", row, None);
            true
        });
        let result = work();
        drop(tx);
        (result, worker.is_ok_and(|w| w.join().unwrap_or(false)))
    })
}

fn paint(
    out: &mut impl Write,
    label: &str,
    row: Option<u16>,
    elapsed: Option<Duration>,
) -> io::Result<()> {
    let (w, h) = terminal::size()?;
    let mut frame = Vec::new();
    if let Some(y) = row {
        if y + 1 >= h {
            return Ok(());
        }
        for line in [y - 1, y + 1, y] {
            queue!(frame, MoveTo(0, line), Clear(ClearType::CurrentLine))?;
        }
    } else {
        queue!(frame, MoveToColumn(0), Clear(ClearType::CurrentLine))?;
    }
    let text = clip(label, w);
    if let Some(t) = elapsed {
        let peak = (t.as_secs_f32() * 20.) % 24. - 4.;
        for (i, c) in (0u16..).zip(text.chars()) {
            let distance = (f32::from(i) - peak).abs();
            let style = if distance < 1.5 {
                "1"
            } else if distance < 3.5 {
                "22"
            } else {
                "2"
            };
            write!(frame, "\x1b[0;{style}m{c}")?;
        }
        frame.extend_from_slice(b"\x1b[0m");
    } else {
        frame.extend_from_slice(text.as_bytes());
    }
    out.write_all(&frame)?;
    out.flush()
}

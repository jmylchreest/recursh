//! The input stays one text run so styling never splits a grapheme.
//! Only the empty trailing cells need individually positioned highlights.
use crate::config::{Motion, Theme, Ui};
use crossterm::{
    cursor::{MoveTo, MoveToColumn},
    queue,
};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthStr;

type Rgb = [u8; 3];
#[derive(Clone, Copy)]
pub enum Pulse {
    Open,
    Edit,
    Refresh,
    Scope,
    Select,
}

impl Pulse {
    const fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Open => 150,
            Self::Edit => 230,
            Self::Refresh => 550,
            Self::Scope => 300,
            Self::Select => 90,
        })
    }
}

pub struct Glow {
    motion: Motion,
    light: bool,
    start: Instant,
    pulse: Pulse,
    input: String,
    row: Option<u16>,
    accent: Rgb,
    width: u16,
    previous: Vec<Rgb>,
    next: Option<Instant>,
}

impl Glow {
    pub fn new(ui: &Ui) -> Option<Self> {
        if ui.theme != Theme::Aurora || !crate::color::rgb() {
            return None;
        }
        let light = std::env::var("COLORFGBG")
            .ok()
            .and_then(|s| s.rsplit(';').next()?.parse::<u8>().ok())
            .is_some_and(|bg| matches!(bg, 7 | 9..=15));
        Some(Self::with_palette(ui.motion, light))
    }
    fn with_palette(motion: Motion, light: bool) -> Self {
        Self {
            motion,
            light,
            start: Instant::now(),
            pulse: Pulse::Open,
            input: String::new(),
            row: None,
            accent: [0; 3],
            width: 0,
            previous: Vec::new(),
            next: None,
        }
    }
    pub fn trigger(&mut self, pulse: Pulse) {
        self.pulse = pulse;
        self.start = Instant::now();
    }
    pub const fn deadline(&self) -> Option<Instant> {
        self.next
    }
    pub fn reset(&mut self, input: &str, width: u16, row: Option<u16>, empty: bool, shared: bool) {
        let width = width.saturating_sub(1);
        input.clone_into(&mut self.input);
        self.row = row;
        self.accent = match (empty, shared) {
            (true, _) => [236, 157, 55],
            (false, true) => [56, 198, 180],
            _ => [81, 157, 226],
        };

        self.width = width;
        self.previous.clear();
    }

    fn background(&self, col: u16, elapsed: Duration) -> Rgb {
        let base = if self.light {
            [238, 244, 247]
        } else {
            [13, 24, 34]
        };
        let t = elapsed.as_secs_f32();
        let phase = if self.motion == Motion::Off {
            1.
        } else {
            (t / self.pulse.duration().as_secs_f32().max(0.001)).min(1.)
        };
        let x = f32::from(col) / f32::from(self.width.max(1));
        let pulse = match self.pulse {
            Pulse::Open | Pulse::Refresh => (x - phase).abs().mul_add(-5., 1.).max(0.),
            Pulse::Edit => (1. - f32::from(col.saturating_sub(1)) / 9.).max(0.),
            Pulse::Scope | Pulse::Select => 1.,
        };
        let ambient = if self.motion == Motion::Ambient {
            0.045 * t.mul_add(1.7, -x * 13.).cos().max(0.).powi(6)
        } else {
            0.
        };
        let intensity = (0.17 * pulse).mul_add(1. - phase, 0.06 + ambient);
        blend(base, self.accent, intensity)
    }

    pub fn paint(&mut self, out: &mut Vec<u8>, now: Instant) -> io::Result<()> {
        let elapsed = now.saturating_duration_since(self.start);
        let active = elapsed < self.pulse.duration();
        self.next = match self.motion {
            Motion::Off => None,
            Motion::Subtle if !active => None,
            _ => Some(now + Duration::from_millis(if active { 33 } else { 125 })),
        };
        let used = u16::try_from(self.input.width()).unwrap_or(self.width);
        let space = self.width.saturating_sub(used);
        let tail = if self.row.is_some() {
            space
        } else {
            space.min(2)
        };
        let mut changed = false;
        let mut last = None;
        let mut last_color = None;
        for i in 0..=tail {
            let color = self.background(i, elapsed);
            let index = usize::from(i);
            if self.previous.get(index) == Some(&color) {
                continue;
            }
            if index == self.previous.len() {
                self.previous.push(color);
            } else {
                self.previous[index] = color;
            }
            let col = if i == 0 { 0 } else { used + i - 1 };
            if last != Some(i) {
                if let Some(row) = self.row {
                    queue!(out, MoveTo(col, row))?;
                } else {
                    queue!(out, MoveToColumn(col))?;
                }
            }
            last = Some(i + 1);
            if !changed {
                out.extend_from_slice(if self.light {
                    b"\x1b[38;2;15;32;44m"
                } else {
                    b"\x1b[38;2;229;242;248m"
                });
                changed = true;
            }
            if last_color == Some(color) {
                out.push(b' ');
                continue;
            }
            last_color = Some(color);
            let [r, g, b] = color;
            write!(
                out,
                "\x1b[48;2;{r};{g};{b}m{}",
                if i == 0 { &self.input } else { " " }
            )?;
        }
        if changed {
            out.extend_from_slice(b"\x1b[0m");
        }
        Ok(())
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "interpolation stays between two byte values"
)]
fn blend(base: Rgb, tint: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| {
        let a = f32::from(base[i]);
        (f32::from(tint[i]) - a).mul_add(t, a).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_frames_and_deadlines() -> io::Result<()> {
        for motion in [Motion::Subtle, Motion::Off, Motion::Ambient] {
            let mut glow = Glow::with_palette(motion, false);
            glow.reset("Recursh > 界", 80, Some(0), false, true);
            let mut frame = Vec::new();
            let now = glow.start;
            glow.paint(&mut frame, now)?;
            assert_ne!(frame, [0u8; 0]);
            assert_eq!(glow.deadline().is_some(), motion != Motion::Off);
            frame.clear();
            glow.paint(&mut frame, now)?;
            assert_eq!(frame, [0u8; 0]);
            glow.paint(&mut frame, now + Duration::from_secs(1))?;
            assert_eq!(glow.deadline().is_some(), motion == Motion::Ambient);
            if motion == Motion::Off {
                assert_eq!(frame, [0u8; 0]);
            }
        }
        Ok(())
    }
}

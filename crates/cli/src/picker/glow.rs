//! The input stays one text run so styling never splits a grapheme.
//! Only the empty trailing cells need individually positioned highlights.
mod curtain;
pub mod pixels;
mod scene;
use super::palette::{Colors, bright};
use super::session::Session;
use crate::config::{Motion, Theme, Ui};
use crossterm::{
    cursor::{MoveTo, MoveToColumn},
    queue,
};
use std::{
    io::{self, Write},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use unicode_width::UnicodeWidthStr;

type Rgb = [u8; 3];

/// A cheap integer hash for animation jitter, kept beside its only consumers.
#[allow(clippy::cast_precision_loss, reason = "a bounded hash ratio")]
pub(super) fn noise(mut n: u32) -> f32 {
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
    (n ^ (n >> 16)) as f32 / u32::MAX as f32
}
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
            Self::Open => 650,
            Self::Edit => 230,
            Self::Refresh => 550,
            Self::Scope => 300,
            Self::Select => 90,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Playback {
    motion: Motion,
    effect: Motion,
    padded: bool,
    origin: Instant,
    start: Instant,
    pulse: Pulse,
}

pub struct Glow {
    session: Session,
    motion: Motion,
    light: bool,
    origin: Instant,
    start: Instant,
    pulse: Pulse,
    input: String,
    used: u16,
    row: Option<u16>,
    accent: Rgb,
    width: u16,
    previous: Vec<Rgb>,
    fine: Vec<([Rgb; 2], &'static str)>,
    colors: Colors,
    header: Option<(u16, String)>,
    last_edge: Option<u128>,
    pixels: bool,
    image_id: u32,
    padding: Option<[u16; 2]>,
    bands: Vec<Rgb>,
    next: Option<Instant>,
}

impl Glow {
    pub fn new(ui: &Ui) -> Option<Self> {
        if ui.theme != Theme::Rich || !crate::color::rgb() {
            return None;
        }
        let light = std::env::var("COLORFGBG")
            .ok()
            .and_then(|s| s.rsplit(';').next()?.parse::<u8>().ok())
            .is_some_and(|bg| matches!(bg, 7 | 9..=15));
        let colors = Colors::resolve(&ui.palette, light);
        let mut glow = Self::with_palette(ui.motion, bright(colors.base));
        glow.colors = colors;
        glow.session = Session::detect();
        glow.pixels = glow.session.pixels(ui.motion);
        Some(glow)
    }
    fn with_palette(motion: Motion, light: bool) -> Self {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            ^ std::process::id();
        Self::seeded(motion, light, seed)
    }

    fn seeded(motion: Motion, light: bool, seed: u32) -> Self {
        // Offset only the sky clock. Input pulses still start at zero, and
        // playback already carries the origin through settings previews.
        let start = Instant::now();
        let phase = Duration::from_secs_f32(noise(seed) * 300.);
        Self {
            session: Session::default(),
            motion,
            light,
            colors: Colors::standard(light),
            header: None,
            last_edge: None,
            pixels: false,
            image_id: pixels::IMAGE,
            origin: start.checked_sub(phase).unwrap_or(start),
            start,
            pulse: Pulse::Open,
            input: String::new(),
            used: 0,
            row: None,
            accent: [0; 3],
            width: 0,
            previous: Vec::new(),
            fine: Vec::new(),
            padding: None,
            bands: Vec::new(),
            next: None,
        }
    }
    pub(super) const fn effect(&self) -> Motion {
        self.effect_for(self.padding.is_some())
    }
    const fn effect_for(&self, padded: bool) -> Motion {
        match self.session.motion(self.motion) {
            Motion::Auto if self.pixels && padded => Motion::Fine,
            Motion::Auto => Motion::Subtle,
            other => other,
        }
    }

    pub(super) fn session_label(&self) -> String {
        self.session.label()
    }

    pub(super) fn motion_changed(&self, ui: &Ui) -> bool {
        ui.theme != Theme::Rich || ui.motion != self.motion
    }

    pub(super) const fn playback(&self) -> Playback {
        Playback {
            motion: self.motion,
            effect: self.effect(),
            padded: self.padding.is_some(),
            origin: self.origin,
            start: self.start,
            pulse: self.pulse,
        }
    }

    pub(super) fn resume(&mut self, previous: Playback) {
        // Auto can resolve to the explicitly selected animation on this terminal.
        if self.motion == previous.motion || self.effect_for(previous.padded) == previous.effect {
            self.origin = previous.origin;
            self.start = previous.start;
            self.pulse = previous.pulse;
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
        self.used = u16::try_from(input.width()).unwrap_or(width);
        self.row = row;
        self.accent = match (empty, shared) {
            (true, _) => [236, 157, 55],
            (false, true) => self.colors.primary,
            _ => self.colors.secondary,
        };

        self.width = width;
        self.last_edge = None;
        self.previous.clear();
        self.fine.clear();
    }

    // Inline hints already contain styling. Count text cells before adding ANSI.
    pub fn inline(&mut self, start: u16, text: &str, cells: u16) {
        self.input
            .push_str(&" ".repeat(usize::from(start.saturating_sub(self.used))));
        self.input.push_str(text);
        self.used = start.saturating_add(cells);
    }

    const fn base(&self) -> Rgb {
        self.colors.base
    }

    pub fn muted(&self, text: &str) -> String {
        let [r, g, b] = blend(self.colors.ink, self.base(), 0.24);
        format!("\x1b[38;2;{r};{g};{b}m{text}\x1b[39m")
    }

    pub fn selected(&self, text: &str) -> String {
        let [r, g, b] = self.colors.selection;
        let ink = if bright(self.colors.selection) {
            "16;21;36"
        } else {
            "250;250;250"
        };
        format!("\x1b[48;2;{r};{g};{b};38;2;{ink};1m{text}\x1b[0m")
    }

    pub fn header_row(&self) -> Option<u16> {
        self.header.as_ref().map(|(row, _)| *row)
    }

    pub fn header(&mut self, location: Option<(u16, &str)>, frame: &mut Vec<u8>) -> io::Result<()> {
        if self
            .header
            .as_ref()
            .map(|(row, title)| (*row, title.as_str()))
            != location
        {
            if self.pixels && location.is_none() {
                pixels::clear_edge(frame)?;
            }
            self.header = location.map(|(row, title)| (row, title.to_owned()));
            self.last_edge = None;
        }
        Ok(())
    }

    fn edge_color(&self, x: f32, t: f32) -> Rgb {
        let wave = (x.mul_add(8., -t * 0.6)).sin().mul_add(0.5, 0.5);
        let hue = blend(self.colors.primary, self.colors.secondary, wave);
        let intensity = (x.mul_add(13., t * 0.75)).cos().mul_add(0.16, 0.5);
        blend(self.base(), hue, intensity)
    }

    fn paint_edge(&mut self, out: &mut Vec<u8>, now: Instant) -> io::Result<()> {
        let (Some((header_row, heading)), Some(row)) = (&self.header, self.row) else {
            return Ok(());
        };
        if self.width == 0 || self.effect() == Motion::Off {
            return Ok(());
        }
        let elapsed = if self.effect() == Motion::Subtle {
            now.saturating_duration_since(self.start)
                .min(self.pulse.duration())
        } else {
            now.saturating_duration_since(self.origin)
        };
        let tick = elapsed.as_millis() / 100;
        if self.last_edge == Some(tick) {
            return Ok(());
        }
        self.last_edge = Some(tick);
        let clock = elapsed.as_secs_f32();
        queue!(out, MoveTo(0, *header_row))?;
        if self.pixels {
            self.edge_pixels(out, clock)?;
        } else {
            let [fr, fg, fb] = self.colors.ink;
            // Font-dependent underlines can cross descenders. Tint the cells instead.
            write!(out, "\x1b[38;2;{fr};{fg};{fb}m")?;
            // Header labels are ASCII. Keep each label in one run.
            let mut x = 0;
            for part in heading.split_inclusive(' ') {
                let edge = self.edge_color(f32::from(x) / f32::from(self.width), clock);
                let [r, g, b] = blend(self.base(), edge, 0.16);
                write!(out, "\x1b[48;2;{r};{g};{b}m{part}")?;
                x += u16::try_from(part.len()).unwrap_or_default();
            }
            out.extend_from_slice(b"\x1b[0m");
        }
        queue!(out, MoveTo(0, row))?;
        Ok(())
    }

    pub fn code(&self, text: &str) -> String {
        let [r, g, b] = blend(self.base(), self.colors.selection, 0.12);
        let [fr, fg, fb] = self.colors.ink;
        format!("\x1b[38;2;{fr};{fg};{fb};48;2;{r};{g};{b}m{text}\x1b[0m")
    }

    pub fn section(&self, text: &str) -> String {
        let [r, g, b] = self.base();
        let [ar, ag, ab] = self.colors.accent;
        format!("\x1b[1;38;2;{ar};{ag};{ab};48;2;{r};{g};{b}m{text}\x1b[0m")
    }

    pub fn prompt_line(&self, text: &str, width: u16) -> String {
        if self.pixels && matches!(self.motion, Motion::Auto | Motion::Fine) {
            let [r, g, b] = self.colors.ink;
            format!("\x1b[49;38;2;{r};{g};{b}m{text}\x1b[0m")
        } else {
            self.band(text, width)
        }
    }

    pub fn band(&self, text: &str, width: u16) -> String {
        let [r, g, b] = self.base();
        let [fr, fg, fb] = self.colors.ink;
        let pad = usize::from(width.saturating_sub(1)).saturating_sub(text.width());
        format!(
            "\x1b[38;2;{fr};{fg};{fb}m\x1b[48;2;{r};{g};{b}m{text}{}\x1b[0m",
            " ".repeat(pad)
        )
    }

    pub fn set_padding(&mut self, rows: Option<[u16; 2]>) {
        self.padding = rows;
        self.bands.clear();
    }

    // Paint only blank cells in the two margins. Keep every text run intact.
    fn paint_padding(
        &mut self,
        out: &mut Vec<u8>,
        elapsed: Duration,
        clock: f32,
    ) -> io::Result<bool> {
        let Some(rows) = self.padding else {
            return Ok(false);
        };
        let mut changed = false;
        let mut index = 0;
        for (side, row) in rows.into_iter().enumerate() {
            let mut previous = None;
            for x in (0..self.width).step_by(2) {
                let pos = if side == 0 { x } else { x.saturating_sub(3) };
                let color = self.background(
                    f32::from(pos),
                    elapsed,
                    clock,
                    if side == 0 { 0.11 } else { 0.25 },
                );
                let count = (self.width - x).min(2);
                if self.bands.get(index) == Some(&color) {
                    previous = None;
                } else {
                    if self.bands.len() == index {
                        self.bands.push(color);
                    } else {
                        self.bands[index] = color;
                    }
                    if previous.is_none() {
                        queue!(out, MoveTo(x, row))?;
                    }
                    if previous != Some(color) {
                        let [r, g, b] = color;
                        write!(out, "\x1b[48;2;{r};{g};{b}m")?;
                    }
                    out.extend_from_slice(&b"  "[..usize::from(count)]);
                    previous = Some(color);
                    changed = true;
                }
                index += 1;
            }
        }
        Ok(changed)
    }

    #[cfg(test)]
    pub const fn gallery_slot(&mut self, slot: u32) {
        self.image_id = pixels::IMAGE + 2 + slot;
    }
    #[cfg(test)]
    pub const fn uses_pixels(&self) -> bool {
        self.pixels
    }
    pub fn clear_image(&self, out: &mut impl Write) -> io::Result<()> {
        if self.pixels {
            pixels::clear(out, self.image_id)?;
        }
        Ok(())
    }
    fn quadrants(&mut self, out: &mut Vec<u8>, elapsed: Duration, clock: f32) -> io::Result<()> {
        let used = self.used;
        let mut index = 0;
        let mut changed = false;
        for (band, row) in [
            (0, self.padding.map(|p| p[0])),
            (1, self.row),
            (2, self.padding.map(|p| p[1])),
        ] {
            if band != 1 && row.is_none() {
                continue;
            }
            let mut next = None;
            let y = [0.085, 0.175, 0.265][band];
            for x in 0..self.width {
                if band == 1 && x > 0 && x < used {
                    continue;
                }
                let text = band == 1 && x == 0 && used > 0;
                let col = f32::from(x);
                let colors = if text {
                    ([self.colors.ink, self.base()], "")
                } else {
                    pixels::quadrant(
                        [(0.25, y), (0.75, y), (0.25, y + 0.045), (0.75, y + 0.045)]
                            .map(|(dx, v)| self.background(col + dx, elapsed, clock, v)),
                    )
                };
                if self.fine.get(index) != Some(&colors) {
                    if index == self.fine.len() {
                        self.fine.push(colors);
                    } else {
                        self.fine[index] = colors;
                    }
                    if next != Some(x) {
                        if let Some(row) = row {
                            queue!(out, MoveTo(x, row))?;
                        } else {
                            queue!(out, MoveToColumn(x))?;
                        }
                    }
                    let [[red, green, blue], [br, bg, bb]] = colors.0;
                    write!(
                        out,
                        "\x1b[38;2;{red};{green};{blue};48;2;{br};{bg};{bb}m{}",
                        if text { &self.input } else { colors.1 }
                    )?;
                    next = Some(if text { used } else { x + 1 });
                    changed = true;
                }
                index += 1;
            }
        }
        if changed {
            out.extend_from_slice(b"\x1b[0m");
            if let Some(row) = self.row {
                queue!(out, MoveTo(0, row))?;
            }
        }
        Ok(())
    }

    fn background(&self, col: f32, elapsed: Duration, clock: f32, y: f32) -> Rgb {
        self.column(col, elapsed, clock)(y)
    }

    fn column(&self, col: f32, elapsed: Duration, clock: f32) -> impl Fn(f32) -> Rgb + '_ {
        let base = self.base();
        let t = elapsed.as_secs_f32();
        let phase = if self.effect() == Motion::Off {
            1.
        } else {
            (t / self.pulse.duration().as_secs_f32().max(0.001)).min(1.)
        };
        let x = col / f32::from(self.width.max(1));
        let pulse = match self.pulse {
            Pulse::Open | Pulse::Refresh => (x - phase).abs().mul_add(-5., 1.).max(0.),
            Pulse::Edit => (1. - (phase.mul_add(-12., col)).abs() / 8.).max(0.),
            Pulse::Scope | Pulse::Select => 1.,
        };
        let ambient = if self.motion == Motion::Ambient {
            0.045 * t.mul_add(1.7, -x * 13.).cos().max(0.).powi(6)
        } else {
            0.
        };
        let intensity = (0.17 * pulse).mul_add(1. - phase, ambient);
        let scene =
            (self.effect() == Motion::Fine).then(|| scene::Column::new(x, clock, &self.colors));
        move |y| {
            let base = scene.as_ref().map_or(base, |scene| {
                let sample = |dy| scene.sample(y + dy, &self.colors);
                let sky = if self.pixels && self.padding.is_some() {
                    sample(0.)
                } else {
                    blend(sample(-0.019), sample(0.019), 0.5)
                };
                if self.light {
                    blend(base, sky, 0.26)
                } else if matches!(scene, scene::Column::Ember { .. }) {
                    // Keep the brightest part of the fire below the input text.
                    blend(
                        base,
                        sky,
                        0.36_f32.mul_add(((y - 0.24) / 0.09).clamp(0., 1.), 0.5),
                    )
                } else {
                    blend(base, sky, 0.56)
                }
            });
            blend(base, self.accent, intensity)
        }
    }

    pub fn paint(&mut self, out: &mut Vec<u8>, now: Instant) -> io::Result<()> {
        self.paint_edge(out, now)?;
        let elapsed = now.saturating_duration_since(self.start);
        let active = elapsed < self.pulse.duration();
        self.next = match self.effect() {
            Motion::Off => None,
            Motion::Fine => Some(now + Duration::from_millis(66)),
            Motion::Subtle if !active => None,
            _ => Some(now + Duration::from_millis(if active { 33 } else { 125 })),
        };
        // Input pulses restart on each edit. The sky keeps moving independently.
        let clock = now.saturating_duration_since(self.origin).as_secs_f32();
        if self.effect() == Motion::Fine {
            if self.pixels
                && let Some([top, bottom]) = self.padding
                && self.width > 0
            {
                return self.pixels(out, elapsed, clock, top, bottom);
            }
            return self.quadrants(out, elapsed, clock);
        }
        let padded = self.paint_padding(out, elapsed, clock)?;
        let used = self.used;
        let tail = self.width.saturating_sub(used);
        let mut changed = false;
        let mut last = None;
        let mut last_color = None;
        for i in 0..=tail {
            let color = self.background(f32::from(i), elapsed, clock, 0.18);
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
                let [r, g, b] = self.colors.ink;
                write!(out, "\x1b[38;2;{r};{g};{b}m")?;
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
        if padded
            && !changed
            && let Some(row) = self.row
        {
            queue!(out, MoveTo(0, row))?;
        }
        if changed || padded {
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
    fn rain_and_fireflies_animate_in_both_renderers() -> Result<(), &'static str> {
        for name in ["rain", "fireflies"] {
            let mut glow = Glow::seeded(Motion::Fine, false, 42);
            glow.colors =
                Colors::resolve(&crate::config::Palette::try_from(name.to_owned())?, false);
            glow.width = 96;
            glow.set_padding(Some([1, 3]));
            for pixels in [false, true] {
                glow.pixels = pixels;
                let frame = |clock| {
                    (0..glow.width)
                        .map(|i| glow.background(f32::from(i), Duration::from_secs(2), clock, 0.18))
                        .collect::<Vec<_>>()
                };
                assert_ne!(frame(1.), frame(1.5), "{name} pixels={pixels}");
            }
        }
        Ok(())
    }

    #[test]
    fn ember_keeps_the_hot_coals_below_the_text() -> Result<(), &'static str> {
        let mut glow = Glow::seeded(Motion::Fine, false, 42);
        glow.colors = Colors::resolve(
            &crate::config::Palette::try_from("ember".to_owned())?,
            false,
        );
        glow.width = 96;
        glow.pixels = true;
        glow.set_padding(Some([1, 3]));
        for clock in [0., 1., 10.] {
            let mut hot = 0;
            for i in 0..glow.width {
                let column = glow.column(f32::from(i), Duration::from_secs(2), clock);
                assert!(column(0.195)[0] < 170);
                hot += usize::from(column(0.32)[0] > 180);
            }
            assert!(hot > 24);
        }
        Ok(())
    }

    #[test]
    fn opening_sky_varies_but_preview_keeps_its_phase() {
        let frame = |glow: &Glow| {
            let clock = glow.start.duration_since(glow.origin).as_secs_f32();
            (0u16..80)
                .map(|x| glow.background(f32::from(x), Duration::ZERO, clock, 0.18))
                .collect::<Vec<_>>()
        };
        let mut first = Glow::seeded(Motion::Fine, false, 42);
        let mut second = Glow::seeded(Motion::Fine, false, 73);
        first.width = 80;
        second.width = 80;
        assert_ne!(frame(&first), frame(&second));
        second.resume(first.playback());
        assert_eq!(frame(&first), frame(&second));
    }

    #[test]
    fn preview_preserves_phase_and_finished_pulses() -> io::Result<()> {
        for motion in [Motion::Subtle, Motion::Ambient, Motion::Fine] {
            let mut original = Glow::with_palette(motion, false);
            original.trigger(Pulse::Edit);
            let playback = original.playback();
            let mut preview = Glow::with_palette(motion, true);
            preview.resume(playback);
            assert_eq!(preview.origin, original.origin);
            assert_eq!(preview.start, original.start);
            assert!(matches!(preview.pulse, Pulse::Edit));
            preview.reset("git", 80, None, false, true);
            preview.paint(&mut Vec::new(), original.start + Duration::from_millis(300))?;
            assert_eq!(preview.deadline().is_none(), motion == Motion::Subtle);

            let mut different = Glow::with_palette(Motion::Off, false);
            let fresh = different.origin;
            different.resume(playback);
            assert_eq!(different.origin, fresh);
            assert!(matches!(different.pulse, Pulse::Open));
        }
        Ok(())
    }

    #[test]
    fn equivalent_auto_and_fine_keep_the_same_wave() {
        let mut auto = Glow::with_palette(Motion::Auto, false);
        auto.pixels = true;
        auto.set_padding(Some([1, 3]));
        auto.trigger(Pulse::Refresh);
        let mut fine = Glow::with_palette(Motion::Fine, false);
        fine.pixels = true;
        fine.resume(auto.playback());
        assert!(matches!(fine.pulse, Pulse::Refresh));
        assert_eq!(fine.origin, auto.origin);
    }

    #[test]
    fn auto_only_animates_pixels_in_supported_panels() {
        let mut glow = Glow::with_palette(Ui::default().motion, false);
        glow.set_padding(Some([1, 3]));
        assert_eq!(glow.effect(), Motion::Subtle);
        glow.pixels = true;
        assert_eq!(glow.effect(), Motion::Fine);
        glow.set_padding(None);
        assert_eq!(glow.effect(), Motion::Subtle);
        glow.motion = Motion::Fine;
        glow.pixels = false;
        assert_eq!(glow.effect(), Motion::Fine);
        glow.motion = Motion::Off;
        glow.pixels = true;
        glow.set_padding(Some([1, 3]));
        assert_eq!(glow.effect(), Motion::Off);
    }

    #[test]
    fn edge_preserves_labels_and_restores_cursor() -> io::Result<()> {
        for motion in [Motion::Fine, Motion::Off, Motion::Subtle, Motion::Ambient] {
            let mut glow = Glow::with_palette(motion, false);
            glow.reset("git", 100, Some(20), false, true);
            glow.header(Some((3, "   Command      Age")), &mut Vec::new())?;
            let mut frame = Vec::new();
            glow.paint_edge(&mut frame, glow.origin)?;
            if motion == Motion::Off {
                assert_eq!(frame, b"");
            } else {
                let text = String::from_utf8_lossy(&frame);
                assert!(
                    text.contains("\x1b[4;1H") && text.contains("Command") && text.contains("Age")
                );
                assert!(text.contains("\x1b[48;2;"));
                assert!(!text.contains("\x1b[4;38;") && !text.contains("\x1b[58:"));
                assert!(text.ends_with("\x1b[21;1H"));
            }
        }
        Ok(())
    }
    #[test]
    fn inline_suggestion_survives_animation() -> io::Result<()> {
        for motion in [Motion::Subtle, Motion::Ambient, Motion::Fine, Motion::Off] {
            let mut glow = Glow::with_palette(motion, false);
            glow.reset("git ", 30, None, false, true);
            let suffix = "\x1b[2m界\x1b[22m";
            glow.inline(4, suffix, 2);
            let mut frame = Vec::new();
            glow.paint(&mut frame, glow.start)?;
            assert!(String::from_utf8_lossy(&frame).contains(suffix));
            assert_eq!(glow.used, 6);
            frame.clear();
            glow.paint(&mut frame, glow.start + Duration::from_millis(130))?;
            let rendered = String::from_utf8_lossy(&frame);
            if rendered.contains("git ") {
                assert!(rendered.contains(suffix));
            }
            for col in 2..=6 {
                assert!(!rendered.contains(&format!("\x1b[{col}G")));
            }
        }
        Ok(())
    }

    #[test]
    fn idle_frames_and_deadlines() -> io::Result<()> {
        for motion in [Motion::Subtle, Motion::Off, Motion::Ambient, Motion::Fine] {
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
            for seconds in [1, 6] {
                let idle = now + Duration::from_secs(seconds);
                glow.paint(&mut frame, idle)?;
                let delay = match motion {
                    Motion::Fine => Some(66),
                    Motion::Ambient => Some(125),
                    _ => None,
                };
                assert_eq!(
                    glow.deadline(),
                    delay.map(|ms| idle + Duration::from_millis(ms))
                );
            }
            if motion == Motion::Off {
                assert_eq!(frame, [0u8; 0]);
            }
        }
        Ok(())
    }
}

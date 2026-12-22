use super::{Glow, Rgb, blend};
use base64ct::{Base64, Encoding};
use crossterm::{cursor::MoveTo, queue};
use std::{
    env,
    io::{self, Write},
    time::Duration,
};

// Below i32::MIN / 2, Kitty composites cell backgrounds (including the
// terminal cursor) over the image. The header sits above its solid band.
// Replacing the same id removes the old placement, even after a resize.
pub(super) const IMAGE: u32 = 0x5245_4355;
const EDGE: u32 = IMAGE + 1;
pub(super) fn supported() -> bool {
    ["TMUX", "STY", "ZELLIJ"]
        .iter()
        .all(|key| env::var_os(key).is_none())
        && env::var("TERM")
            .is_ok_and(|term| matches!(term.as_str(), "xterm-kitty" | "xterm-ghostty" | "wezterm"))
}
pub(super) fn clear(out: &mut impl Write, image: u32) -> io::Result<()> {
    clear_edge(out)?;
    write!(out, "\x1b_Ga=d,d=I,i={image},q=2\x1b\\")
}

pub(super) fn clear_edge(out: &mut impl Write) -> io::Result<()> {
    write!(out, "\x1b_Ga=d,d=I,i={EDGE},q=2\x1b\\")
}

fn transmit(
    out: &mut Vec<u8>,
    id: u32,
    rgb: &[u8],
    (width, height): (u16, u16),
    (columns, rows): (u16, u16),
) -> io::Result<()> {
    let z = if id == EDGE { -1 } else { i32::MIN / 2 - 1 };
    let encoded = Base64::encode_string(rgb);
    let mut chunks = encoded.as_bytes().chunks(4096).peekable();
    write!(
        out,
        "\x1b_Ga=T,f=24,i={id},q=2,C=1,z={z},s={width},v={height},c={columns},r={rows},",
    )?;
    while let Some(chunk) = chunks.next() {
        let more = chunks.peek().is_some();
        write!(out, "m={};", u8::from(more))?;
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
        if more {
            out.extend_from_slice(b"\x1b_Gq=2,");
        }
    }
    Ok(())
}

impl Glow {
    pub(super) fn edge_pixels(&self, out: &mut Vec<u8>, clock: f32) -> io::Result<()> {
        let width = self.width.min(240) * 2;
        // Keep the top seven eighths identical to the prompt background.
        let mut rgb = self.base().repeat(usize::from(width) * 14);
        for intensity in [0.18, 0.85] {
            for i in 0..width {
                let color = self.edge_color(f32::from(i) / f32::from(width), clock);
                rgb.extend_from_slice(&blend(self.base(), color, intensity));
            }
        }
        transmit(out, EDGE, &rgb, (width, 16), (self.width, 1))
    }

    pub(super) fn pixels(
        &mut self,
        out: &mut Vec<u8>,
        elapsed: Duration,
        clock: f32,
        top: u16,
        bottom: u16,
    ) -> io::Result<()> {
        let rows = bottom - top + 1;
        let width = self.width.min(240) * 4;
        let height = rows * 8;
        // Compute the moving folds once per column, then sample their vertical profile.
        let stride = usize::from(width) * 3;
        let mut rgb = vec![0; stride * usize::from(height)];
        for i in 0..width {
            let col = (f32::from(i) + 0.5) * f32::from(self.width) / f32::from(width);
            let sample = self.column(col, elapsed, clock);
            for j in 0..height {
                let y = (f32::from(j) + 0.5) / f32::from(height);
                let offset = usize::from(j) * stride + usize::from(i) * 3;
                rgb[offset..offset + 3].copy_from_slice(&sample(y.mul_add(0.27, 0.06)));
            }
        }
        queue!(out, MoveTo(0, top))?;
        transmit(
            out,
            self.image_id,
            &rgb,
            (width, height),
            (self.width, rows),
        )?;
        if let Some(row) = self.row {
            queue!(out, MoveTo(0, row))?;
            if self.previous.is_empty() {
                out.extend_from_slice(self.prompt_line(&self.input, 1).as_bytes());
                self.previous.push(self.base());
            }
        }
        Ok(())
    }
}

// Choose the split that loses the least colour detail across the four
// quadrants. Complementary masks differ only in foreground/background order.
pub(super) fn quadrant(samples: [Rgb; 4]) -> ([Rgb; 2], &'static str) {
    let [a, b, c, d] = samples;
    let avg = |a, b| blend(a, b, 0.5);
    let three = |a, b, c| blend(avg(a, b), c, 1. / 3.);
    let mut best = (u32::MAX, [a, b], "▀");
    for (mask, glyph, fg, bg) in [
        (1, "▘", a, three(b, c, d)),
        (2, "▝", b, three(a, c, d)),
        (3, "▀", avg(a, b), avg(c, d)),
        (4, "▖", c, three(a, b, d)),
        (5, "▌", avg(a, c), avg(b, d)),
        (6, "▞", avg(b, c), avg(a, d)),
        (7, "▛", three(a, b, c), d),
    ] {
        let mut error = 0;
        for (i, sample) in samples.iter().enumerate() {
            let target = if mask & (1 << i) != 0 { fg } else { bg };
            for (&actual, estimate) in sample.iter().zip(target) {
                error += u32::from(actual.abs_diff(estimate)).pow(2);
            }
        }
        if error < best.0 {
            best = (error, [fg, bg], glyph);
        }
    }
    (best.1, best.2)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_frames_keep_text_and_bound_payloads() -> io::Result<()> {
        let mut glow = Glow::with_palette(crate::config::Motion::Fine, false);
        glow.pixels = true;
        glow.reset("› git 界", 101, Some(9), false, true);
        glow.set_padding(Some([8, 10]));
        let mut out = Vec::new();
        glow.paint(&mut out, glow.start)?;
        let frame = String::from_utf8_lossy(&out);
        assert!(frame.contains("z=-1073741825,"));
        assert!(!frame.contains("\x1b[48;"));
        assert!(frame.contains("s=400,v=24,c=100,r=3,"));
        assert!(frame.contains("› git 界"));
        let mut image = Vec::new();
        for part in frame.split("\x1b_G").skip(1) {
            let (opts, data) = part.split_once(';').ok_or(io::ErrorKind::InvalidData)?;
            let (data, _) = data
                .split_once("\x1b\\")
                .ok_or(io::ErrorKind::InvalidData)?;
            assert!(data.len() <= 4096);
            image.extend(Base64::decode_vec(data).map_err(|_| io::ErrorKind::InvalidData)?);
            assert_eq!(opts.ends_with("m=0"), image.len() == 400 * 24 * 3);
        }
        assert_eq!(image.len(), 400 * 24 * 3);
        assert!(image.windows(6).any(|pair| pair[..3] != pair[3..]));
        Ok(())
    }
    #[test]
    fn header_glow_is_limited_to_bottom_edge() -> io::Result<()> {
        use crate::config::Motion;
        for motion in [Motion::Subtle, Motion::Ambient, Motion::Fine] {
            check_edge(motion)?;
        }
        Ok(())
    }

    fn check_edge(motion: crate::config::Motion) -> io::Result<()> {
        let mut glow = Glow::with_palette(motion, false);
        glow.pixels = true;
        glow.reset("git", 25, Some(9), false, true);
        let mut out = Vec::new();
        glow.header(Some((2, "   Command")), &mut out)?;
        glow.paint_edge(&mut out, glow.origin)?;
        let frame = String::from_utf8_lossy(&out);
        assert!(frame.contains("s=48,v=16,c=24,r=1,"));
        let (_, data) = frame.split_once("m=0;").ok_or(io::ErrorKind::InvalidData)?;
        let (data, _) = data
            .split_once("\x1b\\")
            .ok_or(io::ErrorKind::InvalidData)?;
        let image = Base64::decode_vec(data).map_err(|_| io::ErrorKind::InvalidData)?;
        assert_eq!(image.len(), 48 * 16 * 3);
        let (flat, edge) = image.split_at(48 * 14 * 3);
        assert_eq!(flat, glow.base().repeat(48 * 14));
        assert_ne!(edge, glow.base().repeat(48 * 2));
        out.clear();
        glow.header(None, &mut out)?;
        assert!(String::from_utf8_lossy(&out).contains(&format!("d=I,i={EDGE}")));
        Ok(())
    }
    #[test]
    fn edge_orientation() {
        let (a, b) = ([255, 90, 10], [0, 40, 0]);
        assert_eq!(quadrant([a, b, a, b]), ([a, b], "▌"));
        assert_eq!(quadrant([a, a, b, b]), ([a, b], "▀"));
    }
}

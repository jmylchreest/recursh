//! Procedural northern lights over a mountain lake. The same clock drives both outputs.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "bounded colour and grid coordinates"
)]
#![allow(
    clippy::suboptimal_flops,
    reason = "keep procedural wave equations readable and portable across renderers"
)]
pub type Rgb = [u8; 3];

pub fn noise(mut n: u32) -> f32 {
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
    (n ^ (n >> 16)) as f32 / u32::MAX as f32
}
fn mix(a: Rgb, b: Rgb, amount: f32) -> Rgb {
    let t = amount.clamp(0., 1.);
    std::array::from_fn(|i| (f32::from(a[i]) * (1. - t) + f32::from(b[i]) * t).round() as u8)
}
fn ridge(x: f32, seed: u32) -> f32 {
    let mut h = 0.;
    for i in 0..6 {
        let scale = (1 << i) as f32;
        let pos = x * scale * 7.;
        let k = pos.floor() as u32 + seed + 1000 * i;
        h += (noise(k) * (1. - pos.fract()) + noise(k + 1) * pos.fract() - 0.5) / scale;
    }
    h
}
pub struct Landscape {
    intensity: f32,
    stars: f32,
    violet: Rgb,
}
impl Landscape {
    pub fn new(commands: u64, days: usize, hosts: usize) -> Self {
        Self {
            intensity: 0.35 + 0.55 * ((commands as f32).ln_1p() / 10.).min(1.),
            stars: 0.004 + 0.01 * days as f32 / 366.,
            violet: mix(
                [58, 192, 216],
                [150, 77, 255],
                hosts.saturating_sub(1).min(4) as f32 / 4.,
            ),
        }
    }
}

fn aurora(mut color: Rgb, violet: Rgb, intensity: f32, x: f32, y: f32, t: f32) -> Rgb {
    for j in [0., 1.] {
        let u = x * 9. + t * 0.34 + j * 2.;
        let v = y - 0.16 - 0.12 * j - 0.09 * u.sin() - 0.055 * (x * 17. - t * 0.48).cos();
        let streak =
            0.71 + 0.18 * (x * 126. + t * 1.4 + j).sin() + 0.11 * (x * 251. - t * 2.).cos();
        let weight = if v < 0. {
            (1. + v * 4.7).max(0.)
        } else {
            (1. - v * 38.).max(0.)
        };
        let tint = if j == 0. { [40, 247, 186] } else { violet };
        color = mix(color, tint, weight.powi(2) * streak * intensity);
    }
    color
}

fn sky(scene: &Landscape, x: f32, y: f32, t: f32, aspect: f32) -> Rgb {
    let mut color = mix([5, 10, 27], [42, 56, 109], y * 1.5);
    color = mix(
        color,
        [244, 137, 113],
        ((y - 0.37) * 3.6).clamp(0., 1.).powi(2),
    );
    let glow = ((x - 0.76) * aspect).hypot(y - 0.29);
    color = aurora(color, scene.violet, scene.intensity, x, y, t);
    color = mix(
        color,
        [255, 216, 175],
        0.65 * (1. - glow * 6.).max(0.).powi(2),
    );
    mix(color, [255, 245, 203], (0.066 - glow) * 210.)
}

pub fn paint(scene: &Landscape, width: usize, height: usize, t: f32) -> Vec<Rgb> {
    let mut pixels = Vec::new();
    paint_into(scene, width, height, t, &mut pixels);
    pixels
}

/// Repaint into a caller-owned buffer so an animation loop does not allocate a
/// full frame every tick.
pub fn paint_into(scene: &Landscape, width: usize, height: usize, t: f32, pixels: &mut Vec<Rgb>) {
    let h = height * 2;
    let aspect = width as f32 / h as f32;
    pixels.clear();
    pixels.resize(width * h, [0; 3]);
    for col in 0..width {
        let x = col as f32 / width as f32;
        let far = 0.56 + 0.20 * ridge(x, 25);
        let near = 0.64 + 0.13 * ridge(x, 43);
        let bank = 0.79 + 0.26 * (1. - (2. * x - 1.).abs()) + 0.16 * ridge(x, 77);
        let pine =
            (0.015 + 0.12 * noise((col / 3) as u32 + 43)) * (if col % 3 == 1 { 1. } else { 0.55 });
        for row in 0..h {
            let y = row as f32 / h as f32;
            let seed = noise((col + h * row) as u32 + 450);
            let c = if y > bank - pine {
                [5, 15, 29]
            } else if y > 0.715 {
                let wave = (y * 233. + x * 12. + t * 2.).sin() * 0.019 + seed * 0.025;
                let water = mix([8, 23, 47], [77, 98, 157], (1. - y) * 2.6 + wave * 4.);
                let reflection = (1. - (x - 0.76 + wave).abs() * 12.).max(0.);
                mix(water, [251, 196, 132], reflection * seed)
            } else if y > near {
                [15, 32, 60]
            } else if y > far {
                mix(
                    [38, 47, 88],
                    [165, 157, 181],
                    (1. - (y - far) * 18.).max(0.) * 0.6,
                )
            } else {
                let base = sky(scene, x, y, t, aspect);
                if seed > 1. - scene.stars {
                    mix(
                        base,
                        [215, 239, 251],
                        0.6 + 0.3 * (t * 2. + seed * 830.).sin(),
                    )
                } else {
                    base
                }
            };
            let shade =
                (1. - ((x - 0.34) * 4.).clamp(0., 1.)) * (1. - ((y - 0.41) * 4.).clamp(0., 1.));
            pixels[row * width + col] = mix(c, [5, 11, 26], shade * 0.94);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_counts_reproduce_the_scene_and_each_metric_matters() {
        let frame = |total, days, hosts| paint(&Landscape::new(total, days, hosts), 96, 30, 2.);
        let reference = frame(9000, 300, 4);
        assert_eq!(reference, frame(9000, 300, 4));
        assert_ne!(reference, frame(20, 300, 4));
        assert_ne!(reference, frame(9000, 1, 4));
        assert_ne!(reference, frame(9000, 300, 1));
    }
}

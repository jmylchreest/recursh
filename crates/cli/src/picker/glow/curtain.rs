//! Smoothly drifting folds with finer rays that stretch above the lower edge.
#![allow(clippy::suboptimal_flops, reason = "keep wave equations readable")]
use super::{Rgb, blend};
use crate::recap::noise;

#[allow(
    clippy::cast_possible_truncation,
    reason = "integer part of a bounded animation coordinate"
)]
pub(super) fn drift(x: f32) -> f32 {
    let cell = x.floor();
    let f = x - cell;
    let k = (cell as i32).cast_unsigned();
    let a = noise(k);
    a + (noise(k.wrapping_add(1)) - a) * f * f * (3. - 2. * f)
}

struct Band {
    tint: Rgb,
    edge: f32,
    height: f32,
    strength: f32,
}

pub(super) struct Curtain([Band; 2]);

impl Curtain {
    pub(super) fn new(x: f32, t: f32, primary: Rgb, violet: Rgb) -> Self {
        let band = |offset: f32, center: f32, speed: f32, tint| {
            let u = x + speed * t;
            let swell = drift(5.3 * u + offset);
            let fold = drift(13.7 * x - speed * t * 8. + offset);
            let phase = 8.5 * u + 3.3 * swell + 0.9 * fold + offset;
            let edge = center
                + 0.072 * phase.sin()
                + 0.048 * (17. * x - speed * t * 11. + swell * 3.).cos()
                + 0.042 * (fold - 0.5);
            let ray = 79. * x + 4. * fold + speed * t * 19. + offset;
            let streak = 0.65 * drift(ray) + 0.35 * drift(2.37 * ray - t * 0.64);
            let height = 0.058 + 0.14 * drift(9. * u + offset + 51.) + 0.105 * streak;
            let strength = (0.34 + 0.66 * drift(6.7 * x + speed * t * 4. + offset + 93.))
                * (0.52 + 0.48 * streak);
            Band {
                tint,
                edge,
                height,
                strength,
            }
        };
        Self([
            band(0., 0.144, 0.029, primary),
            band(30., 0.264, -0.021, violet),
        ])
    }

    pub(super) fn sample(&self, y: f32) -> Rgb {
        let mut sky = [10, 20, 42];
        for band in &self.0 {
            let d = y - band.edge;
            let fade = if d < 0. {
                1. + d / band.height
            } else {
                1. - d * 38.
            };
            if fade > 0. {
                sky = blend(sky, band.tint, fade * fade * band.strength);
            }
        }
        sky
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folds_drift_continuously_across_cells() {
        for i in -5i16..=5 {
            let x = f32::from(i);
            assert!((drift(x - 0.001) - drift(x + 0.001)).abs() < 0.0001);
        }
        let frame = |t| {
            (0u16..100)
                .map(|i| {
                    Curtain::new(f32::from(i) / 100., t, [40, 247, 186], [160, 105, 252])
                        .sample(0.18)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(frame(2.), frame(2.));
        assert_ne!(frame(2.), frame(3.));
    }
}

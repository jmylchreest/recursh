//! Sample the same scene for RGB images and terminal quadrant cells.
#![allow(clippy::suboptimal_flops, reason = "keep wave equations readable")]
use super::super::palette::Animation;
use super::{
    Colors, Rgb, blend,
    curtain::{Curtain, drift},
};
use crate::recap::noise;

pub(super) enum Column {
    Aurora(Curtain),
    Rain {
        mist: f32,
        drops: [Drop; 2],
    },
    Fireflies {
        meadow: f32,
        lights: [Particle; 2],
    },
    Abyss {
        ray: f32,
        light: f32,
        mote: Particle,
    },
    Ember {
        fuel: f32,
        phase: f32,
        position: f32,
        sparks: [Particle; 2],
    },
    Nebula {
        ridge: f32,
        density: f32,
        dust: f32,
        star: Particle,
    },
}

pub(super) struct Particle {
    distance: f32,
    height: f32,
    power: f32,
}

pub(super) struct Drop {
    offset: f32,
    head: f32,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "nonnegative lane index within the prompt"
)]
impl Drop {
    fn new(x: f32, t: f32) -> Self {
        let lane = x.floor() as u32;
        let cycle = noise(lane + 40) + t * (0.63 + 0.48 * noise(lane + 120));
        // Move the next drop to a different track only after the ripple fades.
        let track = noise(lane.wrapping_mul(173).wrapping_add(cycle.floor() as u32));
        Self {
            offset: x.fract() - 0.18 - 0.16 * track,
            head: cycle.fract() * 1.8,
        }
    }

    fn sample(&self, y: f32) -> f32 {
        let dx = (self.offset - 0.54 * (1. - y)).abs();
        let trail = (1. - (self.head - y) * 3.2).clamp(0., 1.);
        let streak = (1. - dx * 10.).max(0.) * trail * (1. + (self.head - y) * 20.).clamp(0., 1.);
        let age = ((self.head - 0.94) / 0.72).clamp(0., 1.);
        let ring =
            (1. - ((self.offset.abs() - 0.18 * age).abs() * 14. + (y - 0.94).abs() * 18.)).max(0.);
        1.24 * streak + ring * 4. * age * (1. - age)
    }
}

impl Particle {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "nonnegative cell coordinate within the prompt"
    )]
    fn firefly(x: f32, t: f32) -> Self {
        let cell = x.floor() as u32;
        let phase = noise(cell + 96) * std::f32::consts::TAU;
        let wander = phase + t * (0.4 + noise(cell + 78) * 0.67);
        let dx = x.fract() - 0.5 - 0.24 * wander.sin() - 0.08 * (1.7 * wander).cos();
        let pulse = 0.5 + 0.5 * (phase + t * (1.45 + noise(cell + 17) * 1.6)).cos();
        Self {
            distance: dx * dx,
            height: 0.26 + 0.48 * noise(cell + 367) + 0.2 * (wander * 1.32 + phase).sin(),
            power: 0.09 + 0.91 * pulse.powi(2),
        }
    }

    fn glow(&self, y: f32) -> f32 {
        let d = self.distance + (self.height - y).powi(2);
        self.power * (1.4 / (1. + 660. * d) + 0.35 * (1. - 32. * d).max(0.).powi(2))
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "nonnegative cell coordinate within a short prompt"
    )]
    fn new(x: f32, t: f32, rate: f32) -> Self {
        let cell = x.floor() as u32;
        let seed = noise(cell + 125);
        let phase = (seed + t * rate * (0.65 + noise(cell + 691))).fract();
        let drift = 0.19 * (t * 0.8 + 36. * seed).sin();
        let distance = x.fract() - 0.3 - 0.4 * noise(cell + 289) - drift;
        Self {
            distance: distance * distance,
            height: 1. - phase,
            power: 4. * phase * (1. - phase) * (0.7 + 0.3 * (t * 2. + seed * 43.).sin()),
        }
    }
    fn sample(&self, y: f32) -> f32 {
        let d = self.distance + (self.height - y).powi(2);
        self.power * (0.82 * (1. - 340. * d).max(0.) + 0.18 * (1. - 44. * d).max(0.).powi(2))
    }
}

impl Column {
    pub(super) fn new(x: f32, t: f32, colors: &Colors) -> Self {
        match colors.animation {
            Animation::Rain => Self::Rain {
                mist: drift(x * 5. - t * 0.17),
                drops: [Drop::new(x * 34., t), Drop::new(57. + x * 51., t * 0.76)],
            },
            Animation::Fireflies => Self::Fireflies {
                meadow: 0.45 * drift(7. * x + t * 0.12) + 0.24 * drift(x * 29. - t * 0.25),
                lights: [
                    Particle::firefly(x * 17., t),
                    Particle::firefly(34. + x * 24., t),
                ],
            },
            Animation::Aurora => Self::Aurora(Curtain::new(x, t, colors.primary, colors.secondary)),
            Animation::Abyss => {
                let surge = drift(8. * x + 0.24 * t);
                Self::Abyss {
                    ray: x * 36. + 2.8 * surge + 0.4 * (t * 0.66 + x * 13.).sin(),
                    light: 0.25 + 0.75 * drift(4. * x - t * 0.11),
                    mote: Particle::new(x * 29., t, 0.08),
                }
            }
            Animation::Ember => Self::Ember {
                fuel: drift(9. * x + t * 0.48),
                phase: 17. * x + t * 2.7,
                position: 47. * x + 0.64 * drift(14. * x - t),
                sparks: [
                    Particle::new(x * 21., t, 0.21),
                    Particle::new(x * 35. + 46., t, 0.32),
                ],
            },
            Animation::Nebula => Self::Nebula {
                ridge: 0.5
                    + 0.42 * (x * 9. - t * 0.23).sin()
                    + 0.4 * (drift(x * 13. + t * 0.11) - 0.5),
                density: drift(6. * x - t * 0.14),
                dust: drift(x * 32. + t * 0.22),
                star: Particle::new(x * 42., t, 0.008),
            },
        }
    }

    pub(super) fn sample(&self, y: f32, colors: &Colors) -> Rgb {
        let depth = ((y - 0.06) / 0.27).clamp(0., 1.);
        let (primary, secondary) = match self {
            Self::Rain { mist, drops } => (
                0.08 + 0.23 * mist * (1. - depth) + 0.2 * depth.powi(6),
                drops[0].sample(depth) + 0.64 * drops[1].sample(depth),
            ),
            Self::Fireflies { meadow, lights } => (
                0.07 + meadow * depth.powi(2),
                lights[0].glow(depth) + 0.74 * lights[1].glow(depth),
            ),
            Self::Aurora(sky) => return sky.sample(y),
            Self::Abyss { ray, light, mote } => {
                let beam = (*ray - depth * 1.9).cos().max(0.).powi(8);
                let surface = (1. - depth).powi(5);
                (
                    light * (1. - depth) * (0.56 + beam * 0.44),
                    surface * (0.24 + beam * 0.34) + mote.sample(depth),
                )
            }
            Self::Ember {
                fuel,
                phase,
                position,
                sparks,
            } => {
                // Delay the flicker near the tips so each fold travels up from the coals.
                let rise = phase + 2.8 * depth;
                let bend = (drift(rise) - 0.5) * (1.4 - depth);
                let tongue = drift(position + bend);
                let ripple = drift(2.7 * position - bend + 0.4 * rise);
                let height = 0.08 + 0.23 * fuel + 0.38 * tongue.powi(2) + 0.19 * ripple;
                let flame = ((height + depth - 1.) * 3.4).clamp(0., 1.);
                let core = ((flame + depth - 1.58) * 2.3).clamp(0., 1.);
                let spark = sparks[0].sample(depth) + sparks[1].sample(depth);
                (
                    0.32 * depth.powi(2) + flame + spark,
                    core * (0.42 + 0.58 * ripple) + 1.5 * spark,
                )
            }
            Self::Nebula {
                ridge,
                density,
                dust,
                star,
            } => {
                let d = depth - ridge;
                let cloud = (1. - d.abs()).max(0.).powi(2);
                (
                    cloud * (0.28 + 0.72 * density),
                    (1. - (d - 0.23).abs()).max(0.).powi(4) * (0.2 + 0.62 * dust)
                        + star.sample(depth),
                )
            }
        };
        let night = blend(colors.base, [2, 5, 16], 0.72);
        blend(
            blend(night, colors.primary, primary.min(1.)),
            colors.secondary,
            secondary.min(1.),
        )
    }
}

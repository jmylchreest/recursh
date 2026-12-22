use crate::config::Palette;
use recursh_core::paths::Root;
use serde::Deserialize;
use std::{fs, path::Path};

type Rgb = [u8; 3];
const BUILTINS: [&str; 7] = [
    "aurora",
    "abyss",
    "ember",
    "nebula",
    "rain",
    "fireflies",
    "aurora-light",
];

#[derive(Default, Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Animation {
    #[default]
    Aurora,
    Abyss,
    Ember,
    Nebula,
    Rain,
    Fireflies,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    background: String,
    foreground: String,
    accent: String,
    selection: String,
    #[serde(default)]
    animation: Animation,
    primary: Option<String>,
    #[serde(alias = "aurora")]
    secondary: Option<String>,
}
pub(super) struct Colors {
    pub base: Rgb,
    pub ink: Rgb,
    pub accent: Rgb,
    pub selection: Rgb,
    pub animation: Animation,
    pub primary: Rgb,
    pub secondary: Rgb,
}
fn hex(s: &str) -> Option<Rgb> {
    let digits = s.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}
fn load(path: &Path) -> Option<Colors> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 8192 {
        return None;
    }
    let file: File = toml::from_str(&fs::read_to_string(path).ok()?).ok()?;
    Some(Colors {
        base: hex(&file.background)?,
        ink: hex(&file.foreground)?,
        accent: hex(&file.accent)?,
        selection: hex(&file.selection)?,
        animation: file.animation,
        primary: file.primary.as_deref().map_or(Some([40, 247, 186]), hex)?,
        secondary: hex(file.secondary.as_deref().unwrap_or(&file.accent))?,
    })
}

pub(super) fn available() -> Vec<Palette> {
    let custom = Root::Config
        .resolve()
        .map(|root| discover(&root.join("themes")))
        .unwrap_or_default();
    BUILTINS
        .into_iter()
        .map(str::to_owned)
        .chain(custom)
        .filter_map(|s| Palette::try_from(s).ok())
        .collect()
}
fn discover(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = dir.read_dir() {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_suffix(".toml"))
            else {
                continue;
            };
            if !BUILTINS.contains(&name)
                && Palette::try_from(name.to_owned()).is_ok_and(|palette| palette.name() == name)
                && load(&path).is_some()
            {
                names.push(name.to_owned());
            }
        }
    }
    names.sort();
    names
}
impl Colors {
    pub(super) fn resolve(palette: &Palette, light: bool) -> Self {
        let name = palette.name();
        if !BUILTINS.contains(&name)
            && let Ok(root) = Root::Config.resolve()
            && let Some(colors) = load(&root.join("themes").join(format!("{name}.toml")))
        {
            return colors;
        }
        let mut colors = Self::standard(name == "aurora-light" || (light && name == "aurora"));
        match name {
            "abyss" => {
                colors.animation = Animation::Abyss;
                colors.primary = [20, 189, 222];
                colors.secondary = [119, 255, 225];
                colors.base = [17, 47, 65];
                colors.accent = [111, 226, 215];
                colors.selection = [101, 190, 213];
            }
            "nebula" => {
                colors.animation = Animation::Nebula;
                colors.primary = [124, 92, 255];
                colors.secondary = [242, 98, 183];
                colors.base = [54, 36, 65];
                colors.selection = [205, 154, 235];
            }
            "rain" => {
                colors.animation = Animation::Rain;
                colors.primary = [65, 134, 221];
                colors.secondary = [172, 226, 255];
                colors.base = [26, 37, 59];
                colors.accent = [154, 200, 255];
                colors.selection = [127, 172, 240];
            }
            "fireflies" => {
                colors.animation = Animation::Fireflies;
                colors.primary = [45, 190, 86];
                colors.secondary = [200, 255, 94];
                colors.base = [20, 49, 31];
                colors.accent = [194, 244, 127];
                colors.selection = [164, 220, 146];
            }
            "ember" => {
                colors.animation = Animation::Ember;
                colors.primary = [255, 62, 10];
                colors.secondary = [255, 207, 78];
                colors.base = [62, 38, 31];
                colors.accent = [255, 196, 121];
                colors.selection = [241, 161, 105];
            }
            _ => {}
        }
        colors
    }
    pub(super) const fn standard(light: bool) -> Self {
        Self {
            base: if light { [232, 233, 234] } else { [51, 53, 54] },
            ink: if light { [15, 32, 44] } else { [229, 242, 248] },
            accent: if light {
                [98, 55, 133]
            } else {
                [237, 160, 215]
            },
            selection: [139, 159, 232],
            animation: Animation::Aurora,
            primary: [40, 247, 186],
            secondary: [163, 105, 252],
        }
    }
}
pub(super) fn bright([r, g, b]: Rgb) -> bool {
    299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) > 145_000
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn theme_files_can_recolour_a_scene() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lagoon.toml");
        let baseline =
            "background='#14283c'\nforeground='#edfafb'\naccent='#ff9988'\nselection='#ccbbaa'";
        fs::write(
            &path,
            format!("{baseline}\nanimation='abyss'\nprimary='#204060'\nsecondary='#ffaabb'"),
        )?;
        let colors = load(&path).ok_or(std::io::ErrorKind::InvalidData)?;
        assert_eq!(colors.animation, Animation::Abyss);
        assert_eq!(colors.primary, [32, 64, 96]);
        assert_eq!(colors.secondary, [255, 170, 187]);
        fs::write(&path, format!("{baseline}\naurora='#123456'"))?;
        let old = load(&path).ok_or(std::io::ErrorKind::InvalidData)?;
        assert_eq!(old.animation, Animation::Aurora);
        assert_eq!(old.secondary, [18, 52, 86]);
        fs::write(&path, format!("{baseline}\nanimation='unknown'"))?;
        assert!(load(&path).is_none());
        Ok(())
    }

    #[test]
    fn only_valid_local_palettes() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("dusk.toml");
        fs::write(
            &path,
            "background='#14283c'\nforeground='#edfafb'\naccent='#ff9988'\nselection='#ccbbaa'",
        )?;
        fs::write(dir.path().join("bad.toml"), "background='invalid'")?;
        fs::copy(&path, dir.path().join("auto.toml"))?;
        assert_eq!(discover(dir.path()), ["dusk"]);
        assert_eq!(load(&path).map(|c| c.base), Some([20, 40, 60]));
        assert!(Palette::try_from("../other".to_owned()).is_err());
        Ok(())
    }
}

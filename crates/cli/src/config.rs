use anyhow::{Context, Result};
use recursh_core::paths::Root;
use serde::Deserialize;
use std::{env, fs, io};

#[derive(Default)]
pub struct Config {
    pub search: Search,
    pub ui: Ui,
}
#[derive(Default)]
pub struct Search {
    pub mode: crate::matching::Mode,
    pub hosts: Vec<String>,
    local_only: bool,
}
#[derive(Default, Clone)]
pub struct Ui {
    pub ranking: crate::matching::Ranking,
    pub age: Age,
    pub palette: Palette,
    pub theme: Theme,
    pub motion: Motion,
    pub prompt: Option<String>,
    pub panel: Option<bool>,
    pub compact_rows: Option<std::num::NonZeroU16>,
    pub compact_columns: Option<Vec<Column>>,
    pub columns: Option<Vec<Column>>,
    pub wrap: Option<bool>,
    pub context: ContextLabel,
    pub position: Position,
    pub style: Style,
    pub layout_key: LayoutKey,
}
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Age,
    Exit,
    Duration,
    Shell,
    Path,
    Host,
}
#[derive(Default, Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Terminal,
    #[default]
    #[serde(alias = "aurora")]
    Rich,
    Plain,
}
#[derive(Default, Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ContextLabel {
    #[default]
    Auto,
    None,
    Host,
    HostAge,
}
#[derive(Default, Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    #[default]
    Above,
    Below,
}
#[derive(Default, Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    #[default]
    Auto,
    Off,
    Subtle,
    Ambient,
    #[serde(alias = "rich")]
    Fine,
}
#[derive(Default, Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Age {
    #[default]
    Auto,
    Relative,
    Seconds,
    Iso,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Palette(String);
impl Palette {
    pub fn name(&self) -> &str {
        &self.0
    }
}
impl Default for Palette {
    fn default() -> Self {
        Self("aurora".into())
    }
}
impl TryFrom<String> for Palette {
    type Error = &'static str;
    fn try_from(name: String) -> Result<Self, Self::Error> {
        if name.is_empty()
            || name.len() > 48
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("invalid palette name");
        }
        Ok(Self(match name.as_str() {
            "auto" => "aurora".into(),
            "ocean" => "abyss".into(),
            "plum" => "nebula".into(),
            "light" => "aurora-light".into(),
            _ => name,
        }))
    }
}
impl Ui {
    pub fn compact_fields(&self) -> &[Column] {
        self.compact_columns.as_deref().unwrap_or(&[Column::Age])
    }
    pub fn fields(&self) -> &[Column] {
        self.columns
            .as_deref()
            .unwrap_or(&[Column::Duration, Column::Age, Column::Host])
    }
}
fn field<T: serde::de::DeserializeOwned + Default>(table: &mut toml::Table, key: &str) -> T {
    table
        .remove(key)
        .and_then(|value| value.try_into().ok())
        .unwrap_or_default()
}

fn scope(value: &str) -> Option<bool> {
    match value {
        "global" => Some(true),
        "local" => Some(false),
        _ => None,
    }
}

impl Config {
    pub fn parse(data: &str) -> Self {
        let Ok(mut root) = data.parse::<toml::Table>() else {
            return Self::default();
        };
        let mut ui = field(&mut root, "ui");
        let mut search: toml::Table = field(&mut root, "search");
        Self {
            search: Search {
                local_only: search
                    .get("scope")
                    .and_then(toml::Value::as_str)
                    .and_then(scope)
                    == Some(false),
                mode: field(&mut search, "mode"),
                hosts: field(&mut search, "hosts"),
            },
            ui: Ui {
                ranking: field(&mut search, "ranking"),
                age: field(&mut ui, "age"),
                palette: field(&mut ui, "palette"),
                theme: field(&mut ui, "theme"),
                motion: field(&mut ui, "motion"),
                prompt: field(&mut ui, "prompt"),
                panel: field(&mut ui, "panel"),
                compact_rows: field(&mut ui, "compact_rows"),
                compact_columns: field(&mut ui, "compact_columns"),
                columns: field(&mut ui, "columns"),
                wrap: field(&mut ui, "wrap"),
                context: field(&mut ui, "context"),
                position: field(&mut ui, "position"),
                style: field(&mut ui, "style"),
                layout_key: field(&mut ui, "layout_key"),
            },
        }
    }

    pub fn load() -> Result<Self> {
        let path = Root::Config.resolve()?.join("config.toml");
        match fs::read_to_string(&path) {
            Ok(data) => Ok(Self::parse(&data)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => Ok(Self::default()),
            Err(e) => Err(e).context("cannot read Recursh config.toml"),
        }
    }
    pub fn global(&self) -> bool {
        env::var("RECURSH_SCOPE")
            .ok()
            .as_deref()
            .and_then(scope)
            .unwrap_or(!self.search.local_only)
    }
    pub fn style(&self) -> Style {
        match env::var("RECURSH_UI").as_deref() {
            Ok("inline") => Style::Inline,
            Ok("compact") => Style::Compact,
            Ok("expanded") => Style::Expanded,
            _ => self.ui.style,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    Compact,
    Inline,
    #[default]
    Expanded,
}

#[derive(Default, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutKey {
    #[default]
    CtrlSpace,
    CtrlX,
    F3,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_theme_names_select_the_same_animation() {
        for (old, current) in [
            ("auto", "aurora"),
            ("plum", "nebula"),
            ("ocean", "abyss"),
            ("light", "aurora-light"),
        ] {
            let config = Config::parse(&format!("[ui]\ntheme='aurora'\npalette='{old}'"));
            assert_eq!(config.ui.theme, Theme::Rich);
            assert_eq!(config.ui.palette.name(), current);
        }
    }

    #[test]
    fn bad_preferences_do_not_discard_neighbours() {
        let config = Config::parse(
            r#"
            future = 1
            [search]
            scope = "local"
            mode = "new-mode"
            ranking = "unknown"
            hosts = ["atlas"]
            [ui]
            theme = "plain"
            age = 42
            palette = "../bad"
            columns = ["host", "unknown"]
            wrap = false
            motion = "ambient"
            future = true
        "#,
        );
        assert!(config.search.local_only);
        assert_eq!(config.search.hosts, ["atlas"]);
        assert_eq!(config.search.mode, crate::matching::Mode::Fuzzy);
        assert_eq!(config.ui.ranking, crate::matching::Ranking::Balanced);
        assert_eq!(config.ui.theme, Theme::Plain);
        assert_eq!(config.ui.motion, Motion::Ambient);
        assert_eq!(config.ui.age, Age::Auto);
        assert_eq!(config.ui.palette, Palette::default());
        assert_eq!(config.ui.wrap, Some(false));
        assert_eq!(config.ui.columns, None);
    }

    #[test]
    fn malformed_scope_uses_default() {
        for text in [
            "[ui",
            "search=1",
            "[search]\nscope=1",
            "[search]\nscope='typo'",
            "",
            "ui=false",
            "[search]\nscope='global'",
            "[ui]\nunknown=1",
        ] {
            assert!(!Config::parse(text).search.local_only);
        }
    }
}

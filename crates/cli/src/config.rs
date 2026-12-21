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
    pub age: Age,
    pub palette: Palette,
    pub theme: Theme,
    pub motion: Motion,
    pub prompt: Option<String>,
    pub panel: Option<bool>,
    pub columns: Option<Vec<Column>>,
    pub wrap: Option<bool>,
    pub context: ContextLabel,
    pub position: Position,
    style: Option<String>,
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
    Aurora,
    Plain,
}
#[derive(Default, Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ContextLabel {
    #[default]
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
        Self("auto".into())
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
        Ok(Self(name))
    }
}
impl Ui {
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

fn style(value: &str) -> Option<Style> {
    match value {
        "expanded" => Some(Style::Expanded),
        "inline" => Some(Style::Inline),
        "compact" => Some(Style::Compact),
        _ => None,
    }
}

impl Config {
    fn fallback() -> Self {
        let mut config = Self::default();
        config.search.local_only = true;
        config
    }

    // Decode each preference independently. An unreadable scope must not opt
    // someone who chose local history into searching paired devices.
    pub fn parse(data: &str) -> Self {
        let Ok(mut root) = data.parse::<toml::Table>() else {
            return Self::fallback();
        };
        let mut ui = field(&mut root, "ui");
        let valid_section = root.get("search").is_none_or(toml::Value::is_table);
        let mut search: toml::Table = field(&mut root, "search");
        Self {
            search: Search {
                local_only: !valid_section
                    || search
                        .get("scope")
                        .is_some_and(|v| v.as_str() != Some("global")),
                mode: field(&mut search, "mode"),
                hosts: field(&mut search, "hosts"),
            },
            ui: Ui {
                age: field(&mut ui, "age"),
                palette: field(&mut ui, "palette"),
                theme: field(&mut ui, "theme"),
                motion: field(&mut ui, "motion"),
                prompt: field(&mut ui, "prompt"),
                panel: field(&mut ui, "panel"),
                columns: field(&mut ui, "columns"),
                wrap: field(&mut ui, "wrap"),
                context: field(&mut ui, "context"),
                position: field(&mut ui, "position"),
                style: field(&mut ui, "style"),
            },
        }
    }

    pub fn load() -> Result<Self> {
        let path = Root::Config.resolve()?.join("config.toml");
        match fs::read_to_string(&path) {
            Ok(data) => Ok(Self::parse(&data)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => Ok(Self::fallback()),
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
    pub fn style(&self, widget: bool) -> Style {
        env::var("RECURSH_UI")
            .ok()
            .as_deref()
            .and_then(style)
            .or_else(|| self.ui.style.as_deref().and_then(style))
            .unwrap_or(if widget {
                Style::Compact
            } else {
                Style::Expanded
            })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Compact,
    Inline,
    Expanded,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_preferences_do_not_discard_neighbours() {
        let config = Config::parse(
            r#"
            future = 1
            [search]
            scope = "local"
            mode = "new-mode"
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
        assert_eq!(config.ui.theme, Theme::Plain);
        assert_eq!(config.ui.motion, Motion::Ambient);
        assert_eq!(config.ui.age, Age::Auto);
        assert_eq!(config.ui.palette, Palette::default());
        assert_eq!(config.ui.wrap, Some(false));
        assert_eq!(config.ui.columns, None);
    }

    #[test]
    fn malformed_scope_never_enables_peer_history() {
        for text in [
            "[ui",
            "search=1",
            "[search]\nscope=1",
            "[search]\nscope='typo'",
        ] {
            assert!(Config::parse(text).search.local_only);
        }
        for text in [
            "",
            "ui=false",
            "[search]\nscope='global'",
            "[ui]\nunknown=1",
        ] {
            assert!(!Config::parse(text).search.local_only);
        }
    }
}

use anyhow::{Context, Result, bail};
use recursh_core::paths::Root;
use serde::Deserialize;
use std::{env, fs, io};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub search: Search,
    pub ui: Ui,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Search {
    pub mode: crate::matching::Mode,
    pub hosts: Vec<String>,
    scope: Option<String>,
}
#[derive(Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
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
impl Config {
    pub fn load() -> Result<Self> {
        let path = Root::Config.resolve()?.join("config.toml");
        match fs::read_to_string(&path) {
            Ok(data) => toml::from_str(&data).map_err(|_| {
                anyhow::anyhow!(
                    "invalid Recursh config.toml, check [search] scope, mode and [ui] settings"
                )
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).context("cannot read Recursh config.toml"),
        }
    }
    pub fn global(&self) -> Result<bool> {
        match env::var("RECURSH_SCOPE")
            .ok()
            .as_deref()
            .or(self.search.scope.as_deref())
        {
            None | Some("global") => Ok(true),
            Some("local") => Ok(false),
            _ => bail!("search scope must be global or local"),
        }
    }
    pub fn style(&self, widget: bool) -> Result<Style> {
        match env::var("RECURSH_UI")
            .ok()
            .as_deref()
            .or(self.ui.style.as_deref())
        {
            None if !widget => Ok(Style::Expanded),
            Some("expanded") => Ok(Style::Expanded),
            Some("inline") => Ok(Style::Inline),
            None | Some("compact") => Ok(Style::Compact),
            _ => bail!("UI style must be compact, inline or expanded"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Compact,
    Inline,
    Expanded,
}

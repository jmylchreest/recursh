use anyhow::{Context, Result, bail};
use recursh_core::paths::Root;
use serde::Deserialize;
use std::{env, fs, io};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    search: Search,
    pub ui: Ui,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Search {
    scope: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ui {
    pub theme: Theme,
    pub motion: Motion,
    pub prompt: Option<String>,
    pub context: ContextLabel,
    pub position: Position,
    style: Option<String>,
}
#[derive(Default, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Terminal,
    Aurora,
    Plain,
}
#[derive(Default, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ContextLabel {
    #[default]
    None,
    Host,
    HostAge,
}
#[derive(Default, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    #[default]
    Above,
    Below,
}
#[derive(Default, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    Off,
    #[default]
    Subtle,
    Ambient,
}
impl Config {
    pub fn load() -> Result<Self> {
        let path = Root::Config.resolve()?.join("config.toml");
        match fs::read_to_string(&path) {
            Ok(data) => toml::from_str(&data).map_err(|_| {
                anyhow::anyhow!(
                    "invalid Recursh config.toml, check [search] scope and [ui] settings"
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

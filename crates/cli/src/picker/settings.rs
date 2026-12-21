use super::{
    Glow, Screen, Theme, Ui,
    dialog::{Dialog, Row},
    table::Columns,
};
use crate::config::{Age, Column, Motion, Palette};
use anyhow::{Result, ensure};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use recursh_core::paths::Root;
use std::{
    env, fs,
    io::{self, Write},
    path::Path,
};
use toml_edit::{DocumentMut, Value};

pub(super) fn styled(ui: &Ui) -> bool {
    ui.theme != Theme::Plain
        && env::var_os("NO_COLOR").is_none()
        && env::var("TERM").is_ok_and(|t| !matches!(t.as_str(), "" | "dumb"))
}

const FIELDS: [Column; 6] = [
    Column::Duration,
    Column::Age,
    Column::Exit,
    Column::Shell,
    Column::Path,
    Column::Host,
];
fn name(v: impl std::fmt::Debug) -> String {
    format!("{v:?}").to_lowercase()
}

fn save(path: &Path, ui: &Ui) -> Result<()> {
    ensure!(!path.is_symlink(), "config is a symlink");
    let mut doc = match fs::read_to_string(path) {
        Ok(data) => {
            let doc = data.parse::<DocumentMut>()?;
            ensure!(
                doc.get("ui").is_none_or(toml_edit::Item::is_table_like),
                "invalid ui table"
            );
            doc
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => DocumentMut::new(),
        Err(e) => return Err(e.into()),
    };
    let mut cols = toml_edit::Array::new();
    for field in ui.fields() {
        cols.push(name(field));
    }
    for (key, mut value) in [
        ("columns", Value::Array(cols)),
        ("age", name(ui.age).into()),
        ("theme", name(ui.theme).into()),
        ("palette", ui.palette.name().into()),
        ("motion", name(ui.motion).into()),
        ("wrap", ui.wrap.unwrap_or(true).into()),
        ("panel", ui.panel.unwrap_or(true).into()),
    ] {
        let item = &mut doc["ui"][key];
        if let Some(old) = item.as_value() {
            *value.decor_mut() = old.decor().clone();
        }
        *item = toml_edit::Item::Value(value);
    }
    let data = doc.to_string();
    data.parse::<toml::Table>()?;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("missing config directory"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(data.as_bytes())?;
    tmp.persist(path)?;
    Ok(())
}

fn save_error(error: &anyhow::Error) -> String {
    if let Some(e) = error.downcast_ref::<io::Error>() {
        return e.kind().to_string();
    }
    if error.is::<toml::de::Error>() || error.is::<toml_edit::TomlError>() {
        return "invalid config.toml".into();
    }
    if error.is::<tempfile::PersistError>() {
        return "cannot replace config.toml".into();
    }
    "check config.toml or symlink".into()
}

fn cycle<T: Clone + Eq>(current: &mut T, values: &[T], back: bool) {
    let index = values.iter().position(|x| x == current).unwrap_or(0);
    current.clone_from(&values[(index + if back { values.len() - 1 } else { 1 }) % values.len()]);
}
fn change(ui: &mut Ui, index: usize, back: bool, palettes: &[Palette]) {
    match index {
        0 => cycle(
            &mut ui.theme,
            &[Theme::Aurora, Theme::Terminal, Theme::Plain],
            back,
        ),
        1 => cycle(&mut ui.palette, palettes, back),
        2 => cycle(
            &mut ui.motion,
            &[
                Motion::Auto,
                Motion::Off,
                Motion::Subtle,
                Motion::Ambient,
                Motion::Fine,
            ],
            back,
        ),
        3 => cycle(
            &mut ui.age,
            &[Age::Auto, Age::Relative, Age::Seconds, Age::Iso],
            back,
        ),
        4 => ui.panel = Some(ui.panel == Some(false)),
        5 => ui.wrap = Some(ui.wrap == Some(false)),
        i => {
            let col = FIELDS[i - 6];
            let mut fields = ui.fields().to_vec();
            if fields.contains(&col) {
                fields.retain(|c| *c != col);
            } else {
                fields.push(col);
            }
            ui.columns = Some(fields);
        }
    }
}

fn rows(ui: &Ui) -> Vec<Row> {
    let state = |on| {
        if on {
            "on".to_owned()
        } else {
            "off".to_owned()
        }
    };
    let mut list = vec![
        Row::Section("Appearance"),
        Row::Option("Theme".into(), name(ui.theme)),
        Row::Option("Palette".into(), ui.palette.name().into()),
        Row::Option("Motion".into(), name(ui.motion)),
        Row::Text(String::new()),
        Row::Section("Layout"),
        Row::Option("Age format".into(), name(ui.age)),
        Row::Option("Input panel".into(), state(ui.panel != Some(false))),
        Row::Option("Wrap command".into(), state(ui.wrap != Some(false))),
        Row::Text(String::new()),
        Row::Section("Result columns"),
    ];
    for col in FIELDS {
        list.push(Row::Option(
            format!("{col:?}"),
            state(ui.fields().contains(&col)),
        ));
    }
    list
}
impl Screen {
    pub(super) fn settings(
        &mut self,
        hits: &[recursh_core::EventRef<'_>],
        query: &str,
        selected: usize,
        view: &crate::View,
        all: bool,
    ) -> Result<()> {
        self.clear_image()?;
        let compact = !self.expanded;
        if compact {
            self.toggle()?;
        }
        let palettes = super::palette::available();
        let original = self.ui.clone();
        let previous_columns = std::mem::replace(&mut self.columns, Columns::Configured);
        let mut apply = false;
        let mut redraw = true;
        let mut index: usize = 0;
        let mut hint = String::from("Space change   Enter save");
        loop {
            let frame = if redraw {
                self.lines.clear();
                redraw = false;
                self.render(hits, query, selected, view, all, false)?
            } else {
                Vec::new()
            };
            let options = rows(&self.ui);
            let focus = options
                .iter()
                .enumerate()
                .filter(|(_, r)| matches!(r, Row::Option(..)))
                .nth(index)
                .map_or(0, |(i, _)| i);
            self.dialog(frame, Dialog::Settings, &options, focus, &hint)?;
            while let Some(when) = self.glow.as_ref().and_then(Glow::deadline) {
                if event::poll(when.saturating_duration_since(std::time::Instant::now()))? {
                    break;
                }
                let mut changes = Vec::new();
                if let Some(glow) = &mut self.glow {
                    glow.paint(&mut changes, std::time::Instant::now())?;
                }
                if !changes.is_empty() {
                    self.dialog(changes, Dialog::Settings, &options, focus, &hint)?;
                }
            }
            let Event::Key(k) = event::read()? else {
                redraw = true;
                continue;
            };
            if k.kind == KeyEventKind::Release {
                continue;
            }
            match k.code {
                KeyCode::Esc | KeyCode::F(2) => break,
                KeyCode::Char('c' | 'g') if k.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Up => index = index.saturating_sub(1),
                KeyCode::Down => index = (index + 1).min(5 + FIELDS.len()),
                KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') => {
                    self.clear_image()?;
                    change(&mut self.ui, index, k.code == KeyCode::Left, &palettes);
                    self.glow = Glow::new(&self.ui);
                    self.styled = styled(&self.ui);
                    redraw = true;
                }
                KeyCode::Enter => {
                    if let Err(error) = Root::Config
                        .resolve()
                        .map_err(anyhow::Error::from)
                        .and_then(|dir| save(&dir.join("config.toml"), &self.ui))
                    {
                        let reason = save_error(&error);
                        hint = format!("Save failed ({reason})   Enter retry");
                        continue;
                    }
                    apply = true;
                    break;
                }
                _ => {}
            }
        }
        self.clear_image()?;
        if !apply {
            self.ui = original;
            self.columns = previous_columns;
            self.glow = Glow::new(&self.ui);
            self.styled = styled(&self.ui);
        }
        self.lines.clear();
        if compact {
            self.toggle()?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    #[test]
    fn legacy_motion_uses_fine() {
        let config = Config::parse("[ui]\nmotion='rich'");
        assert_eq!(config.ui.motion, Motion::Fine);
    }
    #[test]
    fn malformed_documents_are_not_overwritten() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("config.toml");
        for original in ["[ui", "ui = 1", "[[ui]]"] {
            fs::write(&path, original)?;
            assert!(save(&path, &Ui::default()).is_err());
            assert_eq!(fs::read_to_string(&path)?, original);
        }
        Ok(())
    }
    #[test]
    fn preserve_other_settings() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("config.toml");
        let mut ui = Ui::default();
        save(&path, &ui)?;
        fs::write(
            &path,
            "[search]\nscope='local'\n[ui]\nprompt='test'\nfuture=true\nage='bad' # note\n",
        )?;
        change(&mut ui, 3, true, &[]);
        change(&mut ui, 9, false, &[]);
        save(&path, &ui)?;
        let data = fs::read_to_string(&path)?;
        assert!(data.contains("future=true"));
        assert!(data.contains("# note") && data.contains("scope='local'"));
        let saved = Config::parse(&data).ui;
        assert_eq!(saved.prompt.as_deref(), Some("test"));
        assert_eq!(saved.age, Age::Iso);
        assert!(saved.fields().contains(&Column::Shell));
        Ok(())
    }
}

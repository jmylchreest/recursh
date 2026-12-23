use super::{
    Glow, Screen, Theme, Ui,
    dialog::{Dialog, Row},
    table::Columns,
};
use crate::config::{Age, Column, Motion, Palette, Style};
use crate::matching::Ranking;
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
    ensure!(
        doc.get("search").is_none_or(toml_edit::Item::is_table_like),
        "invalid search table"
    );
    let item = &mut doc["search"]["ranking"];
    let mut value = Value::from(name(ui.ranking));
    if let Some(old) = item.as_value() {
        *value.decor_mut() = old.decor().clone();
    }
    *item = toml_edit::Item::Value(value);
    let mut cols = toml_edit::Array::new();
    for field in ui.fields() {
        cols.push(name(field));
    }
    for (key, mut value) in [
        ("columns", Value::Array(cols)),
        ("age", name(ui.age).into()),
        ("style", name(ui.style).into()),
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

pub(super) fn cycle<T: Clone + Eq>(current: &mut T, values: &[T], back: bool) {
    let index = values.iter().position(|x| x == current).unwrap_or(0);
    current.clone_from(&values[(index + if back { values.len() - 1 } else { 1 }) % values.len()]);
}
fn change(ui: &mut Ui, index: usize, back: bool, palettes: &[Palette]) {
    match index {
        0 => cycle(
            &mut ui.theme,
            &[Theme::Rich, Theme::Terminal, Theme::Plain],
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
        6 => cycle(
            &mut ui.style,
            &[Style::Expanded, Style::Compact, Style::Inline],
            back,
        ),
        i if i == 7 + FIELDS.len() => cycle(
            &mut ui.ranking,
            &[
                Ranking::Balanced,
                Ranking::Recent,
                Ranking::Frequency,
                Ranking::Relevance,
            ],
            back,
        ),
        i => {
            let col = FIELDS[i - 7];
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

fn rows(ui: &Ui, glow: Option<&Glow>) -> Vec<Row> {
    let motion = match (ui.motion, glow) {
        (Motion::Auto, Some(g)) => format!("auto ({} · {})", name(g.effect()), g.session_label()),
        (Motion::Auto, None) => "auto (off)".into(),
        (choice, _) => name(choice),
    };
    let state = |on| {
        if on {
            "on".to_owned()
        } else {
            "off".to_owned()
        }
    };
    let mut list = vec![
        Row::Section("Appearance"),
        Row::Option("Renderer".into(), name(ui.theme)),
        Row::Option("Theme".into(), ui.palette.name().into()),
        Row::Option("Motion".into(), motion),
        Row::Text(String::new()),
        Row::Section("Layout"),
        Row::Option("Age format".into(), name(ui.age)),
        Row::Option("Input panel".into(), state(ui.panel != Some(false))),
        Row::Option("Wrap commands".into(), state(ui.wrap != Some(false))),
        Row::Option("Initial layout".into(), name(ui.style)),
        Row::Text(String::new()),
        Row::Section("Result columns"),
    ];
    for col in FIELDS {
        list.push(Row::Option(
            format!("{col:?}"),
            state(ui.fields().contains(&col)),
        ));
    }
    list.extend([
        Row::Text(String::new()),
        Row::Section("Search"),
        Row::Option("Fuzzy ranking".into(), name(ui.ranking)),
    ]);
    list
}
fn next_group(rows: &[Row], focus: usize, back: bool) -> usize {
    let mut starts = Vec::new();
    let mut option = 0;
    for (i, row) in rows.iter().enumerate() {
        match row {
            Row::Section(_) => starts.push((i, option)),
            Row::Option(..) => option += 1,
            _ => {}
        }
    }
    if starts.is_empty() {
        return 0;
    }
    let current = starts
        .partition_point(|(i, _)| *i < focus)
        .saturating_sub(1);
    let step = if back { starts.len() - 1 } else { 1 };
    starts[(current + step) % starts.len()].1
}

impl Screen {
    pub(super) fn preview_appearance(
        &mut self,
        previous: Option<super::glow::Playback>,
    ) -> Result<()> {
        let mut next = Glow::new(&self.ui);
        if let Some(glow) = &mut next
            && let Some(playback) = previous
        {
            glow.resume(playback);
        }
        if self
            .glow
            .as_ref()
            .is_some_and(|g| g.motion_changed(&self.ui))
        {
            self.clear_image()?;
        }
        self.glow = next;
        self.styled = styled(&self.ui);
        Ok(())
    }

    fn settings_rows(&self, height: u16, index: usize) -> (Vec<Row>, usize) {
        let mut options = rows(&self.ui, self.glow.as_ref());
        let overhead = if self.expanded {
            self.dialog_reserve(height) + 4
        } else {
            3
        };
        if usize::from(height.saturating_sub(overhead)) < options.len() {
            options.retain(|r| !matches!(r, Row::Text(_)));
        }
        let focus = options
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, Row::Option(..)))
            .nth(index)
            .map_or(0, |(i, _)| i);
        (options, focus)
    }

    fn wait_settings(
        &mut self,
        live: &super::LiveHistory<'_>,
        options: &[Row],
        focus: usize,
        hint: &str,
    ) -> Result<bool> {
        let mut check = std::time::Instant::now() + super::INTERVAL;
        loop {
            let when = if self.expanded {
                self.glow.as_ref().and_then(Glow::deadline)
            } else {
                None
            };
            let ready = event::poll(
                when.map_or(check, |at| at.min(check))
                    .saturating_duration_since(std::time::Instant::now()),
            )?;
            if ready || std::time::Instant::now() >= check {
                if live.dialog_stale()? {
                    return Ok(false);
                }
                check = std::time::Instant::now() + super::INTERVAL;
            }
            if ready {
                break;
            }
            if when.is_none_or(|at| at > std::time::Instant::now()) {
                continue;
            }
            let mut changes = Vec::new();
            if let Some(glow) = &mut self.glow {
                glow.paint(&mut changes, std::time::Instant::now())?;
            }
            if !changes.is_empty() {
                self.dialog(changes, Dialog::Settings, options, focus, hint)?;
            }
        }
        Ok(true)
    }
    pub(super) fn settings(
        &mut self,
        hits: &[recursh_core::EventRef<'_>],
        query: &str,
        selected: usize,
        view: &crate::View,
        all: bool,
        live: &super::LiveHistory<'_>,
    ) -> Result<()> {
        #[cfg(test)]
        if self.gallery.is_some() {
            self.clear_image()?;
        }
        let initial = self.glow.as_ref().map(Glow::playback);
        let mut playback = initial;
        let compact = !self.expanded;
        let palettes = super::palette::available();
        let original = self.ui.clone();
        let previous_columns = std::mem::replace(&mut self.columns, Columns::Configured);
        let mut apply = false;
        let mut redraw = true;
        let mut index: usize = 0;
        let mut hint = String::from("Space change   Enter save   Tab section");
        loop {
            let frame = if redraw && !compact {
                self.lines.clear();
                redraw = false;
                self.render(hits, query, selected, view, all, false)?
            } else {
                Vec::new()
            };
            let size = crossterm::terminal::size()?;
            let (options, focus) = self.settings_rows(size.1, index);
            if compact {
                let (prompt, _) = self.input(
                    hits.get(selected),
                    &self.scope_prompt(view),
                    query,
                    false,
                    size.0,
                );
                self.settings_preview(&options, focus, &hint, &prompt, size)?;
            } else {
                self.dialog(frame, Dialog::Settings, &options, focus, &hint)?;
            }
            if !self.wait_settings(live, &options, focus, &hint)? {
                break;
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
                KeyCode::Tab | KeyCode::BackTab => {
                    index = next_group(
                        &options,
                        focus,
                        k.code == KeyCode::BackTab || k.modifiers.contains(KeyModifiers::SHIFT),
                    );
                }
                KeyCode::Up => index = index.saturating_sub(1),
                KeyCode::Down => index = (index + 1).min(7 + FIELDS.len()),
                KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') => {
                    change(&mut self.ui, index, k.code == KeyCode::Left, &palettes);
                    if index <= 2 {
                        playback = self.glow.as_ref().map(Glow::playback).or(playback);
                        self.preview_appearance(playback)?;
                    }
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
        if !apply {
            self.ui = original;
            self.columns = previous_columns;
            self.preview_appearance(initial)?;
        }
        self.lines.clear();
        if compact {
            self.clear_preview()?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    #[test]
    fn section_navigation_wraps_and_skips_spacers() {
        let mut options = rows(&Ui::default(), None);
        for _ in 0..2 {
            assert_eq!(next_group(&options, 2, false), 3);
            assert_eq!(next_group(&options, 1, true), 13);
            assert_eq!(next_group(&options, options.len() - 1, false), 0);
            options.retain(|r| !matches!(r, Row::Text(_)));
        }
    }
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
        change(&mut ui, 6, false, &[]);
        change(&mut ui, 10, false, &[]);
        change(&mut ui, 7 + FIELDS.len(), false, &[]);
        save(&path, &ui)?;
        let data = fs::read_to_string(&path)?;
        assert!(data.contains("future=true"));
        assert!(data.contains("# note") && data.contains("scope='local'"));
        let saved = Config::parse(&data).ui;
        assert_eq!(saved.prompt.as_deref(), Some("test"));
        assert_eq!(saved.ranking, Ranking::Recent);
        assert_eq!(saved.age, Age::Iso);
        assert_eq!(saved.style, Style::Compact);
        assert!(saved.fields().contains(&Column::Shell));
        Ok(())
    }
}

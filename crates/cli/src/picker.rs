mod busy;
mod complete;
mod table;
pub use busy::loading;
#[cfg(test)]
mod demo;
mod dialog;
mod editor;
mod glow;
mod palette;
mod panel;
mod scope;
mod settings;
use crate::config::{ContextLabel, Position, Style, Theme, Ui};
use crate::{View, console, matching::Matcher};
use anyhow::{Result, ensure};
use crossterm::{
    cursor::{Hide, MoveTo, MoveToColumn, Show},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use crossterm::{
    cursor::{MoveDown, MoveUp},
    queue,
};
use glow::{Glow, Pulse};
use recursh_core::display;
use recursh_store::LiveHistory;

use std::{
    fs::{File, OpenOptions},
    io::{self, IsTerminal, Write},
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

struct Screen {
    #[cfg(test)]
    gallery: Option<demo::Gallery>,
    matcher: Matcher,
    completion: complete::Completion,
    columns: table::Columns,
    tty: File,
    expanded: bool,
    glow: Option<Glow>,
    ui: Ui,
    style: Style,
    styled: bool,
    preview_height: u16,
    cursor: u16,
    cursor_row: Option<u16>,
    editor: editor::Editor,
    lines: Vec<String>,
    panel_height: u16,
    tick: Instant,
    relative: Option<Instant>,
}
impl Drop for Screen {
    fn drop(&mut self) {
        if self.expanded {
            let _ = self.clear_image();
            let _ = execute!(self.tty, LeaveAlternateScreen);
        } else {
            let _ = self.clear_preview();
        }
        let _ = execute!(
            self.tty,
            event::DisableBracketedPaste,
            MoveToColumn(0),
            Clear(ClearType::CurrentLine),
            Show
        );
        let _ = terminal::disable_raw_mode();
    }
}
pub fn clip(text: &str, width: u16) -> String {
    let mut left = usize::from(width.saturating_sub(1));
    display(text)
        .graphemes(true)
        .take_while(|c| {
            left.checked_sub(c.width()).is_some_and(|n| {
                left = n;
                true
            })
        })
        .collect()
}
impl Screen {
    fn open(widget: bool) -> Result<Self> {
        let tty = OpenOptions::new().write(true).open("/dev/tty")?;
        let config = crate::config::Config::load()?;
        let style = config.style(widget)?;
        terminal::enable_raw_mode()?;
        let mut screen = Self {
            #[cfg(test)]
            gallery: demo::Gallery::new(),
            matcher: Matcher::new(config.search.mode, ""),
            completion: complete::Completion::default(),
            columns: table::Columns::Configured,
            tty,
            expanded: false,
            glow: Glow::new(&config.ui),
            styled: settings::styled(&config.ui),
            style,
            ui: config.ui,
            preview_height: 0,
            cursor: 0,
            cursor_row: None,
            editor: editor::Editor::default(),
            lines: Vec::new(),
            panel_height: 0,
            tick: Instant::now(),
            relative: None,
        };
        execute!(screen.tty, Hide, event::EnableBracketedPaste)?;
        if style == Style::Expanded {
            screen.toggle()?;
        }
        Ok(screen)
    }

    fn pulse(&mut self, pulse: Pulse) {
        if let Some(glow) = &mut self.glow {
            glow.trigger(pulse);
        }
    }
    fn position_cursor(&self, frame: &mut Vec<u8>) -> io::Result<()> {
        if let Some(y) = self.cursor_row {
            queue!(frame, MoveTo(self.cursor, y))
        } else {
            queue!(frame, MoveToColumn(self.cursor))
        }
    }
    fn animate(&mut self) -> Result<()> {
        if let Some(glow) = &mut self.glow {
            let mut changes = Vec::new();
            glow.paint(&mut changes, Instant::now())?;
            if !changes.is_empty() {
                self.position_cursor(&mut changes)?;
                self.tty.write_all(&changes)?;
                self.tty.flush()?;
            }
        }
        Ok(())
    }
    fn clear_image(&mut self) -> io::Result<()> {
        if let Some(glow) = &self.glow {
            glow.clear_image(&mut self.tty)?;
        }
        #[cfg(test)]
        if let Some(gallery) = &self.gallery {
            gallery.clear(&mut self.tty)?;
        }
        Ok(())
    }
    fn toggle(&mut self) -> Result<()> {
        if self.expanded {
            self.clear_image()?;
            execute!(self.tty, LeaveAlternateScreen)?;
        } else {
            self.clear_preview()?;
            self.lines.clear();
            execute!(self.tty, EnterAlternateScreen)?;
        }
        self.expanded = !self.expanded;
        self.pulse(Pulse::Open);
        Ok(())
    }

    fn clear_preview(&mut self) -> Result<()> {
        if self.preview_height > 0 {
            if self.ui.position == Position::Below {
                execute!(self.tty, MoveDown(self.preview_height))?;
            }
            for _ in 0..self.preview_height {
                execute!(self.tty, Clear(ClearType::CurrentLine), MoveUp(1))?;
            }
            self.preview_height = 0;
        }
        Ok(())
    }

    fn preview(&mut self, frame: &mut Vec<u8>, lines: &[String]) -> Result<()> {
        let height = u16::try_from(lines.len())?;
        if height == 0 {
            return self.clear_preview();
        }
        let above = self.ui.position == Position::Above;
        if self.preview_height != height {
            self.clear_preview()?;
            for _ in 0..height {
                frame.extend_from_slice(b"\r\n");
            }
            self.preview_height = height;
        } else if !above {
            queue!(frame, MoveDown(height))?;
        }
        if above {
            queue!(frame, MoveUp(height))?;
        } else if height > 1 {
            queue!(frame, MoveUp(height - 1))?;
        }
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                queue!(frame, MoveDown(1))?;
            }
            queue!(frame, MoveToColumn(0), Clear(ClearType::CurrentLine))?;
            frame.extend_from_slice(line.as_bytes());
        }
        if above {
            queue!(frame, MoveDown(1))?;
        } else {
            queue!(frame, MoveUp(height))?;
        }
        Ok(())
    }

    fn line(&mut self, frame: &mut Vec<u8>, y: u16, text: String) -> Result<()> {
        let old = &mut self.lines[usize::from(y)];
        if *old != text {
            queue!(frame, MoveTo(0, y), Clear(ClearType::CurrentLine))?;
            frame.extend_from_slice(text.as_bytes());
            *old = text;
        }
        Ok(())
    }

    fn refresh_history(&mut self, live: &mut LiveHistory<'_>) -> Result<()> {
        if live.changed()? {
            self.working("Updating history", || live.refresh())?;
            self.completion.invalidate_history();
        }
        Ok(())
    }

    fn update_choices(&mut self, query: &str, view: &View, live: &LiveHistory<'_>) {
        if self.editor.at == query.len() {
            self.completion.update(query, view, live.history());
        } else {
            self.completion.clear_choices();
        }
    }

    fn browse(
        &mut self,
        live: &LiveHistory<'_>,
        (rows, query, view, all): (&[recursh_core::EventRef<'_>], &str, &View, bool),
        selected: &mut usize,
        confirm: &mut bool,
        deadline: &mut Instant,
    ) -> Result<Option<Event>> {
        let mut redraw = true;
        Ok(loop {
            if redraw {
                self.draw(rows, query, *selected, view, all, *confirm)?;
            }
            redraw = true;
            match wait(self, live, deadline)? {
                Input::Refresh => break None,
                Input::Clock if self.expanded => {
                    let (w, h) = terminal::size()?;
                    #[cfg(test)]
                    if self.gallery.is_some() {
                        continue;
                    }
                    if self.lines.len() != usize::from(h) || h == 0 {
                        continue;
                    }
                    let mut frame = Vec::new();
                    self.table(&mut frame, rows, *selected, w, h, self.reserved(h))?;
                    redraw = false;
                    if !frame.is_empty() {
                        self.position_cursor(&mut frame)?;
                        self.tty.write_all(&frame)?;
                    }
                }
                Input::Resize | Input::Clock => {}
                Input::Paste(text) => break Some(Event::Paste(text)),
                Input::Key(k)
                    if self.expanded
                        && k.code == KeyCode::Char('?')
                        && !k
                            .modifiers
                            .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL)
                        && !query.ends_with('\\')
                        && !self.completion.active()
                        && !rows.is_empty() =>
                {
                    self.details(&rows[*selected])?;
                    *confirm = false;
                }
                Input::Key(k) if k.code == KeyCode::F(2) => {
                    self.settings(rows, query, *selected, view, all)?;
                    *confirm = false;
                }
                Input::Key(k) if self.editor.move_cursor(query, k) => {
                    *confirm = false;
                    self.update_choices(query, view, live);
                }
                Input::Key(k) if self.completion.handle(k.code, query) => {}
                Input::Key(mut k)
                    if matches!(k.code, KeyCode::Tab | KeyCode::Enter)
                        && self.completion.active() =>
                {
                    k.code = KeyCode::Tab;
                    break Some(Event::Key(k));
                }
                Input::Key(k)
                    if k.code == KeyCode::Char('t')
                        && k.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    self.columns.toggle();
                    *confirm = false;
                }
                Input::Key(k) => {
                    match navigate(k, self.ui.position, selected, rows.len(), confirm)? {
                        None => *confirm = false,
                        Some(Event::Key(next)) if next.code == KeyCode::Tab => {
                            self.toggle()?;
                            *confirm = false;
                        }
                        Some(next) => break Some(next),
                    }
                }
            }
        })
    }
    fn search<'a>(
        &mut self,
        live: &'a LiveHistory<'_>,
        view: &View,
        q: &crate::filter::Query,
        all: bool,
    ) -> Result<Vec<recursh_core::EventRef<'a>>> {
        if live.history().len() < 50_000 {
            return view.results(live.history(), q, &self.matcher, all);
        }
        let matcher = std::mem::take(&mut self.matcher);
        let result = self.working("Searching history", || {
            view.results(live.history(), q, &matcher, all)
        });
        self.matcher = matcher;
        result
    }

    const fn reserved(&self, h: u16) -> u16 {
        if self.panel_height > 0 {
            self.panel_height
        } else if h >= 5 {
            3
        } else {
            1
        }
    }

    fn list(
        &mut self,
        frame: &mut Vec<u8>,
        rows: &[recursh_core::EventRef<'_>],
        selected: usize,
        scope: &str,
        (w, h): (u16, u16),
    ) -> Result<()> {
        let above = self.ui.position == Position::Above;
        let reserved = self.reserved(h);
        self.table(frame, rows, selected, w, h, reserved)?;
        if h >= 5 {
            let status = self.completion.hint(w).unwrap_or_else(|| {
                let index = if rows.is_empty() { 0 } else { selected + 1 };
                let path = rows.get(selected).map_or("", |e| e.logical);
                let mut left = format!("{index}/{}", rows.len());
                if !scope.is_empty() {
                    left.push_str("   ");
                    left.push_str(scope);
                }
                footer(&left, path, w)
            });
            self.line(
                frame,
                if above { h - 1 } else { 0 },
                dim(status, self.styled),
            )?;
        }
        queue!(frame, MoveTo(0, self.prompt_y(h)))?;
        Ok(())
    }

    fn scope_prompt(&self, view: &View) -> String {
        let shared = view.scope.shared;
        let label = if view.host.is_empty() {
            if shared {
                "global".to_owned()
            } else {
                "local".to_owned()
            }
        } else {
            format!("@{}", display(&view.host.join(", ")))
        };
        if self.matcher.mode == crate::matching::Mode::Fuzzy {
            label
        } else {
            format!("{label} {}", self.matcher.mode.label())
        }
    }

    fn draw(
        &mut self,
        rows: &[recursh_core::EventRef<'_>],
        query: &str,
        selected: usize,
        view: &View,
        all: bool,
        confirm: bool,
    ) -> Result<()> {
        #[cfg(test)]
        if self.expanded
            && let Some(mut gallery) = self.gallery.take()
        {
            if self.completion.active() {
                if self.lines.is_empty() {
                    gallery.clear(&mut self.tty)?;
                }
                self.gallery = Some(gallery);
            } else {
                self.lines.clear();
                let result = gallery.show(self, rows, selected, query, view, all);
                self.gallery = Some(gallery);
                return result;
            }
        }
        let mut frame = self.render(rows, query, selected, view, all, confirm)?;
        self.position_cursor(&mut frame)?;
        queue!(frame, Show)?;
        self.tty.write_all(&frame)?;
        self.tty.flush()?;
        Ok(())
    }

    fn input(
        &self,
        host: &str,
        label: &str,
        query: &str,
        confirm: bool,
        w: u16,
    ) -> (String, usize) {
        if confirm {
            let warning = clip(
                "Multiline command. Press Enter to select, Esc to cancel.",
                w,
            );
            let width = warning.width();
            (warning, width)
        } else {
            prompt_at(&self.ui, host, label, query, self.editor.at, w)
        }
    }

    fn render(
        &mut self,
        rows: &[recursh_core::EventRef<'_>],
        query: &str,
        selected: usize,
        view: &View,
        all: bool,
        confirm: bool,
    ) -> Result<Vec<u8>> {
        let (w, h) = terminal::size()?;
        let h = h.max(1);
        let shared = view.scope.shared;

        let label = self.scope_prompt(view);
        let hit = rows.get(selected);
        let (mut input, mut column) =
            self.input(hit.map_or("", |e| e.host), &label, query, confirm, w);
        let (panel, caret) = self.panel(query, &input, confirm, w, h);
        let height = if panel.is_empty() {
            0
        } else {
            u16::try_from(panel.len())? + 4
        };
        if height != self.panel_height {
            self.clear_image()?;
            self.lines.clear();
            self.panel_height = height;
        }
        if let Some(last) = panel.last() {
            input.clone_from(last);
        }
        self.cursor_row = self.expanded.then(|| self.prompt_y(h));
        if let Some((x, back)) = caret {
            column = x;
            self.cursor_row = Some(self.prompt_y(h) - u16::try_from(back)?);
        }
        let input_end = u16::try_from(input.width())?;
        self.cursor = u16::try_from(column)?;
        let mut frame = Vec::new();
        queue!(frame, Hide)?;
        let mut inline = String::new();
        if self.expanded {
            let mut context = if height > 0 { label } else { String::new() };
            if all {
                if !context.is_empty() {
                    context.push_str("   ");
                }
                context.push_str("repeats");
            }
            self.list(&mut frame, rows, selected, &context, (w, h))?;
            self.paint_panel(&mut frame, &panel, w, h)?;
        } else if self.completion.active() && h > 1 {
            let mut menu = self.suggestions(w, h.saturating_sub(2).max(1));
            if h > 2 {
                menu.push(dim(
                    self.completion.hint(w).unwrap_or_default(),
                    self.styled,
                ));
            }
            self.preview(&mut frame, &menu)?;
        } else if self.style != Style::Inline && h > 1 {
            self.preview(
                &mut frame,
                &[result(hit, w, &self.ui, self.styled, &self.matcher)],
            )?;
        } else {
            self.clear_preview()?;
            if !confirm {
                inline = result(
                    hit,
                    w.saturating_sub(input_end.saturating_add(2)),
                    &self.ui,
                    self.styled,
                    &self.matcher,
                );
            }
        }
        queue!(frame, MoveToColumn(0), Clear(ClearType::CurrentLine))?;
        let row = self.expanded.then_some(self.prompt_y(h));
        if let Some(glow) = &mut self.glow {
            let bar_width = if inline.is_empty() {
                w
            } else {
                input_end.saturating_add(3)
            };
            glow.set_padding(
                row.filter(|_| height > 0)
                    .map(|y| [y - (height - 4), y + 1]),
            );
            glow.reset(&input, bar_width, row, rows.is_empty(), shared);
            glow.paint(&mut frame, Instant::now())?;
        } else {
            frame.extend_from_slice(input.as_bytes());
        }
        if !inline.is_empty() {
            queue!(frame, MoveToColumn(input_end + 2))?;
            frame.extend_from_slice(inline.as_bytes());
        }
        Ok(frame)
    }
}

fn footer(left: &str, path: &str, w: u16) -> String {
    let width = usize::from(w.saturating_sub(1));
    let hint = "F2 Setup";
    if width < hint.width() + 4 {
        return clip(left, w);
    }
    let space = width - hint.width();
    let mut status = clip(left, u16::try_from(space - 1).unwrap_or(0));
    if !path.is_empty() && status.width() + path.width() + 5 <= space {
        status.push_str("   ");
        status.push_str(&display(path));
    }
    format!(
        "{status}{}{hint}",
        " ".repeat(space.saturating_sub(status.width()))
    )
}

fn dim(text: String, styled: bool) -> String {
    if styled && !text.is_empty() {
        format!("\x1b[2m{text}\x1b[0m")
    } else {
        text
    }
}

fn result(
    hit: Option<&recursh_core::EventRef<'_>>,
    w: u16,
    ui: &Ui,
    styled: bool,
    matcher: &Matcher,
) -> String {
    let Some(e) = hit else {
        return clip("No matching commands", w);
    };
    let mut text = clip(e.command, w);
    let width = text.width();
    if styled {
        text = matcher.highlight(text);
    }
    let label = match ui.context {
        ContextLabel::None => return text,
        ContextLabel::Host => clip(e.host, 13),
        ContextLabel::HostAge => format!(
            "{}  {}",
            clip(e.host, 13),
            console::age_as(e.start_us, ui.age)
        ),
    };
    let spaces = usize::from(w).saturating_sub(1 + width + label.width());
    if spaces >= 2 {
        text.push_str(&" ".repeat(spaces));
        text.push_str(&dim(label, styled));
    }
    text
}

fn prompt_at(ui: &Ui, host: &str, scope: &str, query: &str, at: usize, w: u16) -> (String, usize) {
    let suffix = clip(&query[at..], w / 3 + 1);
    let room = w.saturating_sub(u16::try_from(suffix.width()).unwrap_or(w));
    let mut input = prompt(ui, host, scope, &query[..at], room);
    let col = input.width();
    input.push_str(&clip(
        &query[at..],
        w.saturating_sub(u16::try_from(col).unwrap_or(w)),
    ));
    (input, col)
}

#[allow(
    clippy::literal_string_with_formatting_args,
    reason = "placeholders belong to the user prompt template"
)]
fn prompt(ui: &Ui, host: &str, scope: &str, query: &str, w: u16) -> String {
    let host = if matches!(host, "" | "unknown") {
        "recursh"
    } else {
        host
    };
    let template = ui.prompt.as_deref().unwrap_or_else(|| {
        if scope.starts_with('@') {
            "{scope}: "
        } else {
            "({host}): "
        }
    });
    let prefix = template
        .replace("{host}", &clip(host, 13))
        .replace("{scope}", scope);
    let prefix = if template.contains("{scope}") {
        prefix
    } else {
        format!("[{scope}] {prefix}")
    };
    let mut text = clip(&prefix, w.saturating_sub(1) / 2 + 1);
    let mut left = usize::from(w.saturating_sub(1)).saturating_sub(text.width());
    let query = display(query);
    let mut start = query.len();
    for (index, c) in query.grapheme_indices(true).rev() {
        let Some(rest) = left.checked_sub(c.width()) else {
            break;
        };
        left = rest;
        start = index;
    }
    text.push_str(&query[start..]);
    text
}
const INTERVAL: Duration = Duration::from_millis(200);
enum Input {
    Paste(String),
    Refresh,
    Resize,
    Clock,
    Key(event::KeyEvent),
}

fn wait(screen: &mut Screen, live: &LiveHistory<'_>, deadline: &mut Instant) -> Result<Input> {
    loop {
        if Instant::now() >= *deadline {
            *deadline = Instant::now() + INTERVAL;
            if screen
                .relative
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(1))
            {
                screen.relative = Some(Instant::now());
                return Ok(Input::Refresh);
            }
            if live.changed()? {
                screen.pulse(Pulse::Refresh);
                return Ok(Input::Refresh);
            }
        }
        if screen.tick.elapsed() >= Duration::from_secs(1) {
            screen.tick = Instant::now();
            if (screen.expanded
                && screen.columns == table::Columns::Configured
                && screen.ui.fields().contains(&crate::config::Column::Age)
                && screen.ui.age != crate::config::Age::Iso)
                || (!screen.expanded && screen.ui.context == ContextLabel::HostAge)
            {
                return Ok(Input::Clock);
            }
        }
        let frame = screen.glow.as_ref().and_then(Glow::deadline);
        let wake = frame.map_or(*deadline, |at| at.min(*deadline));
        if event::poll(wake.saturating_duration_since(Instant::now()))? {
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => return Ok(Input::Key(k)),
                Event::Resize(..) => return Ok(Input::Resize),
                Event::Paste(text) => return Ok(Input::Paste(text)),
                _ => {}
            }
        } else if frame.is_some_and(|at| at <= Instant::now()) {
            screen.animate()?;
        }
    }
}

fn movement(key: event::KeyEvent, position: Position) -> Option<isize> {
    let up = if position == Position::Above { 1 } else { -1 };
    match (key.code, key.modifiers.contains(KeyModifiers::CONTROL)) {
        (KeyCode::Up, _) | (KeyCode::Char('p'), true) => Some(up),
        (KeyCode::Down, _) | (KeyCode::Char('n'), true) => Some(-up),
        (KeyCode::Char('r'), true) => Some(1),
        (KeyCode::Char('s'), true) => Some(-1),
        _ => None,
    }
}

// Apply queued moves in order so reversing at a boundary works. Never wait for
// a batch to fill, and yield to live history checks during long key repeats.
fn navigate(
    mut key: event::KeyEvent,
    position: Position,
    selected: &mut usize,
    len: usize,
    confirm: &mut bool,
) -> Result<Option<Event>> {
    for i in 1..=128 {
        let Some(delta) = movement(key, position) else {
            return Ok(Some(Event::Key(key)));
        };
        *confirm = false;
        *selected = selected
            .saturating_add_signed(delta)
            .min(len.saturating_sub(1));
        if i == 128 || !event::poll(Duration::ZERO)? {
            break;
        }
        match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => key = k,
            paste @ Event::Paste(_) => return Ok(Some(paste)),
            _ => break,
        }
    }
    Ok(None)
}

fn anchor_index(
    rows: &[recursh_core::EventRef<'_>],
    (writer, id, command): (String, String, String),
    all: bool,
) -> Option<usize> {
    rows.iter().position(|e| {
        if all {
            e.writer == writer && e.id == id
        } else {
            e.command == command
        }
    })
}

fn paste_query(query: &mut String, text: &str) {
    for c in text.chars() {
        if query.len() + c.len_utf8() > 4096 {
            break;
        }
        if !c.is_control() {
            query.push(c);
        } else if c.is_whitespace() {
            query.push(' ');
        }
    }
}

fn word_start(query: &str) -> usize {
    query
        .trim_end()
        .trim_end_matches(|c: char| !c.is_whitespace())
        .len()
}

fn edit_query(query: &mut String, key: event::KeyEvent) -> bool {
    editor::Editor::at_end(query).edit(query, key)
}

pub fn pick(
    live: &mut LiveHistory<'_>,
    mut view: View,
    mut query: String,
    mut all: bool,
    widget: bool,
    exchange: impl Fn() -> Result<Option<std::path::PathBuf>>,
) -> Result<Option<String>> {
    ensure!(!widget || !io::stdout().is_terminal(), "use Ctrl-R in Zsh");
    let mut screen = Screen::open(widget)?;
    screen.editor.at = query.len();
    let mut mode = view.mode.unwrap_or(screen.matcher.mode);
    let mut selected = 0usize;
    let mut confirm = false;
    let fixed_host = scope::initial_hosts(&mut view)?;
    let mut deadline = Instant::now() + INTERVAL;
    let mut anchor: Option<(String, String, String)> = None;
    loop {
        // Partial filter values are normal while typing. Never select a stale hit.
        screen.update_choices(&query, &view, live);
        let parsed = view.filters.parse(&query);
        let relative = parsed.as_ref().is_ok_and(crate::filter::Query::moving);
        screen.matcher = Matcher::new(mode, parsed.as_ref().map_or("", |q| q.text.as_str()));
        let rows = match parsed {
            Ok(q) => screen.search(live, &view, &q, all)?,
            Err(_) => Vec::new(),
        };
        screen.relative = relative.then(Instant::now);
        if let Some(previous) = anchor.take() {
            let index = anchor_index(&rows, previous, all);
            confirm &= index.is_some();
            selected = index.unwrap_or_default();
        }
        selected = selected.min(rows.len().saturating_sub(1));
        let key = screen.browse(
            live,
            (&rows, &query, &view, all),
            &mut selected,
            &mut confirm,
            &mut deadline,
        )?;
        if let Some(Event::Paste(text)) = key {
            screen.editor.paste(&mut query, &text);
            screen.pulse(Pulse::Edit);
            selected = 0;
            confirm = false;
            continue;
        }
        let Some(Event::Key(k)) = key else {
            anchor = rows
                .get(selected)
                .map(|e| (e.writer.to_owned(), e.id.to_owned(), e.command.to_owned()));
            screen.refresh_history(live)?;
            continue;
        };
        let edit = widget
            && screen.editor.at == query.len()
            && k.code == KeyCode::Right
            && k.modifiers.is_empty();
        match (k.code, k.modifiers.contains(KeyModifiers::CONTROL)) {
            (KeyCode::Tab, _) => {
                if let Some(global) = screen.completion.accept(&mut query) {
                    screen.set_scope(live, &mut view, &fixed_host, global, &exchange)?;
                }
                screen.editor.at = query.len();
                screen.pulse(Pulse::Edit);
                selected = 0;
            }
            (KeyCode::Char('f'), true) => {
                mode = mode.next();
                screen.pulse(Pulse::Scope);
                selected = 0;
            }
            (KeyCode::Char('d'), true) => {
                screen.pulse(Pulse::Scope);
                all = !all;
                selected = 0;
            }
            (KeyCode::Char('o'), true) => {
                screen.completion = complete::Completion::default();
                if screen.change_scope(live, &mut view, &fixed_host, &mut deadline, &exchange)? {
                    screen.pulse(Pulse::Scope);
                    selected = 0;
                }
            }
            (KeyCode::Esc, _) | (KeyCode::Char('c' | 'g'), true) => return Ok(None),
            _ if k.code == KeyCode::Enter || edit => {
                if let Some(event) = rows.get(selected) {
                    let command = event.command;
                    if command.chars().any(char::is_control) && (!confirm || edit) {
                        confirm = true;
                        continue;
                    }
                    screen.pulse(Pulse::Select);
                    screen.animate()?;
                    return Ok(Some(command.to_owned()));
                }
            }
            _ if screen.editor.move_cursor(&query, k) => {}
            _ if screen.editor.edit(&mut query, k) => {
                screen.pulse(Pulse::Edit);
                selected = 0;
            }
            _ => {}
        }
        confirm = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use event::KeyEvent;
    #[test]
    fn reverse_search_follows_history_in_both_layouts() {
        for (position, up) in [(Position::Above, 1), (Position::Below, -1)] {
            let ctrl = |c| {
                movement(
                    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL),
                    position,
                )
            };
            assert_eq!(ctrl('r'), Some(1));
            assert_eq!(ctrl('s'), Some(-1));
            assert_eq!(ctrl('p'), Some(up));
            assert_eq!(ctrl('n'), Some(-up));
            assert_eq!(ctrl('o'), None);
        }
    }
    #[test]
    fn delete_previous_word() {
        let mut input = String::from("git  👩‍💻 /src/my-file  ");
        let ctrl_w = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert!(edit_query(&mut input, ctrl_w));
        assert_eq!(input, "git  👩‍💻 ");
        assert!(edit_query(
            &mut input,
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT)
        ));
        assert_eq!(input, "git  ");
        assert!(edit_query(&mut input, ctrl_w));
        assert!(edit_query(&mut input, ctrl_w));
        assert!(input.is_empty());
    }
    #[test]
    fn clipping_and_deleting_use_whole_graphemes() {
        let mut input = String::from("a👩‍💻");
        assert_eq!(clip(&input, 4), input);
        assert_eq!(clip(&input, 3), "a");
        assert!(edit_query(
            &mut input,
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)
        ));
        assert_eq!(input, "a");
    }
    #[test]
    fn prompt_limits_host_and_keeps_query_end() {
        let ui = Ui::default();
        assert_eq!(prompt(&ui, "", "local", "hi", 80), "[local] (recursh): hi");
        assert_eq!(
            prompt(&ui, "abcdefghijklmnop", "local", "hi", 80),
            "[local] (abcdefghijkl): hi"
        );
        let narrow = prompt(&ui, "host", "local", "abcdefgh界", 10);
        assert!(narrow.ends_with("gh界"));
        assert!(narrow.width() < 10);
        assert!(!prompt(&ui, "a\x1b[2J", "local", "test", 80).contains('\x1b'));
    }
}

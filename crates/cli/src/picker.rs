mod glow;
mod scope;
use crate::config::{ContextLabel, Position, Style, Theme, Ui};
use crate::{View, console};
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
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

struct Screen {
    tty: File,
    expanded: bool,
    glow: Option<Glow>,
    ui: Ui,
    style: Style,
    styled: bool,
    two_lines: bool,
    cursor: u16,
    lines: Vec<String>,
}
impl Drop for Screen {
    fn drop(&mut self) {
        if self.expanded {
            let _ = execute!(self.tty, LeaveAlternateScreen);
        } else {
            let _ = self.clear_preview();
        }
        let _ = execute!(
            self.tty,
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
        .chars()
        .take_while(|c| {
            left.checked_sub(c.width().unwrap_or(0)).is_some_and(|n| {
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
            tty,
            expanded: false,
            glow: Glow::new(&config.ui),
            styled: config.ui.theme != Theme::Plain
                && std::env::var_os("NO_COLOR").is_none()
                && std::env::var("TERM").is_ok_and(|term| !matches!(term.as_str(), "" | "dumb")),
            style,
            ui: config.ui,
            two_lines: false,
            cursor: 0,
            lines: Vec::new(),
        };
        execute!(screen.tty, Hide)?;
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
    fn animate(&mut self) -> Result<()> {
        if let Some(glow) = &mut self.glow {
            let mut changes = Vec::new();
            glow.paint(&mut changes, Instant::now())?;
            if !changes.is_empty() {
                queue!(changes, MoveToColumn(self.cursor))?;
                self.tty.write_all(&changes)?;
                self.tty.flush()?;
            }
        }
        Ok(())
    }
    fn toggle(&mut self) -> Result<()> {
        if self.expanded {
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
        if self.two_lines {
            if self.ui.position == Position::Below {
                execute!(self.tty, MoveDown(1))?;
            }
            execute!(self.tty, Clear(ClearType::CurrentLine), MoveUp(1))?;
            self.two_lines = false;
        }
        Ok(())
    }

    fn preview(&mut self, frame: &mut Vec<u8>, result: &str) -> Result<()> {
        if !self.two_lines {
            frame.extend_from_slice(b"\r\n");
            self.two_lines = true;
        } else if self.ui.position == Position::Below {
            queue!(frame, MoveDown(1))?;
        }
        if self.ui.position == Position::Above {
            queue!(frame, MoveUp(1))?;
        }
        queue!(frame, MoveToColumn(0), Clear(ClearType::CurrentLine))?;
        frame.extend_from_slice(result.as_bytes());
        if self.ui.position == Position::Above {
            queue!(frame, MoveDown(1))?;
        } else {
            queue!(frame, MoveUp(1))?;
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

    fn list(
        &mut self,
        frame: &mut Vec<u8>,
        rows: &[recursh_core::EventRef<'_>],
        selected: usize,
        scope: &str,
        (w, h): (u16, u16),
    ) -> Result<()> {
        let above = self.ui.position == Position::Above;
        let y = |offset| if above { h - 1 - offset } else { offset };
        if self.lines.len() != usize::from(h) {
            queue!(frame, Clear(ClearType::All))?;
            self.lines = vec![String::new(); usize::from(h)];
        }
        let height = if h >= 5 { h - 3 } else { h - 1 };
        let first = selected
            .saturating_add(1)
            .saturating_sub(usize::from(height));
        for offset in 0..height {
            let i = first + usize::from(offset);
            let text = if let Some(e) = rows.get(i) {
                let marker = if i == selected { "> " } else { "  " };
                let text = clip(&format!("{marker}{}", e.command), w);
                if i == selected && self.styled {
                    format!("\x1b[1m{text}\x1b[0m")
                } else {
                    text
                }
            } else if i == 0 {
                clip("No matching commands", w)
            } else {
                String::new()
            };
            self.line(frame, y(offset + 1), text)?;
        }
        if h >= 5 {
            let help = clip(
                &format!(
                    "{scope}  Tab compact  ^R older  ^S newer  ^O scope  ^D repeats  Enter select  Esc cancel"
                ),
                w,
            );
            self.line(frame, y(h - 1), dim(help, self.styled))?;
            let details = rows.get(selected).map_or_else(String::new, |e| {
                clip(
                    &format!(
                        "{}  {}  {} ms  exit {}  {}",
                        e.host,
                        console::age(e.start_us),
                        e.duration_us / 1000,
                        e.exit,
                        e.logical
                    ),
                    w,
                )
            });
            self.line(frame, y(h - 2), dim(details, self.styled))?;
        }
        queue!(frame, MoveTo(0, y(0)))?;
        Ok(())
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
        let (w, h) = terminal::size()?;
        let h = h.max(1);
        let shared = view.scope.shared;
        let scope = scope_label(shared, all);
        let label = view.host.as_ref().map_or_else(
            || {
                if shared {
                    "global".to_owned()
                } else {
                    "local".to_owned()
                }
            },
            |host| format!("@{}", display(host)),
        );
        let hit = rows.get(selected);
        let input = if confirm {
            clip(
                "Multiline command. Press Enter to select, Esc to cancel.",
                w,
            )
        } else {
            prompt(&self.ui, hit.map_or("", |e| e.host), &label, query, w)
        };
        self.cursor = u16::try_from(input.width())?;
        let mut frame = Vec::new();
        queue!(frame, Hide)?;
        let mut inline = String::new();
        if self.expanded {
            self.list(&mut frame, rows, selected, scope, (w, h))?;
        } else if self.style != Style::Inline && h > 1 {
            self.preview(&mut frame, &result(hit, w, self.ui.context, self.styled))?;
        } else {
            self.clear_preview()?;
            if !confirm {
                inline = result(
                    hit,
                    w.saturating_sub(self.cursor.saturating_add(2)),
                    self.ui.context,
                    self.styled,
                );
            }
        }
        queue!(frame, MoveToColumn(0), Clear(ClearType::CurrentLine))?;
        if let Some(glow) = &mut self.glow {
            let row = self
                .expanded
                .then_some(if self.ui.position == Position::Above {
                    h - 1
                } else {
                    0
                });
            glow.reset(&input, w, row, rows.is_empty(), shared);
            glow.paint(&mut frame, Instant::now())?;
        } else {
            frame.extend_from_slice(input.as_bytes());
        }
        if !inline.is_empty() {
            queue!(frame, MoveToColumn(self.cursor + 2))?;
            frame.extend_from_slice(inline.as_bytes());
        }
        queue!(frame, MoveToColumn(self.cursor), Show)?;
        self.tty.write_all(&frame)?;
        self.tty.flush()?;
        Ok(())
    }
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
    context: ContextLabel,
    styled: bool,
) -> String {
    let Some(e) = hit else {
        return clip("No matching commands", w);
    };
    let mut text = clip(e.command, w);
    let label = match context {
        ContextLabel::None => return text,
        ContextLabel::Host => clip(e.host, 13),
        ContextLabel::HostAge => format!("{}  {}", clip(e.host, 13), console::age(e.start_us)),
    };
    let spaces = usize::from(w).saturating_sub(1 + text.width() + label.width());
    if spaces >= 2 {
        text.push_str(&" ".repeat(spaces));
        text.push_str(&dim(label, styled));
    }
    text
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
    for (index, c) in query.char_indices().rev() {
        let Some(rest) = left.checked_sub(c.width().unwrap_or(0)) else {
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
    Refresh,
    Resize,
    Key(event::KeyEvent),
}

fn wait(screen: &mut Screen, live: &LiveHistory<'_>, deadline: &mut Instant) -> Result<Input> {
    loop {
        if Instant::now() >= *deadline {
            *deadline = Instant::now() + INTERVAL;
            if live.changed()? {
                screen.pulse(Pulse::Refresh);
                return Ok(Input::Refresh);
            }
        }
        let frame = screen.glow.as_ref().and_then(Glow::deadline);
        let wake = frame.map_or(*deadline, |at| at.min(*deadline));
        if event::poll(wake.saturating_duration_since(Instant::now()))? {
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => return Ok(Input::Key(k)),
                Event::Resize(..) => return Ok(Input::Resize),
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
) -> Result<Option<event::KeyEvent>> {
    for i in 1..=128 {
        let Some(delta) = movement(key, position) else {
            return Ok(Some(key));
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
    let mut selected = 0usize;
    let mut confirm = false;
    let fixed_host = view.host.clone();
    let mut deadline = Instant::now() + INTERVAL;
    let mut anchor: Option<(String, String, String)> = None;
    loop {
        // Partial filter values are normal while typing. Never select a stale hit.
        let rows = view
            .results(live.history(), &query, all)
            .unwrap_or_default();
        if let Some(previous) = anchor.take() {
            if let Some(index) = anchor_index(&rows, previous, all) {
                selected = index;
            } else {
                selected = 0;
                confirm = false;
            }
        }
        selected = selected.min(rows.len().saturating_sub(1));
        let key = loop {
            screen.draw(&rows, &query, selected, &view, all, confirm)?;
            match wait(&mut screen, live, &mut deadline)? {
                Input::Refresh => break None,
                Input::Resize => {}
                Input::Key(k) => match navigate(
                    k,
                    screen.ui.position,
                    &mut selected,
                    rows.len(),
                    &mut confirm,
                )? {
                    None => confirm = false,
                    Some(next) if next.code == KeyCode::Tab => {
                        screen.toggle()?;
                        confirm = false;
                    }
                    Some(next) => break Some(next),
                },
            }
        };
        let Some(k) = key else {
            anchor = rows
                .get(selected)
                .map(|e| (e.writer.to_owned(), e.id.to_owned(), e.command.to_owned()));
            live.refresh()?;
            continue;
        };
        let edit = widget && k.code == KeyCode::Right && k.modifiers.is_empty();
        match (k.code, k.modifiers.contains(KeyModifiers::CONTROL)) {
            (KeyCode::Char('d'), true) => {
                screen.pulse(Pulse::Scope);
                all = !all;
                selected = 0;
            }
            (KeyCode::Char('o'), true) => {
                if screen.change_scope(
                    live,
                    &mut view,
                    fixed_host.as_deref(),
                    &mut deadline,
                    &exchange,
                )? {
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
            (KeyCode::Char('u'), true) => {
                screen.pulse(Pulse::Edit);
                query.clear();
                selected = 0;
            }
            (KeyCode::Backspace, _) => {
                screen.pulse(Pulse::Edit);
                query.pop();
                selected = 0;
            }
            (KeyCode::Char(c), false) if query.len() + c.len_utf8() <= 4096 => {
                screen.pulse(Pulse::Edit);
                query.push(c);
                selected = 0;
            }
            _ => {}
        }
        confirm = false;
    }
}

const fn scope_label(shared: bool, all: bool) -> &'static str {
    match (shared, all) {
        (true, true) => "global all",
        (true, false) => "global distinct",
        (false, true) => "local all",
        (false, false) => "local distinct",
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

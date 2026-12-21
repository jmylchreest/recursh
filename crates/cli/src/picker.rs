mod glow;
use crate::{View, console};
use anyhow::{Result, ensure};
use crossterm::{
    cursor::{Hide, MoveTo, MoveToColumn, Show},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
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
}
impl Drop for Screen {
    fn drop(&mut self) {
        if self.expanded {
            let _ = execute!(self.tty, LeaveAlternateScreen);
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
            execute!(self.tty, EnterAlternateScreen)?;
        }
        self.expanded = !self.expanded;
        self.pulse(Pulse::Open);
        Ok(())
    }
    fn inline(
        &mut self,
        rows: &[&recursh_core::Event],
        input: &str,
        selected: usize,
        confirm: bool,
        w: u16,
    ) -> Result<()> {
        let mut frame = Vec::new();
        execute!(frame, MoveToColumn(0), Clear(ClearType::CurrentLine))?;
        if let Some(glow) = &mut self.glow {
            glow.paint(&mut frame, Instant::now())?;
        } else {
            write!(frame, "{}", clip(&format!("{input}  "), w))?;
        }
        if !confirm {
            let result = rows.get(selected).map_or_else(
                || "No matching commands".to_owned(),
                |e| format!("{}  {}  {}/{}", e.command, e.host, selected + 1, rows.len()),
            );
            let used = u16::try_from(input.width())?.saturating_add(2);
            write!(frame, "{}", clip(&result, w.saturating_sub(used)))?;
        }
        self.tty.write_all(&frame)?;
        self.tty.flush()?;
        Ok(())
    }

    fn draw(
        &mut self,
        rows: &[&recursh_core::Event],
        query: &str,
        selected: usize,
        shared: bool,
        all: bool,
        confirm: bool,
    ) -> Result<()> {
        let (w, h) = terminal::size()?;
        let scope = scope_label(shared, all);
        let input = if confirm && !self.expanded {
            "Multiline command. Enter again to select, Esc to cancel.".to_owned()
        } else if self.expanded {
            format!("Recursh > {query}")
        } else {
            format!("Recursh > {}", clip(query, w / 3))
        };
        let input = clip(&input, w);
        if let Some(glow) = &mut self.glow {
            glow.reset(&input, w, self.expanded, rows.is_empty(), shared);
        }
        if !self.expanded {
            return self.inline(rows, &input, selected, confirm, w);
        }
        let height = usize::from(h.saturating_sub(5));
        let first = selected.saturating_add(1).saturating_sub(height);
        let mut frame = Vec::new();
        execute!(frame, Clear(ClearType::All), MoveTo(0, 0))?;
        write!(
            frame,
            "{}",
            clip(
                &format!("RECURSH    {scope}    {} results    live", rows.len()),
                w
            )
        )?;
        if let Some(glow) = &mut self.glow {
            glow.paint(&mut frame, Instant::now())?;
        } else {
            execute!(frame, MoveTo(0, 1))?;
            write!(frame, "{input}")?;
        }
        if rows.is_empty() && h >= 6 {
            execute!(frame, MoveTo(0, 3))?;
            write!(frame, "{}", clip("  No matching commands", w))?;
        }
        for (i, e) in rows.iter().skip(first).take(height).enumerate() {
            let row = u16::try_from(i)? + 3;
            execute!(frame, MoveTo(0, row))?;
            let active = i + first == selected;
            let marker = if active { ">" } else { " " };
            let line = if w < 58 {
                display(&e.command)
            } else {
                console::line(e)
            };
            let text = clip(&format!("{marker} {line}"), w);
            if active {
                write!(frame, "\x1b[7m{text}\x1b[0m")?;
            } else {
                write!(frame, "{text}")?;
            }
        }
        if h >= 5
            && let Some(e) = rows.get(selected)
        {
            execute!(frame, MoveTo(0, h - 2))?;
            write!(
                frame,
                "{}",
                clip(
                    &format!(
                        "  {}  {}  {} ms  exit {}",
                        e.host,
                        e.logical,
                        e.duration_us / 1000,
                        e.exit
                    ),
                    w
                )
            )?;
        }
        execute!(frame, MoveTo(0, h.saturating_sub(1)))?;
        write!(
            frame,
            "{}",
            clip(
                if confirm {
                    "Multiline command. Enter again to select, Esc to cancel."
                } else {
                    "Enter select  Tab compact  ^R scope  ^D repeats  Up/Down move  Esc cancel"
                },
                w
            )
        )?;
        self.tty.write_all(&frame)?;
        self.tty.flush()?;
        Ok(())
    }
}
const INTERVAL: Duration = Duration::from_millis(200);
fn wait(
    screen: &mut Screen,
    live: &mut LiveHistory<'_>,
    deadline: &mut Instant,
) -> Result<Option<event::KeyEvent>> {
    loop {
        if Instant::now() >= *deadline {
            *deadline = Instant::now() + INTERVAL;
            if live.refresh()? {
                screen.pulse(Pulse::Refresh);
                return Ok(None);
            }
        }
        let frame = screen.glow.as_ref().and_then(Glow::deadline);
        let wake = frame.map_or(*deadline, |at| at.min(*deadline));
        if event::poll(wake.saturating_duration_since(Instant::now()))? {
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => return Ok(Some(k)),
                Event::Resize(..) => return Ok(None),
                _ => {}
            }
        } else if frame.is_some_and(|at| at <= Instant::now()) {
            screen.animate()?;
        }
    }
}

pub fn pick(
    live: &mut LiveHistory<'_>,
    view: &View,
    mut query: String,
    mut all: bool,
    widget: bool,
    exchange: impl Fn() -> Result<Option<std::path::PathBuf>>,
) -> Result<Option<String>> {
    ensure!(!widget || !io::stdout().is_terminal(), "use Ctrl-R in Zsh");
    let tty = OpenOptions::new().write(true).open("/dev/tty")?;
    let config = crate::config::Config::load()?;
    terminal::enable_raw_mode()?;
    let mut screen = Screen {
        tty,
        expanded: false,
        glow: Glow::new(&config.ui),
    };
    execute!(screen.tty, Hide)?;
    if config.expanded(widget)? {
        screen.toggle()?;
    }
    let mut selected = 0usize;
    let mut confirm = false;
    let mut shared = view.scope.shared;
    let mut deadline = Instant::now() + INTERVAL;
    let mut anchor: Option<(String, String, String)> = None;
    loop {
        // Partial filter values are normal while typing. Never select a stale hit.
        let rows = view
            .results(live.history(), &query, all)
            .unwrap_or_default();
        if let Some((writer, id, command)) = anchor.take() {
            if let Some(index) = rows.iter().position(|e| {
                if all {
                    e.writer == writer && e.id == id
                } else {
                    e.command == command
                }
            }) {
                selected = index;
            } else {
                selected = 0;
                confirm = false;
            }
        }
        selected = selected.min(rows.len().saturating_sub(1));
        screen.draw(&rows, &query, selected, shared, all, confirm)?;
        let current = rows
            .get(selected)
            .map(|e| (e.writer.clone(), e.id.clone(), e.command.clone()));
        let Some(k) = wait(&mut screen, live, &mut deadline)? else {
            anchor = current;
            continue;
        };
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match (k.code, ctrl) {
            (KeyCode::Tab, _) => screen.toggle()?,
            (KeyCode::Char('d'), true) => {
                screen.pulse(Pulse::Scope);
                all = !all;
                selected = 0;
            }
            (KeyCode::Char('r'), true) => {
                let dir = if shared { None } else { exchange()? };
                shared = dir.is_some();
                live.set_scope(dir)?;
                screen.pulse(Pulse::Scope);
                selected = 0;
            }
            (KeyCode::Esc, _) | (KeyCode::Char('c' | 'g'), true) => return Ok(None),
            (KeyCode::Enter, _) => {
                if let Some((_, _, command)) = current {
                    if command.chars().any(char::is_control) && !confirm {
                        confirm = true;
                        continue;
                    }
                    screen.pulse(Pulse::Select);
                    screen.animate()?;
                    return Ok(Some(command));
                }
            }
            (KeyCode::Up, _) | (KeyCode::Char('p'), true) => selected = selected.saturating_sub(1),
            (KeyCode::Down, _) | (KeyCode::Char('n'), true) => selected += 1,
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

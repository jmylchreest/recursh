use super::{Screen, clip, table};
use crate::{config::Age, console};
use anyhow::Result;
use base64ct::{Base64, Encoding};
use crossterm::{
    cursor::{Hide, MoveTo},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    queue,
    terminal::{self, Clear, ClearType},
};
use recursh_core::{EventRef, display};
use std::io::Write;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) enum Row {
    Section(&'static str),
    Option(String, String),
    Fact(String, String),
    Text(String),
    Command(String),
}

#[derive(Clone, Copy)]
pub(super) enum Dialog {
    Details,
    Settings,
}

impl Dialog {
    fn width(self, columns: u16) -> u16 {
        match self {
            Self::Details => columns.saturating_sub(4).clamp(1, 96),
            Self::Settings => columns.saturating_sub(1).clamp(1, 52),
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Details => "Command details",
            Self::Settings => "Picker settings",
        }
    }
}

fn pair(label: &str, value: &str, width: u16) -> String {
    let value = clip(value, width.saturating_sub(3) + 1);
    let space = usize::from(width).saturating_sub(value.width());
    let label = clip(label, u16::try_from(space).unwrap_or(0));
    format!(
        "{label}{}{value}",
        " ".repeat(space.saturating_sub(label.width()))
    )
}

fn wrapped(rows: &mut Vec<Row>, text: &str, width: u16, row: fn(String) -> Row) {
    let mut line = String::new();
    let mut used = 0;
    for g in text.graphemes(true) {
        if used + g.width() > usize::from(width) && !line.is_empty() {
            rows.push(row(std::mem::take(&mut line)));
            used = 0;
        }
        line.push_str(g);
        used += g.width();
    }
    rows.push(row(line));
}

fn details(e: &EventRef<'_>, width: u16) -> Vec<Row> {
    let mut rows = Vec::new();
    for line in e.command.split('\n') {
        wrapped(&mut rows, &display(line), width, Row::Command);
    }
    rows.push(Row::Text(String::new()));
    rows.push(Row::Section("Execution"));
    let known = e.exit != -1;
    for (key, value) in [
        ("Started", console::age_as(e.start_us, Age::Iso)),
        (
            "Duration",
            e.duration_us
                .map_or_else(|| "unknown".into(), table::duration),
        ),
        (
            "Exit",
            if known {
                e.exit.to_string()
            } else {
                "unknown".into()
            },
        ),
        (
            "Hostname",
            if e.hostname().is_empty() {
                "unknown".into()
            } else {
                display(e.hostname())
            },
        ),
        ("User", display(e.username().unwrap_or("unknown"))),
        ("Shell", display(e.shell)),
    ] {
        rows.push(Row::Fact(key.into(), value));
    }
    rows.push(Row::Text(String::new()));
    rows.push(Row::Section("Directory"));
    wrapped(&mut rows, &display(e.logical), width, Row::Text);
    rows
}

fn desktop_clipboard() -> Option<std::process::Command> {
    use std::{env::var_os, process::Command};
    if super::session::Session::detect().is_remote() {
        return None;
    }
    if cfg!(target_os = "macos") {
        return Some(Command::new("/usr/bin/pbcopy"));
    }
    if var_os("WAYLAND_DISPLAY").is_some() {
        return Some(Command::new("/usr/bin/wl-copy"));
    }
    if var_os("DISPLAY").is_some() {
        let mut tool = Command::new("/usr/bin/xclip");
        tool.args(["-selection", "clipboard"]);
        return Some(tool);
    }
    None
}

fn copy_command(out: &mut impl Write, command: &str) -> std::io::Result<()> {
    copy_with(desktop_clipboard(), out, command)
}

fn copy_with(
    helper: Option<std::process::Command>,
    out: &mut impl Write,
    command: &str,
) -> std::io::Result<()> {
    use std::{io, process::Stdio};
    if let Some(mut tool) = helper {
        // Keep history out of process arguments and the picker output stream.
        match tool
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                let written = child
                    .stdin
                    .take()
                    .ok_or(io::ErrorKind::BrokenPipe)?
                    .write_all(command.as_bytes());
                let status = child.wait()?;
                written?;
                return if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other("clipboard helper failed"))
                };
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    terminal_copy(out, command)
}

fn terminal_copy(out: &mut impl Write, command: &str) -> std::io::Result<()> {
    // OSC 52 writes to the user's terminal, including across SSH. It has no acknowledgement.
    let encoded = Base64::encode_string(command.as_bytes());
    write!(out, "\x1b]52;c;{encoded}\x07")?;
    out.flush()
}

fn backdrop(frame: &mut Vec<u8>, lines: &[String], w: u16, h: u16) -> Result<()> {
    for (i, line) in lines.iter().take(usize::from(h)).enumerate() {
        if line.is_empty() {
            continue;
        }
        // Cached lines contain our SGR styling. History controls are already escaped.
        let mut escape = false;
        let text: String = line
            .chars()
            .filter(|&c| {
                if c == '\x1b' {
                    escape = true;
                }
                if escape {
                    escape = c != 'm';
                    return false;
                }
                true
            })
            .collect();
        let y = u16::try_from(i)?;
        queue!(frame, MoveTo(0, y))?;
        write!(frame, "\x1b[2m{}\x1b[0m", clip(&text, w))?;
    }
    Ok(())
}

impl Screen {
    // Reserve one row for the prompt and fit every setting when possible.
    pub(super) fn settings_preview(
        &mut self,
        body: &[Row],
        focus: usize,
        hint: &str,
        prompt: &str,
        (w, h): (u16, u16),
    ) -> Result<()> {
        let height = usize::from(h.saturating_sub(1).max(1)).min(body.len() + 2);
        let width = Dialog::Settings.width(w);
        let mut lines = Vec::new();
        let footer = height >= 4;
        if height >= 3 {
            lines.push(pair(Dialog::Settings.title(), "Esc", width));
        }
        let count = height - lines.len() - usize::from(footer);
        let first = focus
            .saturating_sub(count / 2)
            .min(body.len().saturating_sub(count));
        for (i, row) in body.iter().enumerate().skip(first).take(count) {
            let active = i == focus;
            let text = match row {
                Row::Option(key, value) => pair(key, value, width.saturating_sub(2)),
                Row::Section(name) => (*name).to_owned(),
                _ => String::new(),
            };
            let marker = if active { "> " } else { "  " };
            let line = clip(&format!("{marker}{text}"), width + 1);
            lines.push(if let Some(g) = &self.glow {
                let line = format!(
                    "{line}{}",
                    " ".repeat(usize::from(width).saturating_sub(line.width()))
                );
                if active {
                    g.selected(&line)
                } else if matches!(row, Row::Section(_)) {
                    g.section(&line)
                } else {
                    g.band(&line, width + 1)
                }
            } else if active && self.styled {
                format!("\x1b[7m{line}\x1b[0m")
            } else {
                line
            });
        }
        if footer {
            lines.push(clip(hint, width + 1));
        }
        if let Some(g) = &self.glow {
            if height >= 3 {
                lines[0] = g.band(&lines[0], width + 1);
            }
            if footer && let Some(line) = lines.last_mut() {
                *line = g.band(line, width + 1);
            }
        }
        let mut frame = Vec::new();
        queue!(frame, Hide)?;
        if h < 2 {
            queue!(
                frame,
                crossterm::cursor::MoveToColumn(0),
                Clear(ClearType::CurrentLine)
            )?;
            frame.extend_from_slice(lines[0].as_bytes());
        } else {
            self.preview(&mut frame, &lines)?;
            queue!(
                frame,
                crossterm::cursor::MoveToColumn(0),
                Clear(ClearType::CurrentLine)
            )?;
            frame.extend_from_slice(prompt.as_bytes());
        }
        self.tty.write_all(&frame)?;
        self.tty.flush()?;
        Ok(())
    }

    pub(super) const fn dialog_reserve(&self, h: u16) -> u16 {
        if h >= 16 { self.reserved(h) } else { 0 }
    }

    fn dialog_spacing(&self, dialog: Dialog, h: u16, rows: usize) -> (u16, u16) {
        // Leave the prompt visible when the terminal has room for a live preview.
        let mut reserve = self.dialog_reserve(h);
        let mut margin = 1;
        if matches!(dialog, Dialog::Settings) && rows + 4 > usize::from(h.saturating_sub(reserve)) {
            // On a 24-row display trade blank lines for the last options.
            margin = 0;
            if self.panel_height > 0 {
                reserve = reserve.saturating_sub(1);
            }
        }
        (reserve, margin)
    }

    fn dialog_top(&self, h: u16, height: u16, reserve: u16) -> u16 {
        let available = h.saturating_sub(reserve);
        let lower = if self.ui.position == super::Position::Below {
            reserve
        } else {
            0
        };
        let mut y = ((h - height) / 2).clamp(lower, lower + available - height);
        // Keep the dialog footer clear of the table when the results are short.
        if let Some(header) = self.glow.as_ref().and_then(super::Glow::header_row)
            && self.ui.position == super::Position::Above
            && header > height
        {
            y = y.min(header - height - 1);
        }
        y
    }

    pub(super) fn dialog(
        &mut self,
        mut frame: Vec<u8>,
        dialog: Dialog,
        body: &[Row],
        focus: usize,
        hint: &str,
    ) -> Result<()> {
        let (w, h) = terminal::size()?;
        let width = dialog.width(w);
        let inner = width.saturating_sub(4);
        let (reserve, margin) = self.dialog_spacing(dialog, h, body.len());
        let available = h.saturating_sub(reserve);
        let overhead = 2 + 2 * margin;
        let count = usize::from(available.saturating_sub(overhead).max(1)).min(body.len());
        let first = match dialog {
            Dialog::Settings => focus
                .saturating_sub(count / 2)
                .min(body.len().saturating_sub(count)),
            Dialog::Details => (focus + 1).saturating_sub(count),
        };
        let height = (u16::try_from(count)? + overhead).min(available);
        let x = w.saturating_sub(width) / 2;
        let y = self.dialog_top(h, height, reserve);
        let glow = self.glow.as_ref();
        let styled = self.styled;
        queue!(frame, Hide)?;
        for i in 0..height {
            let mut active = false;
            let mut section = false;
            let mut command = false;
            let text = if i == 0 && height > 2 {
                section = true;
                pair(dialog.title(), "Esc", inner)
            } else if i == height - 1 && height > 1 {
                clip(hint, inner + 1)
            } else if (i == 1 || i == height.saturating_sub(2)) && height >= 5 && margin > 0 {
                String::new()
            } else {
                let index = first
                    + usize::from(if height >= 5 {
                        i - 1 - margin
                    } else {
                        i.saturating_sub(1)
                    });
                match body.get(index) {
                    Some(Row::Section(label)) => {
                        section = true;
                        (*label).to_owned()
                    }
                    Some(Row::Option(key, value)) => {
                        active = index == focus;
                        pair(key, value, inner)
                    }
                    Some(Row::Fact(key, value)) => pair(key, value, inner),
                    Some(Row::Text(text)) => text.clone(),
                    Some(Row::Command(text)) => {
                        command = true;
                        text.clone()
                    }
                    None => String::new(),
                }
            };
            let marker = match (glow.is_some(), active) {
                (false, true) => "|>",
                (false, false) => "| ",
                (true, true) => "> ",
                (true, false) => "  ",
            };
            let mut line = clip(&format!("{marker}{text}"), width + 1);
            line.push_str(&" ".repeat(usize::from(width).saturating_sub(line.width())));
            if glow.is_none() && line.ends_with(' ') {
                line.pop();
                line.push('|');
            }
            queue!(frame, MoveTo(x, y + i))?;
            if styled && active {
                if let Some(g) = glow {
                    frame.extend_from_slice(g.selected(&line).as_bytes());
                } else {
                    write!(frame, "\x1b[7m{line}\x1b[0m")?;
                }
            } else if let Some(g) = &glow {
                if command {
                    frame.extend_from_slice(g.code(&line).as_bytes());
                } else if section && i > 0 {
                    frame.extend_from_slice(g.section(&line).as_bytes());
                } else {
                    if section {
                        frame.extend_from_slice(b"\x1b[1m");
                    }
                    frame.extend_from_slice(g.band(&line, width + 1).as_bytes());
                }
            } else if styled && (section || command) {
                write!(frame, "\x1b[1m{line}\x1b[0m")?;
            } else {
                frame.extend_from_slice(line.as_bytes());
            }
        }
        self.tty.write_all(&frame)?;
        self.tty.flush()?;
        Ok(())
    }

    pub(super) fn details(
        &mut self,
        e: &EventRef<'_>,
        live: &super::LiveHistory<'_>,
    ) -> Result<()> {
        self.clear_image()?;

        let mut offset: usize = 0;
        let mut copy_failed = false;
        loop {
            let (w, h) = terminal::size()?;
            let body = details(e, Dialog::Details.width(w).saturating_sub(4).max(1));
            let reserve = if h >= 16 { self.reserved(h) } else { 0 };
            let count = usize::from(h.saturating_sub(reserve + 4).max(1)).min(body.len());
            offset = offset.min(body.len() - count);
            let mut frame = Vec::new();
            queue!(frame, Hide, MoveTo(0, 0), Clear(ClearType::All))?;
            if self.styled {
                backdrop(&mut frame, &self.lines, w, h)?;
            }
            self.dialog(
                frame,
                Dialog::Details,
                &body,
                offset + count - 1,
                if copy_failed {
                    "Copy failed    c Retry"
                } else if count < body.len() {
                    "c Copy command    Up / Down scroll"
                } else {
                    "c Copy command"
                },
            )?;
            while !event::poll(super::INTERVAL)? {
                if live.dialog_stale()? {
                    self.lines.clear();
                    return Ok(());
                }
            }
            let input = event::read()?;
            if live.dialog_stale()? {
                break;
            }
            let Event::Key(k) = input else {
                continue;
            };
            if k.kind == KeyEventKind::Release {
                continue;
            }
            copy_failed = false;
            match k.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('?' | 'q') => break,
                KeyCode::Char('c' | 'g') if k.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Char('c') if k.modifiers.is_empty() => {
                    if copy_command(&mut self.tty, e.command).is_ok() {
                        break;
                    }
                    copy_failed = true;
                }
                KeyCode::Up => offset = offset.saturating_sub(1),
                KeyCode::Down => offset += 1,
                KeyCode::PageUp => offset = offset.saturating_sub(count),
                KeyCode::PageDown => offset += count,
                _ => {}
            }
        }
        self.lines.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_copy_sends_original_text_only_to_stdin() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("clipboard");
        let mut tool = std::process::Command::new("tee");
        tool.arg(&file);
        let command = "printf '雪'\n\techo done";
        let mut terminal = Vec::new();
        copy_with(Some(tool), &mut terminal, command)?;
        assert_eq!(terminal, b"");
        assert_eq!(std::fs::read_to_string(file)?, command);
        Ok(())
    }

    #[test]
    fn copy_preserves_original_bytes_inside_one_clipboard_write() -> Result<()> {
        let command = "printf '雪'\n\t echo '\x1b]52;c;abc\x07'  \n";
        let mut bytes = Vec::new();
        terminal_copy(&mut bytes, command)?;
        let payload = std::str::from_utf8(&bytes)?
            .strip_prefix("\x1b]52;c;")
            .and_then(|s| s.strip_suffix('\x07'))
            .ok_or_else(|| anyhow::anyhow!("expected OSC 52 clipboard write"))?;
        assert_eq!(Base64::decode_vec(payload)?, command.as_bytes());
        Ok(())
    }
}

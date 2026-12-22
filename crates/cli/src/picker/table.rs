use super::{Position, Screen, clip, dim};
use crate::{
    config::{Age, Column},
    console,
};
use anyhow::Result;
use crossterm::{
    queue,
    terminal::{Clear, ClearType},
};
use recursh_core::{EventRef, display};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(PartialEq, Eq)]
pub enum Columns {
    Configured,
    Hidden,
}
impl Columns {
    pub const fn toggle(&mut self) {
        *self = match self {
            Self::Configured => Self::Hidden,
            Self::Hidden => Self::Configured,
        };
    }
}

struct Layout {
    columns: Vec<(Column, u16)>,
    command: u16,
    age: Age,
}

impl Layout {
    fn new(width: u16, columns: &[Column], age: Age) -> Self {
        let mut remaining = width.saturating_sub(4);
        let mut visible = Vec::new();
        // Reserve command space first. The hostname is always at the right edge.
        for (col, size) in [
            (Column::Host, 12),
            (
                Column::Age,
                match age {
                    Age::Iso => 17,
                    Age::Seconds => 12,
                    Age::Relative => 8,
                    Age::Auto => 10,
                },
            ),
            (Column::Exit, 5),
            (Column::Duration, 9),
            (Column::Shell, 7),
            (Column::Path, 18),
        ] {
            if columns.contains(&col) && remaining >= size + 2 + 28 {
                remaining -= size + 2;
                visible.push((col, size));
            }
        }
        visible.reverse();
        Self {
            columns: visible,
            age,
            command: remaining,
        }
    }

    fn heading(&self, title: &str) -> String {
        let width = usize::from(self.command) + 3;
        format!(
            "{:<width$}{}",
            shorten(title, self.command + 3),
            self.metadata(None)
        )
    }

    fn metadata(&self, event: Option<&EventRef<'_>>) -> String {
        let mut out = String::new();
        for &(col, width) in &self.columns {
            let value = match (col, event) {
                (Column::Host, None) => "Hostname".into(),
                (Column::Shell, None) => "Shell".into(),
                (Column::Path, None) => "Path".into(),
                (Column::Shell, Some(e)) => display(e.shell),
                (Column::Path, Some(e)) => path_tail(&display(e.logical), width),
                (Column::Age, None) if self.age == Age::Iso => "Started (UTC)".into(),
                (Column::Age, None) => "Age".into(),
                (Column::Exit, None) => "Exit".into(),
                (Column::Duration, None) => "Duration".into(),
                (Column::Host, Some(e)) => {
                    if e.hostname().is_empty() {
                        "unknown".into()
                    } else {
                        display(e.hostname())
                    }
                }
                (Column::Age, Some(e)) => console::age_as(e.start_us, self.age),
                (Column::Exit, Some(e)) if e.exit == -1 => "-".into(),
                (Column::Exit, Some(e)) => e.exit.to_string(),
                (Column::Duration, Some(e)) => e.duration_us.map_or_else(|| "-".into(), duration),
            };
            let cell = shorten(&value, width);
            out.push_str(&" ".repeat(2 + usize::from(width) - cell.width()));
            out.push_str(&cell);
        }
        out
    }
}

fn path_tail(path: &str, width: u16) -> String {
    if path.width() <= usize::from(width) {
        return path.to_owned();
    }
    let mut left = usize::from(width.saturating_sub(1));
    let mut start = path.len();
    for (index, g) in path.grapheme_indices(true).rev() {
        let Some(rest) = left.checked_sub(g.width()) else {
            break;
        };
        left = rest;
        start = index;
    }
    format!("…{}", &path[start..])
}
pub(super) fn duration(us: u64) -> String {
    let s = us / 1_000_000;
    match us {
        1..1000 => format!("{us}us"),
        0 | 1000..1_000_000 => format!("{}ms", us / 1000),
        1_000_000..60_000_000 => format!("{s}.{:02}s", us / 10000 % 100),
        60_000_000..3_600_000_000 => format!("{}m{:02}s", s / 60, s % 60),
        _ => format!("{}h{:02}m", s / 3600, s / 60 % 60),
    }
}
fn shorten(text: &str, width: u16) -> String {
    if width == 0 {
        return String::new();
    }
    if text.width() <= usize::from(width) {
        return text.to_owned();
    }
    format!("{}…", clip(text, width))
}

fn split(text: &str, width: u16, wrap: bool) -> (&str, Option<&str>) {
    if !wrap || width < 6 || text.width() <= usize::from(width) {
        return (text, None);
    }
    let head = clip(text, width + 1);
    let boundary = head
        .grapheme_indices(true)
        .rev()
        .find(|(_, g)| g.trim().is_empty())
        .map_or(
            head.len(),
            |(i, _)| if i >= head.len() / 2 { i } else { head.len() },
        );
    let tail = text[boundary..].trim_start();
    (&text[..boundary], (!tail.is_empty()).then_some(tail))
}

impl Screen {
    pub(super) fn compact_lines(
        &self,
        rows: &[EventRef<'_>],
        selected: usize,
        width: u16,
        available: u16,
    ) -> Vec<String> {
        if width < 5 {
            return vec![clip(rows.get(selected).map_or("", |e| e.command), width)];
        }
        if rows.is_empty() {
            return vec![clip("No matching commands", width)];
        }
        let count = usize::from(
            self.ui
                .compact_rows
                .map_or(5, std::num::NonZeroU16::get)
                .min(available),
        );
        let first = (selected + 1).saturating_sub(count);
        let layout = self.layout_for(width, self.ui.compact_fields());
        let mut lines: Vec<_> = rows
            .iter()
            .skip(first)
            .take(count)
            .enumerate()
            .map(|(i, e)| self.command_row(e, &layout, first + i == selected, false).0)
            .collect();
        if lines.len() < usize::from(available) {
            lines.insert(0, String::new());
        }
        if self.ui.position == Position::Above {
            lines.reverse();
        }
        lines
    }

    fn layout(&self, width: u16) -> Layout {
        self.layout_for(width, self.ui.fields())
    }

    fn layout_for(&self, width: u16, fields: &[Column]) -> Layout {
        Layout::new(
            width,
            if self.columns == Columns::Hidden {
                &[]
            } else {
                fields
            },
            self.ui.age,
        )
    }

    fn command_part(&self, part: &str, width: u16, selected: bool) -> (String, usize) {
        let mut text = shorten(part, width);
        let used = text.width();
        if self.styled {
            let clipped = text != part && width > 0;
            if clipped {
                text.pop();
            }
            text = self.matcher.highlight(text);
            if clipped {
                text.push_str(if selected {
                    "\x1b[22;2m…\x1b[22;1m"
                } else {
                    "\x1b[2m…\x1b[22m"
                });
            }
        }
        (text, used)
    }

    fn command_row(
        &self,
        e: &EventRef<'_>,
        layout: &Layout,
        selected: bool,
        wrap: bool,
    ) -> (String, Option<String>) {
        let failure = match (e.exit > 0, self.styled) {
            (false, _) => " ",
            (true, false) => "!",
            (true, true) => "\x1b[31m!\x1b[39m",
        };
        let pointer = if selected { "> " } else { "  " };
        let command = display(e.command);
        let (head, tail) = split(&command, layout.command, wrap);
        let (text, used) = self.command_part(head, layout.command, selected);
        let spaces = usize::from(layout.command).saturating_sub(used);
        let mut row = format!("{pointer}{text}");
        if !layout.columns.is_empty() {
            row.push_str(&" ".repeat(spaces));
            row.push_str(&layout.metadata(Some(e)));
        }
        let row = if selected {
            self.result_style(format!("{failure}{row}"), true)
        } else {
            format!("{failure}{}", self.result_style(row, false))
        };
        let continuation = tail.map(|part| {
            let (text, _) = self.command_part(part, layout.command - 2, selected);
            self.result_style(format!("     {text}"), selected)
        });
        (row, continuation)
    }

    fn result_style(&self, text: String, selected: bool) -> String {
        if !self.styled {
            text
        } else if selected {
            format!("\x1b[1m{text}\x1b[0m")
        } else if let Some(glow) = &self.glow {
            glow.muted(&text)
        } else {
            dim(text, true)
        }
    }

    #[cfg(test)]
    pub(super) fn preview_heading(&self, w: u16, title: &str) -> String {
        self.layout(w).heading(title)
    }

    #[cfg(test)]
    pub(super) fn result_row(&self, e: &EventRef<'_>, width: u16, selected: bool) -> String {
        self.command_row(e, &self.layout(width), selected, false).0
    }

    pub(super) fn table(
        &mut self,
        frame: &mut Vec<u8>,
        rows: &[EventRef<'_>],
        selected: usize,
        w: u16,
        h: u16,
        reserved: u16,
    ) -> Result<()> {
        let above = self.ui.position == Position::Above;

        let layout = if h >= reserved + 4 {
            self.layout(w)
        } else {
            Layout::new(w, &[], self.ui.age)
        };
        let header = !layout.columns.is_empty();
        let height = h - reserved - u16::from(header);
        if self.lines.len() != usize::from(h) {
            if let Some(glow) = &mut self.glow {
                glow.header(None, frame)?;
            }
            queue!(frame, Clear(ClearType::All))?;
            self.lines = vec![String::new(); usize::from(h)];
        }
        if self.completion.active() {
            if let Some(glow) = &mut self.glow {
                glow.header(None, frame)?;
            }
            let menu = self.suggestions(w, h - reserved);
            let blank = h - reserved - u16::try_from(menu.len())?;
            let start = if above { blank } else { reserved };
            for i in 0..blank {
                self.line(frame, if above { i } else { h - 1 - i }, String::new())?;
            }
            for (i, line) in menu.into_iter().enumerate() {
                self.line(frame, start + u16::try_from(i)?, line)?;
            }
            return Ok(());
        }
        let mut focus = rows.get(selected).map(|e| {
            self.command_row(e, &layout, true, height >= 2 && self.ui.wrap != Some(false))
        });
        let extra = focus.as_ref().is_some_and(|(_, tail)| tail.is_some());
        let count = height - u16::from(extra);
        let used = u16::try_from(rows.len().max(1).min(usize::from(count)))?;
        let blank = count - used;
        for i in 0..blank {
            self.line(frame, if above { i } else { h - 1 - i }, String::new())?;
        }
        let y = if above { blank } else { reserved };
        let heading = header.then(|| layout.heading("   Command"));
        if let Some(glow) = &mut self.glow {
            glow.header(heading.as_deref().map(|title| (y, title)), frame)?;
        }
        if let Some(heading) = heading {
            let title = if let Some(glow) = &self.glow {
                glow.band(&heading, w)
            } else {
                dim(heading, self.styled)
            };
            self.line(frame, y, title)?;
        }
        let first = (selected + 1).saturating_sub(usize::from(count));
        let mut offset = 0;
        for index in first..first + usize::from(used) {
            let (line, tail) = if index == selected {
                focus
                    .take()
                    .unwrap_or_else(|| (clip("No matching commands", w), None))
            } else {
                rows.get(index).map_or_else(
                    || (String::new(), None),
                    |e| self.command_row(e, &layout, false, false),
                )
            };
            // History order reverses above the prompt, command text never does.
            let pair = if above {
                [tail, Some(line)]
            } else {
                [Some(line), tail]
            };
            for text in pair.into_iter().flatten() {
                let y = if above {
                    h - reserved - 1 - offset
                } else {
                    reserved + u16::from(header) + offset
                };
                self.line(frame, y, text)?;
                offset += 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headers_share_cell_widths_and_prioritise_the_command() {
        let fields = [Column::Duration, Column::Exit, Column::Host, Column::Age];
        for width in 4..=160 {
            let layout = Layout::new(width, &fields, Age::Auto);
            let header = layout.heading("   Command");
            assert_eq!(header.width() + 1, usize::from(width));
            if header.contains("Hostname") {
                assert!(header.ends_with("Hostname"));
            }
        }
        assert_eq!(
            Layout::new(100, &[Column::Host, Column::Age], Age::Auto).command,
            70
        );
        assert_eq!(Layout::new(100, &[], Age::Auto).command, 96);
    }
    #[test]
    fn wraps_at_words_or_whole_graphemes() {
        assert_eq!(
            split("git status --short", 12, true),
            ("git status", Some("--short"))
        );
        assert_eq!(split("12345👩‍💻tail", 6, true), ("12345", Some("👩‍💻tail")));
        assert_eq!(split("git status", 6, false), ("git status", None));
    }
}

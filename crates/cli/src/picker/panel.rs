use super::{Position, Screen};
use anyhow::Result;
use crossterm::{cursor::MoveTo, queue};
use recursh_core::display;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

type Caret = (usize, usize);

impl Screen {
    pub(super) fn prompt_y(&self, h: u16) -> u16 {
        let above = self.ui.position == Position::Above;
        if self.panel_height == 0 {
            let footer = u16::from(h >= 5);
            return if above { h - 1 - footer } else { footer };
        }
        if above { h - 3 } else { self.panel_height - 3 }
    }

    pub(super) fn panel(
        &self,
        query: &str,
        input: &str,
        confirm: bool,
        w: u16,
        h: u16,
    ) -> (Vec<String>, Option<Caret>) {
        if !self.expanded || self.glow.is_none() || self.ui.panel == Some(false) || h < 9 || w < 32
        {
            return (Vec::new(), None);
        }
        if confirm || self.ui.prompt.is_some() {
            return (vec![input.to_owned()], None);
        }
        let (lines, caret) = wrap_at(
            query,
            self.editor.at,
            usize::from(w - 4),
            usize::from((h / 3).min(6)),
        );
        (lines, Some(caret))
    }

    pub(super) fn paint_panel(
        &mut self,
        frame: &mut Vec<u8>,
        lines: &[String],
        w: u16,
        h: u16,
    ) -> Result<()> {
        let Some((_, previous)) = lines.split_last() else {
            return Ok(());
        };
        let row = self.prompt_y(h);
        let top = row - u16::try_from(lines.len())?;
        for (i, line) in previous.iter().enumerate() {
            if let Some(glow) = &self.glow {
                self.line(
                    frame,
                    top + 1 + u16::try_from(i)?,
                    glow.prompt_line(line, w),
                )?;
            }
        }
        queue!(frame, MoveTo(0, row))?;
        Ok(())
    }
}

#[cfg(test)]
fn wrap(query: &str, width: usize, max_rows: usize) -> Vec<String> {
    wrap_at(query, query.len(), width, max_rows).0
}

// Cursor coordinates are display columns and rows back from the final visible line.
pub(super) fn wrap_at(
    query: &str,
    at: usize,
    width: usize,
    max_rows: usize,
) -> (Vec<String>, Caret) {
    let mut caret = None;
    let at = display(&query[..at]).len();
    let query = display(query);
    let mut lines = Vec::new();
    let mut line = String::from("› ");
    let mut used = 0;
    for (i, g) in query.grapheme_indices(true) {
        let size = g.width();
        if used + size > width {
            lines.push(line);
            line = String::from("  ");
            used = 0;
        }
        if i == at {
            caret = Some((used + 2, lines.len()));
        }
        line.push_str(g);
        used += size;
    }
    let (col, row) = caret.unwrap_or((used + 2, lines.len()));
    lines.push(line);
    let start = (row + 1).saturating_sub(max_rows);
    lines.truncate(start + max_rows);
    let back = lines.len() - row - 1;
    if start > 0 {
        lines.drain(..start);
        lines[0].replace_range(..2, "… ");
    }
    (lines, (col, back))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wrap_keeps_the_cursor_and_whole_graphemes() {
        assert_eq!(wrap("e\u{301}界a", 3, 2), ["› e\u{301}界", "  a"]);
        assert_eq!(wrap("abcdefghi", 3, 2), ["… def", "  ghi"]);
        assert_eq!(wrap_at("abc界defghi", 3, 3, 2).1, (2, 0));
        assert_eq!(wrap_at("abc界defghi", 1, 3, 2).1, (3, 1));
        assert_eq!(wrap("", 3, 2), ["› "]);
    }
}

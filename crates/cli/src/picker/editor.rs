use super::paste_query;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default)]
pub(super) struct Editor {
    pub at: usize,
    killed: String,
}

fn previous(text: &str) -> usize {
    text.grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i)
}

fn next(text: &str) -> usize {
    text.graphemes(true).next().map_or(0, str::len)
}

fn word_end(text: &str) -> usize {
    let word = text.trim_start();
    text.len() - word.trim_start_matches(|c: char| !c.is_whitespace()).len()
}

impl Editor {
    pub const fn at_end(text: &str) -> Self {
        Self {
            at: text.len(),
            killed: String::new(),
        }
    }
    pub fn move_cursor(&mut self, text: &str, key: KeyEvent) -> bool {
        let left = &text[..self.at];
        let right = &text[self.at..];
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        self.at = match key.code {
            KeyCode::Home => 0,
            KeyCode::End => text.len(),
            KeyCode::Char('a') if ctrl => 0,
            KeyCode::Char('e') if ctrl => text.len(),
            KeyCode::Left if ctrl || alt => super::word_start(left),
            KeyCode::Right if ctrl || alt => self.at + word_end(right),
            KeyCode::Char('b') if alt => super::word_start(left),
            KeyCode::Char('f') if alt => self.at + word_end(right),
            KeyCode::Left => previous(left),
            KeyCode::Char('b') if ctrl => previous(left),
            KeyCode::Right if !right.is_empty() => self.at + next(right),
            _ => return false,
        };
        self.snap(text);
        true
    }

    // Inserting or deleting at a boundary can join neighbouring graphemes.
    fn snap(&mut self, text: &str) {
        if self.at < text.len() {
            self.at = text
                .grapheme_indices(true)
                .find(|(i, _)| *i >= self.at)
                .map_or(text.len(), |(i, _)| i);
        }
    }

    pub fn paste(&mut self, text: &mut String, value: &str) {
        let mut chunk = String::new();
        paste_query(&mut chunk, value);
        self.insert(text, &chunk);
    }

    fn insert(&mut self, text: &mut String, chunk: &str) {
        let mut end = chunk.len().min(4096 - text.len());
        while !chunk.is_char_boundary(end) {
            end -= 1;
        }
        text.insert_str(self.at, &chunk[..end]);
        self.at += end;
        self.snap(text);
    }

    pub fn edit(&mut self, text: &mut String, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let at = self.at;
        let range = match key.code {
            KeyCode::Char('k') if ctrl => at..text.len(),
            KeyCode::Char('u') if ctrl => 0..at,
            KeyCode::Char('w') if ctrl => super::word_start(&text[..at])..at,
            KeyCode::Backspace if ctrl || alt => super::word_start(&text[..at])..at,
            KeyCode::Char('d') if alt => at..at + word_end(&text[at..]),
            KeyCode::Delete if ctrl || alt => at..at + word_end(&text[at..]),
            KeyCode::Delete => {
                text.replace_range(at..at + next(&text[at..]), "");
                self.snap(text);
                return true;
            }
            KeyCode::Char('y') if ctrl => {
                let killed = std::mem::take(&mut self.killed);
                self.insert(text, &killed);
                self.killed = killed;
                return true;
            }
            KeyCode::Backspace | KeyCode::Char('h') if ctrl || key.code == KeyCode::Backspace => {
                self.at = previous(&text[..at]);
                text.replace_range(self.at..at, "");
                self.snap(text);
                return true;
            }
            KeyCode::Char(c) if !ctrl => {
                self.insert(text, c.encode_utf8(&mut [0; 4]));
                return true;
            }
            _ => return false,
        };
        if !range.is_empty() {
            self.at = range.start;
            self.killed = text.drain(range).collect();
            self.snap(text);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_inside_a_unicode_query() {
        let mut text = String::from("git 👩‍💻界");
        let mut editor = Editor::at_end(&text);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        assert!(editor.move_cursor(&text, key(KeyCode::Left)));
        assert!(editor.edit(&mut text, key(KeyCode::Backspace)));
        assert_eq!(text, "git 界");
        editor.paste(&mut text, "sta");
        assert!(editor.edit(&mut text, key(KeyCode::Delete)));
        assert_eq!(text, "git sta");
        assert!(editor.move_cursor(&text, KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL)));
        assert_eq!(editor.at, 4);
        assert!(editor.edit(&mut text, ctrl('k')));
        assert_eq!(text, "git ");
        assert!(editor.edit(&mut text, ctrl('y')));
        assert_eq!(text, "git sta");
        assert!(editor.move_cursor(&text, ctrl('a')));
        assert!(editor.move_cursor(&text, KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT)));
        assert_eq!(editor.at, 3);
        assert!(editor.edit(&mut text, ctrl('u')));
        assert_eq!(text, " sta");
        assert!(editor.move_cursor(&text, ctrl('e')));
        assert!(!editor.move_cursor(&text, key(KeyCode::Right)));
    }
}

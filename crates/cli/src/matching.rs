use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, clap::ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ranking {
    #[default]
    Balanced,
    Recent,
    Frequency,
    Relevance,
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, clap::ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Literal,
    Smart,
    #[default]
    Fuzzy,
}

impl Mode {
    pub const fn next(self) -> Self {
        match self {
            Self::Smart => Self::Fuzzy,
            Self::Fuzzy => Self::Literal,
            Self::Literal => Self::Smart,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Smart => "smart",
            Self::Literal => "literal",
            Self::Fuzzy => "fuzzy",
        }
    }
}

#[derive(Default)]
pub struct Matcher {
    pub mode: Mode,
    text: String,
    words: Vec<String>,
    folded: bool,
}

impl Matcher {
    pub fn new(mode: Mode, text: &str) -> Self {
        Self {
            mode,
            folded: mode != Mode::Literal && !text.chars().any(char::is_uppercase),
            text: text.to_owned(),
            words: text.split_whitespace().map(str::to_owned).collect(),
        }
    }

    pub fn indexed(&self) -> bool {
        self.text.is_empty() || (!self.folded && self.mode != Mode::Fuzzy)
    }

    pub fn prefix(&self, cmd: &str) -> bool {
        cmd.starts_with(&self.text)
    }

    pub fn whole_words(&self, cmd: &str) -> bool {
        self.words.iter().all(|word| {
            cmd.split_whitespace().any(|token| {
                token == word
                    || (self.folded
                        && token
                            .chars()
                            .flat_map(char::to_lowercase)
                            .eq(word.chars().flat_map(char::to_lowercase)))
            })
        })
    }

    fn equal(&self, a: char, b: char) -> bool {
        a == b
            || self.folded
                && if a.is_ascii() && b.is_ascii() {
                    a.eq_ignore_ascii_case(&b)
                } else {
                    a.to_lowercase().eq(b.to_lowercase())
                }
    }

    fn contiguous(&self, cmd: &str, word: &str) -> Option<Range<usize>> {
        if !self.folded {
            return cmd.find(word).map(|i| i..i + word.len());
        }
        if cmd.is_ascii() && word.is_ascii() {
            return cmd
                .as_bytes()
                .windows(word.len())
                .position(|s| {
                    s[0].eq_ignore_ascii_case(&word.as_bytes()[0])
                        && s[1..].eq_ignore_ascii_case(&word.as_bytes()[1..])
                })
                .map(|i| i..i + word.len());
        }
        cmd.char_indices().find_map(|(start, _)| {
            let mut chars = cmd[start..].chars();
            word.chars()
                .all(|c| chars.next().is_some_and(|x| self.equal(c, x)))
                .then_some(start..cmd.len() - chars.as_str().len())
        })
    }

    fn subsequence(&self, cmd: &str, word: &str, mut hit: impl FnMut(Range<usize>)) -> bool {
        if cmd.is_ascii() && word.is_ascii() {
            let mut bytes = cmd.bytes().enumerate();
            for b in word.bytes() {
                let Some((i, _)) =
                    bytes.find(|&(_, x)| b == x || self.folded && b.eq_ignore_ascii_case(&x))
                else {
                    return false;
                };
                hit(i..i + 1);
            }
            return true;
        }
        let mut chars = cmd.char_indices();
        for c in word.chars() {
            let Some((i, x)) = chars.find(|&(_, x)| self.equal(c, x)) else {
                return false;
            };
            hit(i..i + x.len_utf8());
        }
        true
    }

    // Lower penalties rank first. Keep ties chronological, including commands
    // with different arguments after the same matching prefix.
    pub fn penalty(&self, cmd: &str) -> Option<(bool, usize, usize, usize, usize)> {
        if self.words.len() == 1 && cmd.starts_with(&self.text) {
            return Some((cmd != self.text, 0, 0, 0, 0));
        }
        let mut skipped = 0;
        let mut scattered = 0;
        let mut case = 0;
        let mut start = usize::MAX;
        let mut end = 0;
        let mut length = 0;
        for word in self.words.iter().map(String::as_str) {
            length += word.len();
            if let Some(span) = self.contiguous(cmd, word) {
                start = start.min(span.start);
                end = end.max(span.end);
                case += usize::from(&cmd[span] != word);
            } else {
                if self.mode != Mode::Fuzzy {
                    return None;
                }
                scattered += 1;
                let mut first = usize::MAX;
                let mut last = 0;
                let mut letters = word.chars();
                if !self.subsequence(cmd, word, |span| {
                    first = first.min(span.start);
                    last = span.end;
                    case += usize::from(cmd[span].chars().next() != letters.next());
                }) {
                    return None;
                }
                skipped += (last - first).saturating_sub(word.len());
                start = start.min(first);
                end = end.max(last);
            }
        }
        let gap = end.saturating_sub(start).saturating_sub(length);
        Some((cmd != self.text, scattered, gap + skipped, case, start))
    }

    #[cfg(test)]
    fn matches(&self, cmd: &str) -> bool {
        self.penalty(cmd).is_some()
    }

    pub fn highlight(&self, text: String) -> String {
        if self.text.is_empty() {
            return text;
        }
        let mut marked = vec![false; text.len()];
        for word in self.words.iter().map(String::as_str) {
            if let Some(span) = self.contiguous(&text, word) {
                marked[span].fill(true);
            } else if self.mode == Mode::Fuzzy && self.subsequence(&text, word, |_| {}) {
                self.subsequence(&text, word, |span| marked[span].fill(true));
            }
        }
        let mut out = String::new();
        let mut on = false;
        for (i, g) in text.grapheme_indices(true) {
            let active = marked[i..i + g.len()].contains(&true);
            if active != on {
                out.push_str(if active { "\x1b[4m" } else { "\x1b[24m" });
                on = active;
            }
            out.push_str(g);
        }
        if on {
            out.push_str("\x1b[24m");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranks_close_and_exact_case_first() {
        let m = Matcher::new(Mode::Fuzzy, "git sta");
        let order = [
            "git status",
            "Git Status",
            "git submodule status",
            "git s-t-a",
        ];
        let scores: Vec<_> = order.iter().filter_map(|c| m.penalty(c)).collect();
        assert_eq!(scores.len(), order.len());
        assert!(scores.windows(2).all(|pair| pair[0] < pair[1]));
    }
    #[test]
    fn fragments_and_case() {
        assert!(Matcher::new(Mode::Smart, "sta git").matches("Git Status"));
        assert!(!Matcher::new(Mode::Smart, "Sta git").matches("Git Status"));
        assert!(!Matcher::new(Mode::Literal, "git").matches("Git"));
        assert!(Matcher::new(Mode::Smart, "É").indexed());
        assert!(Matcher::new(Mode::Smart, "é").matches("É"));
        assert!(Matcher::new(Mode::Fuzzy, "gsts").matches("Git Status"));
        assert!(!Matcher::new(Mode::Fuzzy, "gsts").matches("git switch"));
        assert!(!Matcher::new(Mode::Fuzzy, "Gsts").matches("git status"));
    }
    #[test]
    fn highlight_graphemes_and_overlaps() {
        assert_eq!(
            Matcher::new(Mode::Smart, "ab bc").highlight("abc".into()),
            "\x1b[4mabc\x1b[24m"
        );
        assert_eq!(
            Matcher::new(Mode::Fuzzy, "ex").highlight("e\u{301} x".into()),
            "\x1b[4me\u{301}\x1b[24m \x1b[4mx\x1b[24m"
        );
    }
}

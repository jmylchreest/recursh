use super::{KeyCode, Screen, View, clip};
use recursh_core::{History, display};
use std::{collections::BTreeSet, path::Path};
use unicode_width::UnicodeWidthStr;

const FILTERS: [(&str, &str); 7] = [
    ("since:", "Age or date range"),
    ("duration:", "Run time in ms or with units"),
    ("exit:", "Exit code or range"),
    ("cwd:", "Exact working directory"),
    ("project:", "Project directory"),
    ("user:", "Username across hosts"),
    ("!", "Exclude a word"),
];
const VALUES: [(&str, &str); 13] = [
    ("since:1h", "Last hour"),
    ("since:1d", "Last day"),
    ("since:7d", "Last week"),
    ("since:30d", "Last 30 days"),
    ("since:1h..1d", "Between one hour and one day ago"),
    ("exit:0", "Successful commands"),
    ("exit:1", "Exit code 1"),
    ("exit:1..127", "Exit codes 1 to 127"),
    ("duration:>1s", "Longer than one second"),
    ("duration:>10s", "Longer than ten seconds"),
    ("duration:<1s", "Under one second"),
    ("duration:<100", "Under 100 milliseconds"),
    ("duration:100ms..1s", "100 milliseconds to one second"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Host,
    Scope(bool),
    Filter,
    Value,
}
struct Item {
    name: String,
    description: &'static str,
    kind: Kind,
}
#[derive(Default)]
pub struct Completion {
    hosts: Option<Vec<String>>,
    users: Option<Vec<String>>,
    dirs: Option<Vec<String>>,
    choices: Vec<Item>,
    selected: usize,
    start: usize,
    dismissed: Option<String>,
    previous: Option<String>,
}

fn recorded<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    values
        .filter(|s| !s.is_empty() && !s.contains(char::is_whitespace))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|s| display(s) == *s)
        .map(str::to_owned)
        .collect()
}

impl Completion {
    pub fn update(&mut self, query: &str, view: &View, history: &History) {
        let selection = self
            .previous
            .as_deref()
            .filter(|s| *s == query)
            .and_then(|_| self.choices.get(self.selected))
            .map(|item| (item.kind, item.name.clone()));
        self.previous = None;
        self.choices.clear();
        self.selected = 0;
        if view.filters.literal || self.dismissed.as_deref() == Some(query) {
            return;
        }
        self.dismissed = None;
        let token = query.rsplit(char::is_whitespace).next().unwrap_or_default();
        self.start = query.len() - token.len();
        if let Some(part) = token.strip_prefix('@') {
            self.host_items(query, part, view, history);
        } else if let Some(prefix) = token
            .strip_prefix("user:")
            .or_else(|| token.strip_prefix("$user:"))
        {
            let users = self.users.get_or_insert_with(|| {
                recorded(
                    history
                        .events()
                        .filter(|e| view.eligible(e))
                        .filter_map(|e| e.username()),
                )
            });
            for user in users.iter().filter(|name| name.starts_with(prefix)) {
                self.choices.push(Item {
                    name: format!("user:{user}"),
                    description: "Username",
                    kind: Kind::Value,
                });
            }
        } else if let Some(part) = token.strip_prefix('$') {
            for (name, description) in FILTERS {
                let key = if name == "!" { "exclude" } else { name };
                if key.starts_with(part) || part == name {
                    self.choices.push(Item {
                        name: name.into(),
                        description,
                        kind: Kind::Filter,
                    });
                }
            }
        } else if token.starts_with("cwd:") || token.starts_with("project:") {
            self.path_items(token, view, history);
        } else if token.contains(':') {
            for (name, description) in VALUES {
                if name.starts_with(token) {
                    self.choices.push(Item {
                        name: name.into(),
                        description,
                        kind: Kind::Value,
                    });
                }
            }
        }
        self.choices.retain(|s| self.start + s.name.len() < 4096);
        if let Some(i) = self.choices.iter().position(|s| s.name == token) {
            self.choices.swap(0, i);
        }
        if let Some((kind, name)) = selection {
            self.selected = self
                .choices
                .iter()
                .position(|item| item.kind == kind && item.name == name)
                .unwrap_or_default();
        }
        if self.active() {
            self.previous = Some(query.to_owned());
        }
    }

    pub fn clear_choices(&mut self) {
        self.choices.clear();
        self.selected = 0;
    }

    pub fn invalidate_history(&mut self) {
        self.hosts = None;
        self.users = None;
        self.dirs = None;
    }

    fn host_items(&mut self, query: &str, part: &str, view: &View, history: &History) {
        let prefix = part.to_lowercase();
        let hosts = self.hosts.get_or_insert_with(|| {
            recorded(
                history
                    .events()
                    .filter(|e| view.eligible(e))
                    .map(|e| e.hostname()),
            )
        });
        for host in hosts
            .iter()
            .filter(|s| s.to_lowercase().starts_with(&prefix))
        {
            let name = format!("@{host}");
            if !query[..self.start].split_whitespace().any(|s| s == name) {
                self.choices.push(Item {
                    name,
                    description: "Hostname",
                    kind: Kind::Host,
                });
            }
        }
        let host_count = self.choices.len();
        for (key, global, description) in [
            ("local", false, "Scope   This machine"),
            ("global", true, "Scope   All hosts and paired devices"),
        ] {
            if key.starts_with(&prefix) {
                self.choices.push(Item {
                    name: format!("@{key}"),
                    description,
                    kind: Kind::Scope(global),
                });
            }
        }
        if prefix.is_empty() {
            self.choices.rotate_left(host_count);
        }
    }

    fn path_items(&mut self, token: &str, view: &View, history: &History) {
        let dirs = self.dirs.get_or_insert_with(|| {
            recorded(
                history
                    .events()
                    .filter(|e| view.eligible(e))
                    .map(|e| e.logical),
            )
        });
        let project = token.starts_with("project:");
        let mut seen = BTreeSet::new();
        for path in dirs {
            let name = if project {
                let Some(base) = Path::new(path).file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !seen.insert(base) {
                    continue;
                }
                format!("project:{base}")
            } else {
                format!("cwd:{path}")
            };
            if name.starts_with(token) {
                self.choices.push(Item {
                    name,
                    description: if project { "Project" } else { "Directory" },
                    kind: Kind::Value,
                });
            }
        }
    }

    pub const fn active(&self) -> bool {
        !self.choices.is_empty()
    }

    pub fn handle(&mut self, code: KeyCode, query: &str) -> bool {
        if !self.active() {
            return false;
        }
        match code {
            KeyCode::Down => self.selected = (self.selected + 1) % self.choices.len(),
            KeyCode::Up => {
                self.selected = self
                    .selected
                    .checked_sub(1)
                    .unwrap_or(self.choices.len() - 1);
            }
            KeyCode::Esc => {
                self.choices.clear();
                self.dismissed = Some(query.into());
            }
            _ => return false,
        }
        true
    }

    // Scope switches are picker actions. A host named "local" remains searchable.
    pub fn accept(&self, query: &mut String) -> Option<bool> {
        let choice = self.choices.get(self.selected)?;
        query.truncate(self.start);
        if let Kind::Scope(shared) = choice.kind {
            return Some(shared);
        }
        query.push_str(&choice.name);
        if choice.kind != Kind::Filter {
            query.push(' ');
        }
        None
    }

    pub fn hint(&self, width: u16) -> Option<String> {
        let item = self.choices.get(self.selected)?;
        Some(clip(
            &format!(
                "Tab {}   Enter accept   Esc close   {}/{}",
                item.name,
                self.selected + 1,
                self.choices.len()
            ),
            width,
        ))
    }
}

impl Screen {
    pub(super) fn suggestions(&self, w: u16, room: u16) -> Vec<String> {
        let menu = &self.completion;
        let count = usize::from(room.min(7)).min(menu.choices.len());
        let first = (menu.selected + 1).saturating_sub(count);
        let mut lines = Vec::new();
        for (i, item) in menu.choices.iter().enumerate().skip(first).take(count) {
            let active = i == menu.selected;
            let marker = if active {
                "> "
            } else if i == first && first > 0 {
                "^ "
            } else if i + 1 == first + count && i + 1 < menu.choices.len() {
                "v "
            } else {
                "  "
            };
            let mut text = format!("{marker}{}", item.name);
            let pad = 24usize.saturating_sub(text.width()).max(2);
            if text.width() + pad + 6 < usize::from(w) {
                text.push_str(&" ".repeat(pad));
                text.push_str(item.description);
            }
            let mut line = clip(&text, w);
            if active && self.styled {
                line.push_str(
                    &" ".repeat(usize::from(w.saturating_sub(1)).saturating_sub(line.width())),
                );
                line = self
                    .glow
                    .as_ref()
                    .map_or_else(|| format!("\x1b[7m{line}\x1b[0m"), |g| g.selected(&line));
            }
            lines.push(line);
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completes_only_the_current_unescaped_token() {
        let mut state = Completion {
            hosts: Some(vec!["atlas".into(), "amber".into(), "cedar".into()]),
            ..Completion::default()
        };
        let view = View::default();
        let history = History::default();
        for query in [
            "x@atlas",
            r"\@a",
            "@a ",
            "$PATH",
            "echo $HOME",
            "x$du",
            r"\$",
        ] {
            state.update(query, &view, &history);
            assert!(!state.active());
        }
        let mut query = "git @cedar @A".to_string();
        state.update(&query, &view, &history);
        assert_eq!(state.choices.len(), 2);
        assert!(state.handle(KeyCode::Down, &query));
        assert_eq!(state.accept(&mut query), None);
        assert_eq!(query, "git @cedar @amber ");
        query.push_str("$du");
        state.update(&query, &view, &history);
        assert_eq!(state.accept(&mut query), None);
        assert_eq!(query, "git @cedar @amber duration:");
        state.update(&query, &view, &history);
        assert!(state.handle(KeyCode::Esc, &query));
        state.update(&query, &view, &history);
        assert!(!state.active());
    }
    #[test]
    fn scope_actions_and_hosts_are_distinct() {
        let mut state = Completion {
            hosts: Some(vec!["local".into()]),
            ..Completion::default()
        };
        let mut query = "git @local".to_owned();
        state.update(&query, &View::default(), &History::default());
        assert_eq!(state.accept(&mut query.clone()), None);
        assert!(state.handle(KeyCode::Down, &query));
        state.update(&query, &View::default(), &History::default());
        assert_eq!(state.accept(&mut query), Some(false));
        assert_eq!(query, "git ");
    }
}

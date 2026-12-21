use super::{Input, Screen, clip, wait};
use anyhow::Result;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{KeyCode, KeyModifiers},
    queue,
    terminal::{self, Clear, ClearType},
};
use recursh_store::LiveHistory;
use std::{collections::BTreeSet, io::Write, time::Instant};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Global,
    Local,
    Host(String),
}

impl Choice {
    pub fn label(&self) -> String {
        match self {
            Self::Global => "global".into(),
            Self::Local => "local".into(),
            Self::Host(host) => format!("@{}", recursh_core::display(host)),
        }
    }

    fn matches(&self, query: &str) -> bool {
        match self {
            Self::Host(host) => host
                .to_lowercase()
                .contains(query.strip_prefix('@').unwrap_or(query)),
            _ => self.label().starts_with(query),
        }
    }
}

fn choices<'a>(hosts: impl Iterator<Item = &'a str>) -> Vec<Choice> {
    let unique = hosts.filter(|s| !s.is_empty()).collect::<BTreeSet<_>>();
    [Choice::Global, Choice::Local]
        .into_iter()
        .chain(unique.into_iter().map(|s| Choice::Host(s.to_owned())))
        .collect()
}

pub(super) fn initial_hosts(view: &mut super::View) -> Result<Vec<String>> {
    let fixed = view.host.clone();
    if fixed.is_empty() {
        view.host = crate::config::Config::load()?.search.hosts;
    }
    Ok(fixed)
}

impl Screen {
    pub(super) fn change_scope(
        &mut self,
        live: &mut LiveHistory<'_>,
        view: &mut super::View,
        fixed_host: &[String],
        deadline: &mut Instant,
        exchange: impl Fn() -> Result<Option<std::path::PathBuf>>,
    ) -> Result<bool> {
        let current = match view.host.first() {
            Some(host) => Choice::Host(host.clone()),
            None if view.scope.shared => Choice::Global,
            None => Choice::Local,
        };
        let mut marked: BTreeSet<_> = view.host.iter().cloned().collect();
        let choice =
            self.choose_scope(live, (&current, &*view), fixed_host, deadline, &mut marked)?;
        let Some(choice) = choice else {
            return Ok(false);
        };
        match choice {
            Choice::Host(host) => {
                view.host = if marked.contains(&host) {
                    marked.into_iter().collect()
                } else {
                    vec![host]
                }
            }
            Choice::Global | Choice::Local => {
                let global = choice == Choice::Global;
                self.set_scope(live, view, fixed_host, global, exchange)?;
            }
        }
        Ok(true)
    }

    pub(super) fn set_scope(
        &mut self,
        live: &mut LiveHistory<'_>,
        view: &mut super::View,
        fixed_host: &[String],
        global: bool,
        exchange: impl Fn() -> Result<Option<std::path::PathBuf>>,
    ) -> Result<()> {
        if global != view.scope.shared {
            let dir = if global { exchange()? } else { None };
            self.working("Loading history", || live.set_scope(dir))?;
            self.narrow = crate::filter::Narrow::default();
            view.scope.shared = global;
        }
        view.host = fixed_host.to_vec();
        self.completion = super::complete::Completion::default();
        Ok(())
    }

    fn choose_scope(
        &mut self,
        live: &mut LiveHistory<'_>,
        current: (&Choice, &super::View),
        fixed_host: &[String],
        deadline: &mut Instant,
        marked: &mut BTreeSet<String>,
    ) -> Result<Option<Choice>> {
        self.clear_image()?;
        let expanded = self.expanded;
        if !expanded {
            self.toggle()?;
        }
        // The prompt animation must not repaint over the selector while polling.
        let glow = self.glow.take();
        self.relative = None;
        let mut filter = String::new();
        let mut focus = Some(current.0.clone());
        let mut edited = false;
        let choice = 'refresh: loop {
            // Include hosts beyond the result limit and before command deduplication.
            let options = choices(
                live.history()
                    .events()
                    .map(|e| e.hostname())
                    .filter(|host| current.1.local_host().is_none_or(|local| local == *host))
                    .filter(|host| fixed_host.is_empty() || fixed_host.iter().any(|h| h == *host)),
            );
            let mut selected = 0;
            loop {
                let needle = filter.to_lowercase();
                let matches: Vec<_> = options
                    .iter()
                    .filter(|item| item.matches(&needle))
                    .collect();
                if let Some(item) = focus.take() {
                    selected = matches
                        .iter()
                        .position(|candidate| **candidate == item)
                        .unwrap_or(0);
                }
                selected = selected.min(matches.len().saturating_sub(1));
                self.scope_list(&matches, selected, current.0, &filter, marked)?;
                let key = match wait(self, live, deadline)? {
                    Input::Resize | Input::Clock => continue,
                    Input::Paste(text) => {
                        super::paste_query(&mut filter, &text);
                        selected = 0;
                        continue;
                    }
                    Input::Refresh => {
                        focus = matches.get(selected).copied().cloned();
                        self.refresh_history(live)?;
                        continue 'refresh;
                    }
                    Input::Key(key) => key,
                };
                match (key.code, key.modifiers.contains(KeyModifiers::CONTROL)) {
                    (KeyCode::Esc, _) | (KeyCode::Char('c' | 'g'), true) => break 'refresh None,
                    (KeyCode::Char(' '), false) => {
                        if let Some(Choice::Host(host)) = matches.get(selected) {
                            if !marked.remove(host) {
                                marked.insert(host.clone());
                            }
                            edited = true;
                        }
                    }
                    (KeyCode::Enter, _)
                        if edited && matches!(matches.get(selected), Some(Choice::Host(_))) =>
                    {
                        break 'refresh Some(marked.first().map_or_else(
                            || {
                                if current.1.scope.shared {
                                    Choice::Global
                                } else {
                                    Choice::Local
                                }
                            },
                            |host| Choice::Host(host.clone()),
                        ));
                    }
                    (KeyCode::Enter, _) if !matches.is_empty() => {
                        break 'refresh Some(matches[selected].clone());
                    }
                    (KeyCode::Up, _) | (KeyCode::Char('p'), true) => {
                        selected = selected.saturating_sub(1);
                    }
                    (KeyCode::Down, _) | (KeyCode::Char('n'), true) => selected += 1,
                    (KeyCode::Tab, _) | (KeyCode::Char('o'), true) => {
                        selected = (selected + 1) % matches.len().max(1);
                    }
                    _ if super::edit_query(&mut filter, key) => selected = 0,
                    _ => {}
                }
            }
        };
        self.glow = glow;
        self.lines.clear();
        if !expanded {
            self.toggle()?;
        }
        Ok(choice)
    }

    fn scope_list(
        &mut self,
        items: &[&Choice],
        selected: usize,
        current: &Choice,
        filter: &str,
        marked: &BTreeSet<String>,
    ) -> Result<()> {
        let (w, h) = terminal::size()?;
        let mut frame = Vec::new();
        queue!(frame, Hide, Clear(ClearType::All), MoveTo(0, 0))?;
        let input = clip(&format!("Scope > {filter}"), w);
        write!(frame, "{input}")?;
        let height = h.saturating_sub(if h >= 4 { 2 } else { 1 });
        let first = (selected + 1).saturating_sub(usize::from(height));
        for y in 0..height {
            let i = first + usize::from(y);
            queue!(frame, MoveTo(0, y + 1))?;
            let Some(item) = items.get(i) else {
                if i == 0 {
                    write!(frame, "{}", clip("No matching scopes", w))?;
                }
                break;
            };
            let mark = if i == selected { "> " } else { "  " };
            let kind = match item {
                Choice::Host(host) if marked.contains(host) => "[x] Host",
                Choice::Host(_) => "[ ] Host",
                _ if *item == current => "Current",
                _ => "Scope",
            };
            let label = if w >= 24 {
                format!("{mark}{kind:<10}{}", item.label())
            } else {
                format!("{mark}{}", item.label())
            };
            write!(frame, "{}", clip(&label, w))?;
        }
        if h >= 4 {
            queue!(frame, MoveTo(0, h - 1))?;
            write!(
                frame,
                "{}",
                clip("Space mark hosts  Enter apply  ↑↓ move  Esc back", w)
            )?;
        }
        let cursor = u16::try_from(input.width())?;
        queue!(frame, MoveTo(cursor, 0), Show)?;
        self.tty.write_all(&frame)?;
        self.tty.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_unique_sorted_and_separate_from_scope_names() {
        let choices = choices(["z", "local", "z", "Desk", ""].into_iter());
        let labels: Vec<_> = choices.iter().map(Choice::label).collect();
        assert_eq!(labels, ["global", "local", "@Desk", "@local", "@z"]);
        assert!(choices[2].matches("esk"));
        assert!(choices[2].matches("@de"));
        assert!(!choices[1].matches("@local"));
        assert!(choices[3].matches("@local"));
    }
}

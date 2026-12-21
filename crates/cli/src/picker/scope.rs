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

impl Screen {
    pub(super) fn change_scope(
        &mut self,
        live: &mut LiveHistory<'_>,
        view: &mut super::View,
        fixed_host: Option<&str>,
        deadline: &mut Instant,
        exchange: impl Fn() -> Result<Option<std::path::PathBuf>>,
    ) -> Result<bool> {
        let current = match &view.host {
            Some(host) => Choice::Host(host.clone()),
            None if view.scope.shared => Choice::Global,
            None => Choice::Local,
        };
        let choice = self.choose_scope(live, &current, fixed_host, deadline)?;
        let Some(choice) = choice else {
            return Ok(false);
        };
        match choice {
            Choice::Host(host) => view.host = Some(host),
            Choice::Global | Choice::Local => {
                let global = choice == Choice::Global;
                if global != view.scope.shared {
                    live.set_scope(if global { exchange()? } else { None })?;
                    view.scope.shared = global;
                }
                view.host = fixed_host.map(str::to_owned);
            }
        }
        Ok(true)
    }

    fn choose_scope(
        &mut self,
        live: &mut LiveHistory<'_>,
        current: &Choice,
        fixed_host: Option<&str>,
        deadline: &mut Instant,
    ) -> Result<Option<Choice>> {
        let expanded = self.expanded;
        if !expanded {
            self.toggle()?;
        }
        // The prompt animation must not repaint over the selector while polling.
        let glow = self.glow.take();
        let mut filter = String::new();
        let mut focus = Some(current.clone());
        let choice = 'refresh: loop {
            // Include hosts beyond the result limit and before command deduplication.
            let options = choices(
                live.history()
                    .events()
                    .map(|e| e.host)
                    .filter(|host| fixed_host.is_none_or(|h| h == *host)),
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
                self.scope_list(&matches, selected, current, &filter)?;
                let key = match wait(self, live, deadline)? {
                    Input::Resize => continue,
                    Input::Refresh => {
                        focus = matches.get(selected).copied().cloned();
                        live.refresh()?;
                        continue 'refresh;
                    }
                    Input::Key(key) => key,
                };
                match (key.code, key.modifiers.contains(KeyModifiers::CONTROL)) {
                    (KeyCode::Esc, _) | (KeyCode::Char('c' | 'g'), true) => break 'refresh None,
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
                    (KeyCode::Backspace, _) => {
                        filter.pop();
                        selected = 0;
                    }
                    (KeyCode::Char('u'), true) => {
                        filter.clear();
                        selected = 0;
                    }
                    (KeyCode::Char(c), false) if filter.len() < 4096 => {
                        filter.push(c);
                        selected = 0;
                    }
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
            let hint = if *item == current { "  (current)" } else { "" };
            write!(
                frame,
                "{}",
                clip(&format!("{mark}{}{hint}", item.label()), w)
            )?;
        }
        if h >= 4 {
            queue!(frame, MoveTo(0, h - 1))?;
            write!(
                frame,
                "{}",
                clip("Type a hostname  ↑↓ select  Enter apply  Esc back", w)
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

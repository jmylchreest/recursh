use super::*;
use recursh_core::Event;
use recursh_store::{Store, identifier};

#[test]
#[ignore = "interactive picker via ./dev picker"]
fn preview_picker() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::new(tmp.path().join("state"))?;
    let (id, key) = store.reserve()?;
    store.finish(&id, Some(&key))?;
    let now = i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000)?;
    for (i, command) in [
        "git status",
        "git diff --stat",
        "cargo test --workspace",
        "git stash list",
        "cargo clippy --workspace --all-targets --all-features -- -D warnings",
        "git log --oneline --graph --decorate -20",
        "rg -n 'search' crates/cli/src",
        "git switch main",
        "cargo run --release -- search --interactive 'git status'",
        "git submodule status",
        "cargo fmt --all -- --check",
        "git status --short",
        "cargo build --release --locked",
        "git stash show --patch",
        "cargo test --workspace",
        "git branch -vv",
        "git show HEAD:README.md",
        "git status",
    ]
    .iter()
    .enumerate()
    {
        store.append(
            &id,
            &key,
            &Event {
                writer: id.writer().into(),
                id: identifier()?,
                command: (*command).into(),
                shell: "zsh".into(),
                session: "preview".into(),
                host: ["atlas", "luna", "cedar"][i % 3].into(),
                logical: "~/src/recursh".into(),
                physical: None,
                user: Some(if i % 4 == 1 { "sam" } else { "alex" }.into()),
                executable: "zsh".into(),
                version: "5.9".into(),
                start_us: now - (i64::try_from(i)? + 1) * 65_000_000,
                duration_us: Some(40_000 + u64::try_from(i)? * 135_000),
                exit: i32::from(i == 4),
            },
        )?;
    }
    let mut live = LiveHistory::new(&store, &id, &key, None)?;
    let mut view = View {
        limit: 10000,
        picker_host: Some("atlas".into()),
        ..View::default()
    };
    view.scope.shared = true;
    pick(&mut live, view, String::new(), false, false, || Ok(None))?;
    Ok(())
}

use crate::config::Motion;
use recursh_core::EventRef;

pub struct Gallery {
    effects: Vec<(&'static str, Glow)>,
    last: String,
}

impl Gallery {
    pub fn new() -> Option<Self> {
        std::env::var_os("RECURSH_PICKER_STACK")?;
        let mut effects = Vec::new();
        for (label, motion) in [
            ("Off", Motion::Off),
            ("Subtle", Motion::Subtle),
            ("Ambient", Motion::Ambient),
            ("Fine", Motion::Fine),
        ] {
            let ui = Ui {
                motion,
                ..Ui::default()
            };
            if let Some(glow) = Glow::new(&ui) {
                effects.push((label, glow));
            }
        }
        Some(Self {
            effects,
            last: String::new(),
        })
    }

    pub fn clear(&self, out: &mut impl Write) -> io::Result<()> {
        for (_, glow) in &self.effects {
            glow.clear_image(out)?;
        }
        Ok(())
    }
    fn compact_examples(
        frame: &mut Vec<u8>,
        screen: &Screen,
        hit: Option<&EventRef<'_>>,
        view: &View,
        query: &str,
        w: u16,
        lines: &[String],
    ) -> Result<String> {
        let (input, x) = prompt_at(
            &screen.ui,
            hit.map_or("", |e| e.host),
            &screen.scope_prompt(view),
            query,
            screen.editor.at,
            w.saturating_sub(1),
        );
        let col = u16::try_from(input.width())?;
        let (inline, _) = result(
            hit,
            w.saturating_sub(col + 2),
            &screen.ui,
            false,
            &screen.matcher,
        );
        let compact = lines.join("\r\n");
        let tail = display(&query[screen.editor.at..]);
        let under = tail.graphemes(true).next().unwrap_or(" ");
        let caret = if screen.styled {
            format!("\x1b[7m{under}\x1b[0m")
        } else {
            "|".into()
        };
        write!(
            frame,
            "Inline   plain\r\n{input}  {inline}\r\nCompact   terminal\r\n{compact}\r\n{input}"
        )?;
        let x = u16::try_from(x)?;
        for y in [1, 3 + u16::try_from(lines.len())?] {
            queue!(frame, MoveTo(x, y))?;
            frame.extend_from_slice(caret.as_bytes());
        }
        Ok(caret)
    }

    pub fn show(
        &mut self,
        screen: &mut Screen,
        rows: &[EventRef<'_>],
        selected: usize,
        query: &str,
        view: &View,
        all: bool,
    ) -> Result<()> {
        let (w, h) = terminal::size()?;
        self.clear(&mut screen.tty)?;
        let mut frame = Vec::new();
        queue!(frame, Hide, MoveTo(0, 0), Clear(ClearType::All))?;
        if w < 28 || h < 7 {
            frame.extend_from_slice(clip("Resize or press F3", w).as_bytes());
            screen.tty.write_all(&frame)?;
            return Ok(());
        }
        let hit = rows.get(selected);
        let lines = screen.compact_lines(rows, selected, w, h.saturating_sub(26).max(1));
        let base = 4 + u16::try_from(lines.len())?;
        let caret = Self::compact_examples(&mut frame, screen, hit, view, query, w, &lines)?;
        let count = u16::try_from(self.effects.len())?.max(1);
        // Give Fine the last two spare rows in short terminals.
        let small = (16..22).contains(&h) && count == 4;
        let slot = if small {
            2
        } else {
            ((h - base - 1) / count).min(7)
        };
        let bonus = if small { 2 } else { 0 };
        let footer = format!(
            "Match  {}    Results  {}    F2 Setup",
            screen.matcher.mode.label(),
            if all { "all" } else { "distinct" }
        );
        queue!(
            frame,
            MoveTo(0, (base + slot * count + bonus).min(h - 1).max(base + 1))
        )?;
        frame.extend_from_slice(
            dim(
                screen
                    .completion
                    .hint(w)
                    .unwrap_or_else(|| clip(&footer, w)),
                screen.styled,
            )
            .as_bytes(),
        );
        if self.effects.is_empty() || slot < 2 {
            queue!(frame, MoveTo(0, base))?;
            let note = if self.effects.is_empty() {
                "Aurora needs true colour and NO_COLOR unset"
            } else {
                "Resize to 14 lines for Aurora"
            };
            frame.extend_from_slice(clip(note, w).as_bytes());
            screen.tty.write_all(&frame)?;
            return Ok(());
        }
        let extra = u16::from(slot >= 6);
        let pad = slot >= 4;
        let gap = u16::from(slot >= 5);
        let available = slot - 1 - 2 * u16::from(pad) - gap - extra;
        let (lines, (col, back)) = panel::wrap_at(
            query,
            screen.editor.at,
            usize::from(w - 4),
            usize::from(available.min(6)),
        );
        let Some((active, previous)) = lines.split_last() else {
            return Ok(());
        };
        let mut cursors = Vec::new();
        for (i, (name, glow)) in self.effects.iter_mut().enumerate() {
            let pad = pad || (small && i >= 3);
            let top = base + u16::try_from(i)? * slot;
            let first = top + 1 + gap + u16::from(pad) + extra;
            let row = first + u16::try_from(previous.len())?;
            let label = if *name == "Fine" {
                if pad && glow.uses_pixels() {
                    "Fine RGB"
                } else {
                    "Fine 2x2"
                }
            } else {
                *name
            };
            Self::heading(&mut frame, screen, hit, label, top, w, extra == 1)?;
            if self.last != query {
                glow.trigger(Pulse::Edit);
            }
            for (offset, line) in previous.iter().enumerate() {
                let y = first + u16::try_from(offset)?;
                queue!(frame, MoveTo(0, y))?;
                frame.extend_from_slice(glow.prompt_line(line, w).as_bytes());
            }
            glow.set_padding(pad.then_some([first - 1, row + 1]));
            glow.reset(active, w, Some(row), hit.is_none(), view.scope.shared);
            cursors.push((u16::try_from(col)?, row - u16::try_from(back)?));
        }
        query.clone_into(&mut self.last);
        self.animate(frame, screen, &cursors, &caret)
    }

    fn heading(
        frame: &mut Vec<u8>,
        screen: &Screen,
        hit: Option<&EventRef<'_>>,
        name: &str,
        top: u16,
        w: u16,
        separate: bool,
    ) -> Result<()> {
        let title = format!("Expanded    Aurora / {name:<8}");
        queue!(frame, MoveTo(0, top))?;
        let heading = if separate {
            screen.preview_heading(w, &title)
        } else {
            clip(&title, w)
        };
        frame.extend_from_slice(dim(heading, screen.styled).as_bytes());
        if separate {
            queue!(frame, MoveTo(0, top + 1))?;
            frame.extend_from_slice(
                hit.map_or_else(
                    || "No matching commands".to_owned(),
                    |e| screen.result_row(e, w, true),
                )
                .as_bytes(),
            );
        } else if w > 46 {
            queue!(frame, MoveTo(32, top))?;
            frame.extend_from_slice(
                clip(hit.map_or("No matches", |e| e.command), w - 32).as_bytes(),
            );
        }
        Ok(())
    }

    fn animate(
        &mut self,
        mut frame: Vec<u8>,
        screen: &mut Screen,
        cursors: &[(u16, u16)],
        caret: &str,
    ) -> Result<()> {
        loop {
            let now = Instant::now();
            for ((_, glow), &(x, y)) in self.effects.iter_mut().zip(cursors) {
                let before = frame.len();
                glow.paint(&mut frame, now)?;
                if frame.len() != before {
                    queue!(frame, MoveTo(x, y))?;
                    frame.extend_from_slice(caret.as_bytes());
                }
            }
            screen.tty.write_all(&frame)?;
            screen.tty.flush()?;
            frame.clear();
            let next = self.effects.iter().filter_map(|(_, g)| g.deadline()).min();
            let Some(next) = next else { break };
            if event::poll(next.saturating_duration_since(Instant::now()))? {
                break;
            }
        }
        Ok(())
    }
}

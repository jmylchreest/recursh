//! Both inputs share one UTC calendar, statistics pass and presentation.
#![allow(
    clippy::many_single_char_names,
    reason = "conventional x/y coordinates and RGB channels"
)]
mod data;
mod scene;
pub use scene::aurora;
mod stats;
use stats::Stats;
use time::OffsetDateTime;

use anyhow::Result;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode, KeyModifiers},
    execute, queue,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use scene::Rgb;
use std::{
    io::{self, IsTerminal, Write},
    time::{Duration, Instant},
};

#[derive(clap::Args)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "mutually exclusive clap output switches"
)]
pub struct Options {
    /// Use fictional records without opening history.
    #[arg(long,conflicts_with_all=["local","shared"])]
    pub demo: bool,
    #[command(flatten)]
    pub scope: crate::Scope,
    /// UTC calendar year (defaults to this year).
    #[arg(long, conflicts_with = "demo",value_parser=clap::value_parser!(i32).range(1..=9999))]
    year: Option<i32>,
    /// Write plaintext Atuin-style NDJSON including commands and paths.
    #[arg(long, conflicts_with = "html")]
    export: bool,
    /// Write a standalone animated browser preview to stdout.
    #[arg(long)]
    html: bool,
    /// Print a static summary.
    #[arg(long,conflicts_with_all=["export","html"])]
    plain: bool,
}
struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            crossterm::style::ResetColor,
            Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}
const COLORS: [&str; 3] = ["108;237;210", "250;247;228", "180;204;227"];
struct Recap {
    title: String,
    landscape: scene::Landscape,
    cards: [[String; 3]; 4],
}

fn draw(recap: &Recap, tick: u16, previous: &mut Vec<Rgb>, paused: bool) -> Result<()> {
    let (cols, rows) = terminal::size()?;
    let w = cols.min(160);
    let h = rows.min(54);
    let mut out = Vec::new();
    if w < 45 || h < 15 {
        previous.clear();
        execute!(
            io::stdout(),
            terminal::Clear(terminal::ClearType::All),
            MoveTo(0, 0),
            crossterm::style::Print("Resize to 45 x 15 or press q")
        )?;
        return Ok(());
    }
    let pixels = scene::paint(
        &recap.landscape,
        usize::from(w),
        usize::from(h),
        f32::from(tick) / 15.,
    );
    let x = (cols - w) / 2;
    let y = (rows - h) / 2;
    let col = if w < 70 { 2 } else { 5 };
    if previous.len() != pixels.len() || tick.is_multiple_of(60) {
        previous.clear();
        queue!(out, terminal::Clear(terminal::ClearType::All))?;
    }
    for j in 0..h {
        let mut next = None;
        for i in 0..w {
            let a = usize::from(2 * j * w + i);
            let b = a + usize::from(w);
            if previous.get(a) == Some(&pixels[a]) && previous.get(b) == Some(&pixels[b]) {
                continue;
            }
            if next != Some(i) {
                queue!(out, MoveTo(x + i, y + j))?;
            }
            let [r, g, blue] = pixels[a];
            let [u, v, z] = pixels[b];
            write!(out, "\x1b[38;2;{r};{g};{blue};48;2;{u};{v};{z}m▀")?;
            next = Some(i + 1);
        }
    }
    *previous = pixels;
    queue!(out, MoveTo(x + col, y + 1))?;
    write!(
        out,
        "\x1b[0;48;2;5;11;26;38;2;147;175;204mRECURSH    {}",
        recap.title
    )?;
    for (index, (caption, color)) in recap.cards[usize::from(tick / 60)]
        .iter()
        .zip(COLORS)
        .enumerate()
    {
        let caption = crate::picker::clip(caption, w - col);
        let pos = u16::try_from(index)?;
        queue!(out, MoveTo(x + col, y + 3 + pos * 2))?;
        write!(
            out,
            "\x1b[{};38;2;{color}m{caption}",
            if index == 1 { 1 } else { 22 }
        )?;
    }
    queue!(out, MoveTo(x + col, y + h - 2))?;
    write!(
        out,
        "\x1b[0;48;2;5;11;26;38;2;175;199;220mSpace {}   Arrows skip   Q quit  \x1b[0m",
        if paused { "play " } else { "pause" }
    )?;
    let mut stdout = io::stdout().lock();
    stdout.write_all(&out)?;
    stdout.flush()?;
    Ok(())
}
fn play(recap: &Recap) -> Result<()> {
    terminal::enable_raw_mode()?;
    let _guard = Screen;
    execute!(io::stdout(), EnterAlternateScreen, Hide)?;
    let mut previous = vec![];
    let mut tick = 0u16;
    let mut paused = false;
    loop {
        let start = Instant::now();
        draw(recap, tick, &mut previous, paused)?;
        let delay = if paused {
            Duration::from_hours(1)
        } else {
            Duration::from_millis(67).saturating_sub(start.elapsed())
        };
        if event::poll(delay)? {
            match event::read()? {
                Event::Key(k) => match k.code {
                    KeyCode::Esc | KeyCode::Char('q') => break,
                    KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => break,
                    KeyCode::Char(' ') => paused = !paused,
                    KeyCode::Right => tick = (tick / 60 + 1) * 60,
                    KeyCode::Left => tick = (tick / 60).saturating_sub(1) * 60,
                    _ => {}
                },
                Event::Resize(..) => previous.clear(),
                _ => {}
            }
        } else if !paused {
            tick += u16::try_from((start.elapsed().as_millis() / 67).clamp(1, 60))?;
        }
        if usize::from(tick / 60) >= recap.cards.len() {
            break;
        }
    }
    Ok(())
}
fn html(recap: &Recap) -> Result<()> {
    use std::fmt::Write as _;
    let mut data = String::new();
    for tick in 0u16..240 {
        for [r, g, b] in scene::paint(&recap.landscape, 96, 30, f32::from(tick) / 15.) {
            write!(data, "{r:02x}{g:02x}{b:02x}")?;
        }
    }
    let template = include_str!("recap/preview.html");
    let (head, tail) = template
        .split_once("FRAME_DATA")
        .ok_or_else(|| anyhow::anyhow!("preview template missing"))?;
    writeln!(
        io::stdout(),
        "{}{data}{tail}",
        head.replace("RECAP_TITLE", &recap.title)
            .replace("CARD_DATA", &script_data(&recap.cards)?)
    )?;
    Ok(())
}

// JSON strings can otherwise terminate the surrounding script element.
fn script_data(cards: &[[String; 3]]) -> Result<String> {
    Ok(serde_json::to_string(cards)?.replace('<', r"\u003c"))
}
impl Options {
    pub fn run<'a>(&self, history: Option<&'a recursh_core::History>) -> Result<()> {
        let year = if self.demo {
            2026
        } else {
            self.year
                .unwrap_or_else(|| OffsetDateTime::now_utc().year())
        };
        let mut stats = Stats::default();
        let mut out = io::stdout().lock();
        let mut consume = |row: data::Sample<'a>| -> Result<()> {
            if row.start.year() == year {
                if self.export {
                    return row.export(&mut out);
                }
                stats.record(&row);
            }
            Ok(())
        };
        if let Some(history) = history {
            for event in history.events() {
                consume(data::Sample::from_event(event)?)?;
            }
        } else {
            data::generate(consume)?;
        }
        out.flush()?;
        drop(out);
        if self.export {
            return Ok(());
        }
        let title = if self.demo {
            format!("{year}    DEMO")
        } else {
            year.to_string()
        };
        self.show(&stats, title)
    }
    fn show(&self, stats: &Stats<'_>, title: String) -> Result<()> {
        let cards = stats
            .cards()
            .ok_or_else(|| anyhow::anyhow!("no history for {title} UTC"))?;
        let recap = Recap {
            cards,
            landscape: stats.landscape(),
            title,
        };
        if self.html {
            return html(&recap);
        }
        if self.plain
            || !io::stdout().is_terminal()
            || !io::stdin().is_terminal()
            || !crate::color::rgb()
        {
            for card in recap.cards {
                writeln!(io::stdout(), "{}", card.join("    "))?;
            }
            return Ok(());
        }
        play(&recap)
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn commands_are_data_in_html() {
        let cards = [["</script><script>".into(), "a".into(), "b".into()]];
        let json = super::script_data(&cards).expect("valid JSON");
        assert!(!json.contains('<'));
        assert_eq!(
            serde_json::from_str::<Vec<[String; 3]>>(&json).expect("roundtrip"),
            cards
        );
    }
}

use anyhow::Result;
use std::{borrow::Cow, io::Write};

const COMMANDS: [&str; 12] = [
    "git status",
    "cargo test",
    "git diff",
    "cargo build",
    "ls -la",
    "git log --oneline",
    "cargo fmt",
    "npm test",
    "pwd",
    "git branch",
    "cargo check",
    "echo hello",
];
const HOSTS: [&str; 3] = ["atlas", "luna", "cedar"];

pub struct Sample<'a> {
    pub writer: Option<&'a str>,
    pub id: Cow<'a, str>,
    pub session: Cow<'a, str>,
    pub cwd: &'a str,
    pub shell: &'a str,
    pub command: &'a str,
    pub host: &'a str,
    pub user: Option<&'a str>,
    pub start: time::OffsetDateTime,
    pub duration_us: Option<u64>,
    pub exit: i32,
}

pub fn generate<'a>(mut consume: impl FnMut(Sample<'a>) -> Result<()>) -> Result<()> {
    let mut random = generator();
    for day in 0..365 {
        let weekend = (day + 4) % 7 < 2;
        if random() % 100 < if weekend { 52 } else { 9 } {
            continue;
        }

        let runs = if weekend {
            3 + random() % 19
        } else {
            12 + random() % 91
        };
        for n in 0..runs {
            let host = match random() % 10 {
                0..=5 => 0,
                6..=8 => 1,
                _ => 2,
            };
            let index = match random() % 5 {
                0 => 0,
                1 => 1,
                _ => (random() as usize) % COMMANDS.len(),
            };
            let ms = 25
                + random()
                    % if index == 1 || index == 3 {
                        21000
                    } else {
                        1400
                    };
            let exit = i32::from(random() % 100 < 7);
            let seconds = 1_767_225_600i64 + i64::from(day) * 86400 + 8 * 3600 + i64::from(n) * 310;
            let ts = time::OffsetDateTime::from_unix_timestamp(seconds)?;
            consume(Sample {
                writer: None,
                id: format!("demo-{day}-{n}").into(),
                session: format!("demo-{day}").into(),
                cwd: "/demo/recursh",
                shell: ["zsh", "bash", "fish"][host],
                command: COMMANDS[index],
                host: HOSTS[host],
                user: None,
                start: ts,
                duration_us: Some(u64::from(ms) * 1000),
                exit,
            })?;
        }
    }
    Ok(())
}

impl<'a> Sample<'a> {
    pub fn from_event(event: recursh_core::EventRef<'a>) -> Result<Self> {
        Ok(Self {
            writer: Some(event.writer),
            id: Cow::Borrowed(event.id),
            session: Cow::Borrowed(event.session),
            cwd: event.logical,
            shell: event.shell,
            command: event.command,
            host: event.hostname(),
            user: event.username(),
            start: time::OffsetDateTime::from_unix_timestamp_nanos(
                i128::from(event.start_us) * 1000,
            )?,
            duration_us: event.duration_us,
            exit: event.exit,
        })
    }
    pub fn export(&self, out: &mut impl Write) -> Result<()> {
        let ts = self.start;
        let stamp = format!(
            "{}T{:02}:{:02}:{:02}.{:06}Z",
            ts.date(),
            ts.hour(),
            ts.minute(),
            ts.second(),
            ts.microsecond()
        );
        let duration = self
            .duration_us
            .map(|us| {
                us.checked_mul(1000)
                    .ok_or_else(|| anyhow::anyhow!("duration outside NDJSON range"))
            })
            .transpose()?;
        let id = self.writer.map_or_else(
            || self.id.clone(),
            |writer| Cow::Owned(format!("{writer}:{}", self.id)),
        );
        let row = serde_json::json!({
            "id":id,"timestamp":stamp,"duration_ns":duration,"exit":self.exit,
            "command":self.command,"cwd":self.cwd,"hostname":self.user.map_or_else(||self.host.to_owned(),|user|format!("{}:{user}",self.host)),"session":self.session,"shell":self.shell
        });
        writeln!(out, "{row}")?;
        Ok(())
    }
}

fn generator() -> impl FnMut() -> u32 {
    let mut state = 2026u32;
    move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        state >> 8
    }
}

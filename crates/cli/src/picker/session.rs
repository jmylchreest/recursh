//! Connection and multiplexer are independent. SSH can run inside Zellij.
use crate::config::Motion;

#[derive(Clone, Copy, Default)]
pub struct Session {
    ssh: bool,
    mux: Option<&'static str>,
    graphics: bool,
}

impl Session {
    pub fn detect() -> Self {
        Self::from_env(&std::env::var("TERM").unwrap_or_default(), |key| {
            std::env::var_os(key).is_some_and(|s| !s.is_empty())
        })
    }

    fn from_env(term: &str, present: impl Fn(&str) -> bool) -> Self {
        let mux = [("ZELLIJ", "Zellij"), ("TMUX", "tmux"), ("STY", "screen")]
            .into_iter()
            .find_map(|(key, name)| present(key).then_some(name));
        Self {
            ssh: ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
                .into_iter()
                .any(present),
            mux,
            graphics: mux.is_none() && matches!(term, "xterm-kitty" | "xterm-ghostty" | "wezterm"),
        }
    }

    pub const fn is_remote(self) -> bool {
        self.ssh
    }

    pub fn label(self) -> String {
        match (self.is_remote(), self.mux) {
            (true, Some(mux)) => format!("SSH + {mux}"),
            (true, None) => "SSH".into(),
            (false, Some(mux)) => mux.into(),
            (false, None) => "local".into(),
        }
    }

    pub const fn motion(self, requested: Motion) -> Motion {
        match requested {
            Motion::Auto if self.is_remote() => Motion::Off,
            other => other,
        }
    }

    pub fn pixels(self, requested: Motion) -> bool {
        self.graphics && self.motion(requested) != Motion::Off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_auto_is_still_but_explicit_motion_wins() {
        for key in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"] {
            let session = Session::from_env("xterm-kitty", |k| k == key || k == "WAYLAND_DISPLAY");
            assert_eq!(session.motion(Motion::Auto), Motion::Off);
            assert!(!session.pixels(Motion::Auto));
            assert!(session.pixels(Motion::Fine));
            for choice in [Motion::Off, Motion::Subtle, Motion::Ambient, Motion::Fine] {
                assert_eq!(session.motion(choice), choice);
            }
        }
    }

    #[test]
    fn multiplexer_and_connection_are_independent() {
        let direct = Session::from_env("xterm-kitty", |_| false);
        assert!(direct.pixels(Motion::Auto));
        for key in ["ZELLIJ", "TMUX", "STY"] {
            let mux = Session::from_env("xterm-kitty", |k| k == key);
            assert!(!mux.is_remote());
            assert!(!mux.pixels(Motion::Fine));
        }
        let both = Session::from_env("wezterm", |k| matches!(k, "ZELLIJ" | "SSH_CLIENT"));
        assert_eq!(both.label(), "SSH + Zellij");
        assert_eq!(both.motion(Motion::Auto), Motion::Off);
        assert!(!both.pixels(Motion::Fine));
    }
}

//! Prefer a plain display when the terminal has not advertised RGB support.
use std::env;

pub fn rgb() -> bool {
    env::var_os("NO_COLOR").is_none()
        && supported(
            &env::var("TERM").unwrap_or_default(),
            &env::var("COLORTERM").unwrap_or_default(),
        )
}

fn supported(term: &str, color: &str) -> bool {
    !matches!(term, "" | "dumb" | "linux" | "cons25" | "vt100")
        && (matches!(color.to_ascii_lowercase().as_str(), "truecolor" | "24bit")
            || term.ends_with("-direct")
            || matches!(term, "xterm-kitty" | "wezterm" | "foot" | "xterm-ghostty"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conservative_detection() {
        assert!(!supported("dumb", "truecolor"));
        assert!(!supported("xterm-256color", ""));
        assert!(supported("xterm-256color", "24bit"));
        assert!(supported("xterm-direct", ""));
    }
}

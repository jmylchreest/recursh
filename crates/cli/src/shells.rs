const SCRIPTS: &[(&str, &str)] = &[
    #[cfg(feature = "zsh")]
    ("zsh", include_str!("../../../integrations/zsh/recursh.zsh")),
    #[cfg(feature = "bash")]
    (
        "bash",
        include_str!("../../../integrations/bash/recursh.bash"),
    ),
    #[cfg(feature = "fish")]
    (
        "fish",
        include_str!("../../../integrations/fish/recursh.fish"),
    ),
    #[cfg(any(feature = "powershell", windows))]
    (
        "powershell",
        include_str!("../../../integrations/powershell/recursh.ps1"),
    ),
];
pub fn names() -> clap::builder::PossibleValuesParser {
    clap::builder::PossibleValuesParser::new(SCRIPTS.iter().map(|(name, _)| *name))
}
pub fn script(name: &str) -> anyhow::Result<&'static str> {
    SCRIPTS
        .iter()
        .find_map(|(n, s)| (*n == name).then_some(*s))
        .ok_or_else(|| anyhow::anyhow!("shell disabled at build time"))
}
pub fn binding(line: &str) -> bool {
    ["bindkey ", "bind ", "Set-PSReadLineKeyHandler "]
        .iter()
        .any(|s| line.starts_with(s))
}

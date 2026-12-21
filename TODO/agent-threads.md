# Explore agent session search and cross-tool resume

Consider a separate, opt-in integration inspired by [Atuin Threads](https://docs.atuin.sh/main/ai/threads/). Keep agent transcripts out of shell capture.

- [ ] Compare native resume by session ID with search across agents, repositories and worktrees. Start with synthetic Codex and Claude Code sessions. Check what Aide already records before adding storage.
- [ ] Evaluate an Indicis metadata index for titles, project paths, agent names and timestamps. Keep content indexing a separate permission.
- [ ] Prototype converting a selected conversation into a new session in another tool. Preview the destination, skipped messages, mapped tool calls and omissions. Preserve the original and never replay tool calls.
- [ ] Specify consent, redaction, retention, encryption and deletion for agent data. Handle credentials, untrusted instructions and missing permissions explicitly. Do not assume shell sharing grants access to conversations.
- [ ] Evaluate an optional picker and binding after confirming which agents can safely import and resume sessions.

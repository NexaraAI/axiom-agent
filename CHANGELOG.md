# Changelog

## 2.0.1

Hotfix. Fixes a crash in the TUI when pressing Backspace at the end of the prompt (the backspace handler deleted the character at the cursor instead of before it, and panicked at end of input). Delete at the end of input is now a safe no-op as well, covered by unit tests including multibyte characters.

Bare `/provider` in chat now opens a keyboard picker for configured providers, matching the model and theme pickers. List navigation in the model picker, command palette, theme picker, provider picker, and completion popup now wraps around at both ends, keeps a full window of items on screen while scrolling, supports PgUp/PgDn jumps, and clamps modal scroll positions so repeated scrolling can never run past the content.

## 2.0.0

Complete rewrite. Axiom 2.0 is a new two-crate codebase (`axiom-core` + `axiom-cli`) built from scratch.

- New full-screen TUI: transcript with markdown/code rendering and live tool cards, plan/todo pane, status bar with token and cost readout, slash-command and `@file` autocomplete, approval modals with diffs, model picker, diff viewer, and mouse-wheel scrolling. Five themes (ember default, ash, mono, high_contrast, none), with an inline REPL fallback for pipes and scripts.
- New agent core: streaming loop with native tool calls across OpenAI-compatible, Anthropic, Gemini, and Ollama transports (plus Cloudflare AI Gateway and an offline mock provider), automatic context compaction, todo tracking, read-only subagents via the `task` tool, per-turn/session/monthly budget caps, and `--json` / `--stream-json` headless output.
- New tool set: read/write/edit with diffs, glob and grep search, policy-gated shell commands, SSRF-hardened web fetch, git status/diff, checkpoints before every write with `/undo` restore, and spilled long outputs via `/show`.
- Unified policy engine (`allow`/`ask`/`deny` per side effect), workspace containment, secret-path blocking, durable sessions with resume/fork, Skill Lens with built-in and user TOML skills plus registry install/update, MCP client and server, Proof Mode traces with redaction, and DemonZ-based self-update with checksum verification and rollback.
- New CLI surface: `chat`, `run`, `code`, `sessions`, `provider`, `models`, `config`, `doctor`, `proof`, `cost`, `skills`, `mcp`, `update`, `init`, `auth`, `onboarding`, and `completions` subcommands, plus 30 in-chat slash commands shared by the TUI and inline REPL.

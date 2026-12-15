<p align="center"><img src="https://raw.githubusercontent.com/NexaraAI/axiom-agent/main/assets/banner.png" alt="Axiom — terminal coding agent" width="100%"></p>

# Axiom Agent

Axiom is a terminal coding agent written in Rust. It streams model responses, reads and edits your workspace with your approval, runs shell commands and tests, reviews diffs, and records a proof report for every turn. One binary, two crates: `axiom-core` (agent loop, providers, tools, policy, sessions, proof, MCP, skills, updater) and `axiom-cli` (full-screen TUI, inline REPL, headless mode).

## Screenshots

<p align="center"><img src="https://raw.githubusercontent.com/NexaraAI/axiom-agent/main/assets/screenshots/01-home.png" alt="Axiom home screen" width="92%"></p>

<p align="center"><img src="https://raw.githubusercontent.com/NexaraAI/axiom-agent/main/assets/screenshots/02-conversation.png" alt="Axiom conversation with tool calls" width="92%"></p>

<p align="center"><img src="https://raw.githubusercontent.com/NexaraAI/axiom-agent/main/assets/screenshots/03-approval.png" alt="Axiom approval prompt with diff" width="92%"></p>

<p align="center"><img src="https://raw.githubusercontent.com/NexaraAI/axiom-agent/main/assets/screenshots/04-palette.png" alt="Axiom command palette" width="92%"></p>

## Install

Setup files from the [latest release](https://github.com/NexaraAI/axiom-agent/releases/latest):

- **Windows**: run `Axiom-Setup-<version>-x86_64.exe` — installs to `%LOCALAPPDATA%\Programs\Axiom`, adds `axiom` to your PATH, and creates Start menu/desktop shortcuts. Uninstall any time from Windows Settings.
- **macOS**: open `Axiom-Setup-<version>-<arch>.dmg` and drag **Axiom** to Applications, then run `axiom` from Terminal (Apple silicon and Intel builds provided).
- **Linux**: extract `axiom-linux-x86_64.tar.gz` and run `./install.sh` (installs to `~/.local/bin`), or use the standalone `axiom-installer-linux.sh`.

Or via npm:

```bash
npm install -g axiom-agent
axiom
```

Or from source:

```bash
cargo build --release -p axiom-cli
./target/release/axiom
```

## First run

Run `axiom` with no config and the onboarding wizard walks you through provider setup: pick a provider, paste a key (stored in your OS keychain, never in the config file), then pick a model from the live catalog. Providers already present in your environment (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, …) are picked up automatically.

Scripted setup:

```bash
axiom onboarding --non-interactive --provider mock --workspace .
axiom provider list-presets
axiom provider add openrouter
axiom models list --filter free
axiom models use openrouter/free
axiom auth status
```

`AXIOM_HOME` overrides the config/data directory (default: `%APPDATA%\axiom-agent` on Windows, `~/.config/axiom-agent` elsewhere). Config lives at `$AXIOM_HOME/config.toml`. API keys are referenced by env var name or stored in the OS keychain — never written into the config.

## Providers

Streaming tool-calling transports for OpenAI-compatible endpoints (OpenAI, OpenRouter, Groq, GitHub Models, NVIDIA NIM, xAI, DeepSeek, LM Studio, custom), Anthropic Messages, Google Gemini, and Ollama, plus a deterministic `mock` provider for offline demos and tests. Cloudflare AI Gateway works as an OpenAI-compatible profile:

```bash
axiom provider add cloudflare --base-url "https://gateway.ai.cloudflare.com/v1/<account>/<gateway>/openai"
```

## Chat

`axiom` opens a full-screen TUI in a centered column: a home screen with logo and tips, transcript with markdown and code rendering, compact tool cards with live status and durations, a todo strip above the prompt, toast notifications, and a status bar (mode, tokens, cost, proof/lens state, workspace, session). Slash-command and `@file` autocomplete sit above the rounded prompt box; approvals (with diffs), model picking, theme picking, help, and diff viewing are modals. `axiom --inline` (or any piped/non-TTY run) falls back to a line-based REPL with the same commands. Note that `axiom run ...` is the non-interactive mode by design — bare `axiom` is the TUI.

Keys: `Enter` send · `Alt+Enter` newline · `PgUp/PgDn` scroll · `Ctrl+P` command palette · `Ctrl+E` expand tool output · `Ctrl+L` clear · `Ctrl+C` cancel a turn (or quit when idle). You can type your next message while a turn is running.

One-shot mode for scripts, with JSON output for tooling:

```bash
axiom run "read README.md and summarize it"
axiom run "fix the failing test" --yes
axiom run "hi" --json
axiom run "hi" --stream-json
axiom code --scan
axiom code --plan-only "add a retry to the fetcher"
axiom code --apply "add a retry to the fetcher"
axiom code --test
```

## In-chat commands

Both interfaces accept `/` commands (`!` works too in inline mode):

```text
/help            /model /models       /provider use <id>
/plan /build     /new /sessions       /resume <id>      /fork
/compact         /context             /diff             /test
/review          /commit              /undo             /checkpoints
/restore <id>    /show [id]           /skills           /lens on|off
/proof on|off    /cost                /theme <name>     /export
/checkpoints     /doctor              /exit
```

Prefix a line with `!` to run a shell command directly, and mention `@path/to/file` to attach its contents to your next message.

## Agent behavior

- **Plan mode** restricts tools to read-only inspection and produces a plan; **Build mode** allows edits after approval.
- **Tools**: `read_file`, `write_file`, `edit_file`, `glob_files`, `grep_files`, `list_project`, `run_shell`, `fetch_web`, `git_status`, `git_diff`, `todo_write`, and `task` (a read-only subagent for focused subtasks). Long outputs are spilled to disk with a `/show <id>` reference so a single result cannot flood the turn.
- **Policy**: `[policy]` in config sets `allow`/`ask`/`deny` per side effect (read, write, process, network, git write, delete). File access is confined to the workspace, secret paths (`.env`, keys, credentials) are blocked, web fetching is HTTPS-only with private-address blocking, and every write is preceded by a restorable checkpoint (`/undo`).
- **Skills / Skill Lens**: built-in skill cards plus your own TOML skills in `$AXIOM_HOME/skills`. Lens scores skills against each message and injects only the relevant cards. Install more from the registry: `axiom skills search|install|update|enable|disable`.
- **MCP**: Axiom is both an MCP client (`[[mcp_servers]]` in config; tools appear namespaced as `mcp__server__tool` behind the same policy gates) and an MCP server (`axiom mcp serve [--read-only]`).
- **Sessions**: every chat is persisted atomically and resumable (`axiom sessions`, `axiom chat --resume <id>`, `/resume`, `/fork`). Older history compacts automatically near the context cap.
- **Proof Mode**: each turn writes a JSON trace and Markdown report (request, skills, tool calls, approvals, costs) with secrets redacted. `axiom proof list|show|export|clean`.
- **Budgets**: optional per-turn, session, and monthly cost caps with a local token/cost ledger (`axiom cost`).

## Configuration essentials

```toml
[ui]
theme = "ember"            # ember | ash | mono | high_contrast | none

[agent]
max_steps = 25
max_context_tokens = 200000
lens_enabled = true
proof_enabled = true
shell_timeout_secs = 120
# input_cost_per_million = 2.0
# output_cost_per_million = 8.0
# monthly_budget_usd = 25.0

[policy]
filesystem_read = "allow"
filesystem_write = "ask"
process = "ask"
network = "ask"
git_write = "ask"
delete = "deny"
```

Themes: **ember** (default, warm charcoal + ember orange), **ash** (cool slate blue), **mono**, **high_contrast**, **none** (plain). `axiom config set ui.theme ash`, or `/theme ash` in chat.

## Updates

Axiom checks for updates on startup (background, non-blocking) and shows a badge in the status bar when a new version is ready. In chat, `/update` checks, asks for approval, then downloads, checksum-verifies, and installs in place — restart Axiom to finish. From the shell: `axiom update status|check|install|rollback|set-channel|set-policy`. Updates come from the DemonZ updates API with SHA-256 verification and rollback backups. Channels: `stable`, `nightly`.

## Development

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
node scripts/smoke-test.js
axiom doctor --json
```

Example providers are discovered from env vars automatically; the `mock` provider needs no key and is what CI uses.

## License

MIT © 2026 DemonZDevelopment

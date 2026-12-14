# Contributing

Axiom is a Rust workspace with two crates:

- `crates/axiom-core` — agent loop, providers, tools, policy, sessions, proof, skills, MCP, updater
- `crates/axiom-cli` — the `axiom` binary: TUI, inline REPL, headless mode, subcommands

Before opening a pull request:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
node scripts/smoke-test.js
```

Rules that keep the codebase consistent:

- No comments in source code. Names should carry the meaning.
- Every user-facing feature must work offline against the `mock` provider (`--provider mock`) so CI never needs API keys.
- Tool side effects go through the policy engine and checkpoints; never write files without a gate.
- New providers implement the streaming `Provider` trait and ship with parser unit tests.

For local demos without a key:

```bash
cargo build -p axiom-cli
export AXIOM_HOME=/tmp/axiom-dev
./target/debug/axiom onboarding --non-interactive --provider mock --workspace .
./target/debug/axiom run "tool demo"
```

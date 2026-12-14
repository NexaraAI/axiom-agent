# Security

Report vulnerabilities through GitHub Security Advisories on this repository. Do not open public issues for security reports.

Security properties of Axiom 2.0:

- API keys are never stored in `config.toml`. Providers reference environment variable names, and onboarding can store keys in the OS keychain.
- File tools are confined to the workspace. Paths that escape it, and secret-looking paths (`.env`, `*.pem`, `*.key`, credential stores, SSH directories), are denied before any policy prompt.
- Every write and shell command passes the `[policy]` side-effect rules (`allow`/`ask`/`deny`) and, where approval is required, an explicit user decision that is recorded in Proof Mode.
- A checkpoint snapshot is taken before every file mutation, so any write batch can be rolled back with `/undo` or `/restore <id>`.
- Web fetching is HTTPS-only, refuses embedded credentials and private/loopback/link-local destinations, does not follow redirects, and caps response size.
- Self-updates verify HTTPS, expected asset names, download size, and SHA-256 checksums before installing, and keep a backup binary for rollback.
- Proof reports redact API keys, tokens, and authorization headers before writing to disk.

use crate::runtime::ChatRuntime;
use anyhow::Result;
use axiom_core::config::save_config;
use axiom_core::context::cap_chars;
use axiom_core::session::{list_sessions, load_session, save_session, Session};
use axiom_core::types::Mode;

pub const COMMANDS: &[(&str, &str)] = &[
    ("help", "show this help"),
    ("model", "show or switch model (bare opens picker)"),
    ("models", "browse available models"),
    ("provider", "list providers or /provider use <id>"),
    ("key", "set API key for a provider (keychain)"),
    ("plan", "switch to plan mode (read-only)"),
    ("build", "switch to build mode"),
    ("new", "start a fresh session"),
    ("sessions", "list sessions"),
    ("resume", "resume a session: /resume <id>"),
    ("fork", "fork the current session"),
    ("clear", "clear the transcript view"),
    ("compact", "compact older history to fit context"),
    ("context", "show session and token context"),
    ("diff", "view git diff"),
    ("test", "run the detected test command"),
    ("review", "review the current git diff with the model"),
    ("commit", "draft a commit message and commit after approval"),
    ("undo", "restore the latest checkpoint"),
    ("checkpoints", "list recovery checkpoints"),
    ("restore", "restore a checkpoint: /restore <id>"),
    ("show", "show spilled tool output: /show <id>"),
    ("skills", "list skills and lens selection"),
    ("lens", "toggle Skill Lens: /lens on|off"),
    ("proof", "toggle Proof Mode: /proof on|off"),
    ("cost", "show token and cost usage"),
    ("theme", "switch theme: ember|ash|mono|high_contrast|none"),
    ("export", "export this session as markdown"),
    ("doctor", "run diagnostics"),
    ("update", "check for a new Axiom version and install it"),
    ("multi", "enter multiline input (inline mode)"),
    ("exit", "leave Axiom"),
];

pub fn help_text() -> String {
    let mut s = String::from("Axiom commands (type / or ! in chat):\n\n");
    for (name, desc) in COMMANDS {
        s.push_str(&format!("  /{:<14} {}\n", name, desc));
    }
    s.push_str("\n  !<command>     run a shell command directly\n  @file          attach a file's contents to your next message\n  /model         opens a model picker in the TUI\n");
    s
}

pub enum SlashResult {
    Message(String),
    Exit,
    Clear,
    PickModel,
    ViewDiff(String),
    Turn { prompt: String, mode: Mode },
    DraftCommit,
    ThemeChanged,
    Multi,
    ConfirmUpdate(axiom_core::update::UpdateInfo),
}

pub fn parse_slash(input: &str) -> Option<(String, String)> {
    let t = input.trim_start();
    if let Some(rest) = t.strip_prefix('/') {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_string();
        let args = parts.next().unwrap_or("").trim().to_string();
        if cmd.is_empty() {
            return None;
        }
        return Some((cmd, args));
    }
    if let Some(rest) = t.strip_prefix('!') {
        if rest.trim().is_empty() {
            return None;
        }
        let cmd = rest.split_whitespace().next().unwrap_or("").to_string();
        if COMMANDS.iter().any(|(n, _)| *n == cmd) {
            let args = rest[cmd.len()..].trim().to_string();
            return Some((cmd, args));
        }
    }
    None
}

pub fn is_bang_shell(input: &str) -> Option<String> {
    let t = input.trim_start();
    if let Some(rest) = t.strip_prefix('!') {
        if rest.trim().is_empty() {
            return None;
        }
        if parse_slash(input).is_some() {
            return None;
        }
        return Some(rest.trim().to_string());
    }
    None
}

pub async fn handle_slash(
    runtime: &mut ChatRuntime,
    cmd: &str,
    args: &str,
    theme_names: &[&str],
) -> Result<SlashResult> {
    match cmd {
        "help" => Ok(SlashResult::Message(help_text())),
        "exit" | "quit" | "q" => Ok(SlashResult::Exit),
        "clear" => Ok(SlashResult::Clear),
        "multi" => Ok(SlashResult::Multi),
        "version" => Ok(SlashResult::Message(format!("axiom-agent {}", axiom_core::VERSION))),
        "new" => {
            let s = Session::new(&runtime.workspace, &runtime.provider_id, &runtime.model());
            save_session(&s)?;
            runtime.session = s;
            Ok(SlashResult::Message("started a fresh session".into()))
        }
        "fork" => {
            let id = runtime.session.id.clone();
            let forked = axiom_core::session::load_session(&id)?.fork();
            save_session(&forked)?;
            runtime.session = forked;
            Ok(SlashResult::Message(format!("forked into session {}", runtime.session.id)))
        }
        "sessions" => {
            let list = list_sessions()?;
            if list.is_empty() {
                return Ok(SlashResult::Message("no saved sessions yet".into()));
            }
            let mut s = String::from("Sessions (newest first):\n\n");
            for item in list.iter().take(25) {
                let mark = if item.id == runtime.session.id { " *current*" } else { "" };
                s.push_str(&format!("  {}  {}  [{} {}] turns={}{}\n", item.id, item.title, item.provider, item.model, item.turns, mark));
            }
            Ok(SlashResult::Message(s))
        }
        "resume" => {
            if args.is_empty() {
                return Ok(SlashResult::Message("usage: /resume <session-id>".into()));
            }
            let loaded = load_session(args)?;
            let target_id = loaded.id.clone();
            runtime.resume_with(loaded)?;
            Ok(SlashResult::Message(format!("resumed session {}", target_id)))
        }
        "model" | "models" => {
            if cmd == "models" || args.trim().is_empty() {
                return Ok(SlashResult::PickModel);
            }
            let target = args.strip_prefix("use ").map(|s| s.trim()).unwrap_or(args.trim());
            if target.is_empty() {
                return Ok(SlashResult::PickModel);
            }
            runtime.set_model(target)?;
            Ok(SlashResult::Message(format!("model set to {}", target)))
        }
        "key" => Ok(SlashResult::Message(
            "use /key in the TUI, or run: axiom auth login <provider>".into(),
        )),
        "provider" | "providers" => {
            let rest = args.strip_prefix("use ").map(|s| s.trim().to_string()).unwrap_or_default();
            if !rest.is_empty() {
                runtime.switch_provider(&rest, None)?;
                return Ok(SlashResult::Message(format!("provider set to {} (model {})", runtime.provider_id, runtime.model())));
            }
            let mut s = String::from("Providers:\n\n");
            for (id, p) in &runtime.cfg.providers {
                let mark = if *id == runtime.provider_id { " *active*" } else { "" };
                s.push_str(&format!("  {:<16} {}  [{}{}]{}\n", id, p.model, p.kind.label(), if p.enabled { "" } else { " disabled" }, mark));
            }
            if runtime.cfg.providers.is_empty() {
                s.push_str("  (none configured — run axiom onboarding)\n");
            }
            Ok(SlashResult::Message(s))
        }
        "plan" => {
            runtime.session.mode = Mode::Plan;
            runtime.save().ok();
            Ok(SlashResult::Message("plan mode on (read-only tools)".into()))
        }
        "build" => {
            runtime.session.mode = Mode::Build;
            runtime.save().ok();
            Ok(SlashResult::Message("build mode on".into()))
        }
        "proof" => {
            match args.trim() {
                "on" => runtime.session.proof_enabled = true,
                "off" => runtime.session.proof_enabled = false,
                "" => {}
                other => return Ok(SlashResult::Message(format!("usage: /proof on|off (currently {})", other))),
            }
            runtime.save().ok();
            Ok(SlashResult::Message(format!("proof recording {}", if runtime.session.proof_enabled { "on" } else { "off" })))
        }
        "lens" => {
            match args.trim() {
                "on" => runtime.session.lens_enabled = true,
                "off" => runtime.session.lens_enabled = false,
                "" => {}
                other => return Ok(SlashResult::Message(format!("usage: /lens on|off (got {})", other))),
            }
            runtime.save().ok();
            Ok(SlashResult::Message(format!("Skill Lens {}", if runtime.session.lens_enabled { "on" } else { "off" })))
        }
        "skills" => {
            let skills = axiom_core::skills::all_skills(&runtime.cfg.disabled_skills);
            let mut s = String::from("Skills:\n\n");
            for sk in &skills {
                let mark = if runtime.last_selected_skills.contains(&sk.id) { " [selected last turn]" } else { "" };
                s.push_str(&format!("  {:<18} {:<8} {}{}\n", sk.id, if sk.enabled { "on" } else { "off" }, sk.description, mark));
            }
            Ok(SlashResult::Message(s))
        }
        "checkpoints" => {
            let list = axiom_core::checkpoint::list_checkpoints()?;
            if list.is_empty() {
                return Ok(SlashResult::Message("no checkpoints yet".into()));
            }
            let mut s = String::from("Checkpoints:\n\n");
            for cp in list.iter().take(20) {
                let files: Vec<String> = cp.files.iter().map(|f| f.relative.clone()).collect();
                s.push_str(&format!("  {}  {}  {}\n", cp.id, cp.created_at, files.join(", ")));
            }
            Ok(SlashResult::Message(s))
        }
        "restore" => {
            let id = if args.trim().is_empty() || args.trim() == "latest" {
                match axiom_core::checkpoint::list_checkpoints()?.first() {
                    Some(cp) => cp.id.clone(),
                    None => return Ok(SlashResult::Message("no checkpoints to restore".into())),
                }
            } else {
                args.trim().to_string()
            };
            match axiom_core::checkpoint::restore_checkpoint(&id, &runtime.workspace) {
                Ok(n) => Ok(SlashResult::Message(format!("restored {} file(s) from checkpoint {}", n, id))),
                Err(e) => Ok(SlashResult::Message(format!("restore failed: {}", e))),
            }
        }
        "undo" => {
            match axiom_core::checkpoint::list_checkpoints()?.first() {
                Some(cp) => {
                    let id = cp.id.clone();
                    match axiom_core::checkpoint::restore_checkpoint(&id, &runtime.workspace) {
                        Ok(n) => Ok(SlashResult::Message(format!("undid last change batch ({} file(s), checkpoint {})", n, id))),
                        Err(e) => Ok(SlashResult::Message(format!("undo failed: {}", e))),
                    }
                }
                None => Ok(SlashResult::Message("nothing to undo (no checkpoints)".into())),
            }
        }
        "show" => Ok(SlashResult::Message(show_text(args.trim()))),
        "compact" => {
            let before = runtime.session.messages.len();
            let cap = runtime.cfg.agent.max_context_tokens;
            runtime.session.messages = axiom_core::agent::compact_messages(&runtime.session.messages, cap / 2);
            runtime.save().ok();
            Ok(SlashResult::Message(format!("compacted {} -> {} messages", before, runtime.session.messages.len())))
        }
        "context" => Ok(SlashResult::Message(context_text(runtime))),
        "cost" => Ok(SlashResult::Message(crate::commands::cost_text(runtime))),
        "theme" => {
            let name = args.trim().to_ascii_lowercase();
            if name.is_empty() {
                return Ok(SlashResult::Message(format!("theme: {} (available: {})", runtime.cfg.ui.theme, theme_names.join(", "))));
            }
            if !theme_names.contains(&name.as_str()) {
                return Ok(SlashResult::Message(format!("unknown theme {} (available: {})", name, theme_names.join(", "))));
            }
            runtime.cfg.ui.theme = name.clone();
            save_config(&runtime.cfg)?;
            Ok(SlashResult::ThemeChanged)
        }
        "diff" => {
            let text = git_diff_text(&runtime.workspace);
            Ok(SlashResult::ViewDiff(text))
        }
        "test" => Ok(SlashResult::Turn {
            prompt: "Run the project's test command (use run_shell with the detected test command, or find it from the workspace layout) and report the result concisely, including the failing tests if any.".into(),
            mode: Mode::Build,
        }),
        "review" => Ok(SlashResult::Turn {
            prompt: "Review the current uncommitted changes. Use git_diff to inspect them, then report correctness bugs first, then safety risks, then style issues, citing files and lines. Do not make changes.".into(),
            mode: Mode::Plan,
        }),
        "commit" => Ok(SlashResult::DraftCommit),
        "export" => {
            let dir = runtime.workspace.join(".axiom");
            std::fs::create_dir_all(&dir)?;
            let short: String = runtime.session.id.chars().take(24).collect();
            let path = dir.join(format!("session-{}.md", short));
            std::fs::write(&path, export_markdown(runtime))?;
            Ok(SlashResult::Message(format!("exported session to {}", path.display())))
        }
        "doctor" => Ok(SlashResult::Message(crate::commands::doctor_text(runtime))),
        "update" => {
            match axiom_core::update::check_for_update(axiom_core::VERSION, &runtime.cfg.update.channel).await {
                Ok(info) if info.update_available => Ok(SlashResult::ConfirmUpdate(info)),
                Ok(info) => Ok(SlashResult::Message(format!(
                    "axiom-agent {} is up to date (latest {})",
                    axiom_core::VERSION, info.latest_version
                ))),
                Err(e) => Ok(SlashResult::Message(format!("update check failed: {}", e))),
            }
        }
        _ => Ok(SlashResult::Message(format!("unknown command /{} — try /help", cmd))),
    }
}

pub fn show_text(id: &str) -> String {
    let dir = axiom_core::config::axiom_home().join("spills");
    if id.is_empty() {
        if !dir.exists() {
            return "no spilled outputs yet".into();
        }
        let mut names: Vec<String> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                names.push(
                    e.file_name()
                        .to_string_lossy()
                        .trim_end_matches(".txt")
                        .to_string(),
                );
            }
        }
        names.sort();
        if names.is_empty() {
            "no spilled outputs yet".into()
        } else {
            format!(
                "Spilled outputs:\n{}\n\nUse /show <id> to view one.",
                names.join("\n")
            )
        }
    } else {
        let path = dir.join(format!("{}.txt", id.trim_end_matches(".txt")));
        match std::fs::read_to_string(&path) {
            Ok(text) => cap_chars(&text, 30_000),
            Err(_) => format!("spill {} not found", id),
        }
    }
}

pub fn context_text(runtime: &ChatRuntime) -> String {
    let est = axiom_core::types::Usage::estimate_messages(&runtime.session.messages);
    let files = axiom_core::context::walk_files(&runtime.workspace, 100_000).len();
    format!(
        "Context\n  session: {}\n  provider/model: {}/{}\n  mode: {}\n  messages: {} (est {} tokens)\n  context cap: {} tokens\n  session usage: in {} / out {} tokens{}\n  workspace files: {}\n  lens: {}  proof: {}  key: {}",
        runtime.session.id,
        runtime.provider_id,
        runtime.model(),
        runtime.session.mode.label(),
        runtime.session.messages.len(),
        est,
        runtime.cfg.agent.max_context_tokens,
        runtime.session.usage.input_tokens,
        runtime.session.usage.output_tokens,
        runtime.cfg.agent.estimate_cost(&runtime.session.usage).map(|c| format!(" (${:.4})", c)).unwrap_or_default(),
        files,
        if runtime.session.lens_enabled { "on" } else { "off" },
        if runtime.session.proof_enabled { "on" } else { "off" },
        runtime.key_hint(),
    )
}

pub fn git_diff_text(workspace: &std::path::Path) -> String {
    let stat = axiom_core::context::run_git(workspace, &["diff", "--stat"]).unwrap_or_default();
    let body = axiom_core::context::run_git(workspace, &["diff"]).unwrap_or_default();
    if stat.is_empty() && body.is_empty() {
        "no uncommitted changes".into()
    } else {
        cap_chars(&format!("{}\n{}", stat, body), 80_000)
    }
}

pub fn export_markdown(runtime: &ChatRuntime) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "# Axiom session {}\n\n- Provider: `{}` Model: `{}`\n- Workspace: `{}`\n- Mode: {}\n\n",
        runtime.session.id,
        runtime.provider_id,
        runtime.model(),
        runtime.workspace.display(),
        runtime.session.mode.label()
    ));
    for m in &runtime.session.messages {
        let who = match m.role {
            axiom_core::types::Role::User => "User",
            axiom_core::types::Role::Assistant => "Assistant",
            axiom_core::types::Role::Tool => "Tool",
            axiom_core::types::Role::System => "System",
        };
        s.push_str(&format!("## {}\n\n", who));
        if !m.content.is_empty() {
            s.push_str(&m.content);
            s.push_str("\n\n");
        }
        for tc in &m.tool_calls {
            s.push_str(&format!("`{}` `{}`\n\n", tc.name, tc.arguments));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_slash() {
        assert_eq!(parse_slash("/model use x").unwrap().0, "model");
        assert_eq!(parse_slash("!help").unwrap().0, "help");
        assert!(parse_slash("hello").is_none());
    }

    #[test]
    fn bang_shell_detection() {
        assert_eq!(is_bang_shell("!ls -la").as_deref(), Some("ls -la"));
        assert!(is_bang_shell("!help").is_none());
        assert!(is_bang_shell("/help").is_none());
    }
}

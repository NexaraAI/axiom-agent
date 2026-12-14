use crate::runtime::ChatRuntime;
use anyhow::{Context, Result};
use axiom_core::config::{
    axiom_home, config_path, presets, profile_from_preset, save_config, Config,
};
use axiom_core::creds::{delete_key, key_source, resolve_key, store_key};
use axiom_core::llm::fetch_models;
use axiom_core::types::{Mode, Usage};
use std::sync::Arc;

pub fn cost_text(runtime: &ChatRuntime) -> String {
    cost_text_from(
        &runtime.cfg,
        Some(&runtime.session.usage),
        runtime.session.cost_usd,
    )
}

pub fn cost_text_from(cfg: &Config, session_usage: Option<&Usage>, session_cost: f64) -> String {
    let month = axiom_core::cost::current_month();
    let mut s = String::from("Usage and cost\n");
    if let Some(u) = session_usage {
        s.push_str(&format!(
            "  session tokens: in {} / out {}\n",
            u.input_tokens, u.output_tokens
        ));
        match cfg.agent.estimate_cost(u) {
            Some(c) => s.push_str(&format!("  session cost: ${:.4}\n", c)),
            None => s.push_str("  session cost: not priced (set input_cost_per_million and output_cost_per_million)\n"),
        }
    }
    s.push_str(&format!(
        "  this month: in {} / out {} tokens, ${:.4}, {} turns\n",
        month.input_tokens, month.output_tokens, month.cost_usd, month.turns
    ));
    match (
        cfg.agent.input_cost_per_million,
        cfg.agent.output_cost_per_million,
    ) {
        (Some(i), Some(o)) => s.push_str(&format!("  rates: in ${}/M, out ${}/M\n", i, o)),
        (Some(_), None) | (None, Some(_)) => s.push_str(
            "  rates: incomplete (set both input_cost_per_million and output_cost_per_million)\n",
        ),
        _ => s.push_str("  rates: not configured\n"),
    }
    if let Some(m) = cfg.agent.monthly_budget_usd {
        s.push_str(&format!("  monthly budget: ${:.2}\n", m));
    }
    let _ = session_cost;
    s
}

pub fn doctor_text(runtime: &ChatRuntime) -> String {
    let checks = doctor_checks(&runtime.cfg, &runtime.workspace, &runtime.provider_id);
    let mut s = String::from("Axiom doctor\n\n");
    for c in &checks {
        s.push_str(&format!(
            "  [{:<4}] {:<24} {}\n",
            c.status, c.name, c.detail
        ));
    }
    s
}

pub struct DoctorCheck {
    pub name: String,
    pub status: String,
    pub detail: String,
}

pub fn doctor_checks(
    cfg: &Config,
    workspace: &std::path::Path,
    provider_id: &str,
) -> Vec<DoctorCheck> {
    let mut out = Vec::new();
    out.push(DoctorCheck {
        name: "version".into(),
        status: "ok".into(),
        detail: format!("axiom-agent {}", axiom_core::VERSION),
    });
    out.push(DoctorCheck {
        name: "config".into(),
        status: if config_path().exists() {
            "ok".into()
        } else {
            "warn".into()
        },
        detail: config_path().display().to_string(),
    });
    match cfg.validate() {
        Ok(()) => out.push(DoctorCheck {
            name: "config schema".into(),
            status: "ok".into(),
            detail: "valid".into(),
        }),
        Err(e) => out.push(DoctorCheck {
            name: "config schema".into(),
            status: "fail".into(),
            detail: e.to_string(),
        }),
    }
    let home = axiom_home();
    let writable = std::fs::create_dir_all(&home).is_ok();
    out.push(DoctorCheck {
        name: "axiom home".into(),
        status: if writable { "ok".into() } else { "fail".into() },
        detail: format!("{} (writable: {})", home.display(), writable),
    });
    out.push(DoctorCheck {
        name: "workspace".into(),
        status: if workspace.exists() {
            "ok".into()
        } else {
            "fail".into()
        },
        detail: workspace.display().to_string(),
    });
    let git_ok = std::process::Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    out.push(DoctorCheck {
        name: "git".into(),
        status: if git_ok { "ok".into() } else { "warn".into() },
        detail: if git_ok {
            "available".into()
        } else {
            "not found (git tools unavailable)".into()
        },
    });
    match cfg.providers.get(provider_id) {
        Some(p) => {
            let src = key_source(provider_id, p);
            let ok = src != "missing";
            out.push(DoctorCheck {
                name: "provider key".into(),
                status: if ok { "ok".into() } else { "warn".into() },
                detail: format!("{} model={} key={}", provider_id, p.model, src),
            });
        }
        None => out.push(DoctorCheck {
            name: "provider key".into(),
            status: "fail".into(),
            detail: format!("provider {} not configured", provider_id),
        }),
    }
    let shell_name = axiom_core::context::shell_program().0;
    out.push(DoctorCheck {
        name: "shell".into(),
        status: "ok".into(),
        detail: shell_name,
    });
    out
}

pub fn doctor_json(cfg: &Config, workspace: &std::path::Path, provider_id: &str) -> Result<String> {
    let checks = doctor_checks(cfg, workspace, provider_id);
    let v = serde_json::json!({
        "version": axiom_core::VERSION,
        "config_path": config_path().display().to_string(),
        "axiom_home": axiom_home().display().to_string(),
        "provider": provider_id,
        "checks": checks.iter().map(|c| serde_json::json!({"name": c.name, "status": c.status, "detail": c.detail})).collect::<Vec<_>>(),
    });
    Ok(serde_json::to_string_pretty(&v)?)
}

pub fn providers_list(cfg: &Config) -> String {
    let mut s = String::from("Providers:\n\n");
    if cfg.providers.is_empty() {
        s.push_str("  (none configured — run `axiom onboarding`)\n");
        return s;
    }
    for (id, p) in &cfg.providers {
        let mark = if *id == cfg.active_provider {
            " *active*"
        } else {
            ""
        };
        s.push_str(&format!(
            "  {:<16} {:<14} {:<36} key={}{}\n",
            id,
            p.kind.label(),
            p.model,
            key_source(id, p),
            mark
        ));
    }
    s
}

pub fn providers_add(
    cfg: &mut Config,
    preset_id: &str,
    base_url: Option<String>,
    model: Option<String>,
    key_env: Option<String>,
) -> Result<()> {
    let preset = presets()
        .into_iter()
        .find(|p| p.id == preset_id.to_ascii_lowercase())
        .context("unknown provider preset (see: axiom provider list-presets)")?;
    let mut profile = profile_from_preset(&preset);
    if let Some(u) = base_url {
        profile.base_url = u;
    }
    if let Some(m) = model {
        profile.model = m;
    }
    if let Some(e) = key_env {
        profile.api_key_env = Some(e);
    }
    let id = preset.id.to_string();
    let was_empty = cfg.providers.is_empty();
    cfg.providers.insert(id.clone(), profile);
    if was_empty || cfg.active_provider.is_empty() {
        cfg.active_provider = id.clone();
    }
    save_config(cfg)?;
    println!(
        "added provider {} (active: {})",
        id,
        cfg.active_provider == id
    );
    Ok(())
}

pub fn providers_list_presets() -> String {
    let mut s = String::from("Provider presets:\n\n");
    for p in presets() {
        s.push_str(&format!(
            "  {:<12} {:<28} {}  env={}\n",
            p.id,
            p.label,
            p.default_model,
            if p.env_var.is_empty() { "-" } else { p.env_var }
        ));
    }
    s
}

pub async fn models_list(
    cfg: &Config,
    provider: Option<String>,
    filter: Option<String>,
) -> Result<()> {
    let pid = provider.unwrap_or_else(|| cfg.active_provider.clone());
    let profile = cfg
        .providers
        .get(&pid)
        .cloned()
        .with_context(|| format!("unknown provider {}", pid))?;
    let key = resolve_key(&pid, &profile);
    let models = fetch_models(&pid, &profile, key).await?;
    let f = filter.unwrap_or_default().to_ascii_lowercase();
    let mut shown = 0;
    for m in models
        .iter()
        .filter(|m| f.is_empty() || m.id.to_ascii_lowercase().contains(&f))
    {
        println!("{}", m.id);
        shown += 1;
    }
    if shown == 0 {
        eprintln!("no models returned for {}", pid);
    }
    Ok(())
}

pub fn models_use(cfg: &mut Config, value: &str) -> Result<()> {
    let (pid, model) = match value.split_once('/') {
        Some((maybe_provider, rest)) if cfg.providers.contains_key(maybe_provider) => {
            (maybe_provider.to_string(), rest.to_string())
        }
        _ => (cfg.active_provider.clone(), value.to_string()),
    };
    let profile = cfg
        .providers
        .get_mut(&pid)
        .with_context(|| format!("unknown provider {}", pid))?;
    profile.model = model.clone();
    save_config(cfg)?;
    println!("model set to {} for provider {}", model, pid);
    Ok(())
}

pub fn config_list(cfg: &Config) -> Result<()> {
    println!("{}", toml::to_string_pretty(cfg)?);
    Ok(())
}

pub fn config_get(cfg: &Config, key: &str) -> Result<String> {
    let v = match key {
        "active_provider" => cfg.active_provider.clone(),
        "ui.theme" => cfg.ui.theme.clone(),
        "ui.inline" => cfg.ui.inline.to_string(),
        "agent.max_steps" => cfg.agent.max_steps.to_string(),
        "agent.max_context_tokens" => cfg.agent.max_context_tokens.to_string(),
        "agent.lens_enabled" => cfg.agent.lens_enabled.to_string(),
        "agent.proof_enabled" => cfg.agent.proof_enabled.to_string(),
        "agent.shell_timeout_secs" => cfg.agent.shell_timeout_secs.to_string(),
        "agent.max_cost_usd" => opt_f(cfg.agent.max_cost_usd),
        "agent.session_budget_usd" => opt_f(cfg.agent.session_budget_usd),
        "agent.monthly_budget_usd" => opt_f(cfg.agent.monthly_budget_usd),
        "agent.input_cost_per_million" => opt_f(cfg.agent.input_cost_per_million),
        "agent.output_cost_per_million" => opt_f(cfg.agent.output_cost_per_million),
        "policy.filesystem_read" => cfg.policy.filesystem_read.clone(),
        "policy.filesystem_write" => cfg.policy.filesystem_write.clone(),
        "policy.process" => cfg.policy.process.clone(),
        "policy.network" => cfg.policy.network.clone(),
        "policy.git_write" => cfg.policy.git_write.clone(),
        "policy.delete" => cfg.policy.delete.clone(),
        "update.channel" => cfg.update.channel.clone(),
        "update.policy" => cfg.update.policy.clone(),
        "update.check_on_startup" => cfg.update.check_on_startup.to_string(),
        "skill_registry_url" => cfg.skill_registry_url.clone(),
        "workspace" => cfg.workspace.clone(),
        other => anyhow::bail!("unknown config key {} (try: axiom config list)", other),
    };
    Ok(v)
}

fn opt_f(v: Option<f64>) -> String {
    v.map(|x| x.to_string()).unwrap_or_default()
}

pub fn config_set(cfg: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        "active_provider" => cfg.active_provider = value.into(),
        "ui.theme" => cfg.ui.theme = value.into(),
        "ui.inline" => cfg.ui.inline = parse_bool(value)?,
        "agent.max_steps" => {
            cfg.agent.max_steps = value.parse().context("agent.max_steps must be a number")?
        }
        "agent.max_context_tokens" => {
            cfg.agent.max_context_tokens = value
                .parse()
                .context("agent.max_context_tokens must be a number")?
        }
        "agent.lens_enabled" => cfg.agent.lens_enabled = parse_bool(value)?,
        "agent.proof_enabled" => cfg.agent.proof_enabled = parse_bool(value)?,
        "agent.shell_timeout_secs" => cfg.agent.shell_timeout_secs = parse_u64_or_zero(value)?,
        "agent.max_cost_usd" => cfg.agent.max_cost_usd = parse_opt_f(value)?,
        "agent.session_budget_usd" => cfg.agent.session_budget_usd = parse_opt_f(value)?,
        "agent.monthly_budget_usd" => cfg.agent.monthly_budget_usd = parse_opt_f(value)?,
        "agent.input_cost_per_million" => cfg.agent.input_cost_per_million = parse_opt_f(value)?,
        "agent.output_cost_per_million" => cfg.agent.output_cost_per_million = parse_opt_f(value)?,
        "policy.filesystem_read" => cfg.policy.filesystem_read = value.into(),
        "policy.filesystem_write" => cfg.policy.filesystem_write = value.into(),
        "policy.process" => cfg.policy.process = value.into(),
        "policy.network" => cfg.policy.network = value.into(),
        "policy.git_write" => cfg.policy.git_write = value.into(),
        "policy.delete" => cfg.policy.delete = value.into(),
        "update.channel" => cfg.update.channel = value.into(),
        "update.policy" => cfg.update.policy = value.into(),
        "update.check_on_startup" => cfg.update.check_on_startup = parse_bool(value)?,
        "skill_registry_url" => cfg.skill_registry_url = value.into(),
        "workspace" => cfg.workspace = value.into(),
        other => anyhow::bail!("unknown config key {} (try: axiom config list)", other),
    }
    save_config(cfg)?;
    println!("{} = {}", key, value);
    Ok(())
}

fn parse_bool(v: &str) -> Result<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" | "" => Ok(false),
        _ => anyhow::bail!("expected true/false, got {}", v),
    }
}

fn parse_opt_f(v: &str) -> Result<Option<f64>> {
    if v.is_empty() || v == "none" {
        return Ok(None);
    }
    Ok(Some(v.parse().context("expected a number")?))
}

fn parse_u64_or_zero(v: &str) -> Result<u64> {
    if v.is_empty() {
        return Ok(0);
    }
    v.parse().context("expected a number")
}

pub fn proof_list() -> Result<()> {
    let proofs = axiom_core::proof::list_proofs()?;
    if proofs.is_empty() {
        println!("no proofs recorded yet");
        return Ok(());
    }
    for p in proofs.iter().take(30) {
        println!("{}", p.display());
    }
    Ok(())
}

fn resolve_proof(which: &str) -> Result<std::path::PathBuf> {
    let proofs = axiom_core::proof::list_proofs()?;
    if which == "latest" || which.is_empty() {
        return proofs.into_iter().next().context("no proofs recorded");
    }
    let direct = axiom_core::proof::proofs_dir().join(which);
    if direct.exists() {
        return Ok(direct);
    }
    proofs
        .into_iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.contains(which))
                .unwrap_or(false)
        })
        .context("proof not found")
}

pub fn proof_show(which: &str, format: &str) -> Result<()> {
    let path = resolve_proof(which)?;
    if format == "markdown" {
        let md = path.with_extension("md");
        if md.exists() {
            println!("{}", std::fs::read_to_string(md)?);
            return Ok(());
        }
    }
    println!("{}", axiom_core::proof::proof_body(&path)?);
    Ok(())
}

pub fn proof_clean(older_than_days: u64) -> Result<()> {
    let removed = axiom_core::proof::clean_old_proofs(older_than_days)?;
    println!(
        "removed {} proof file(s) older than {} days",
        removed, older_than_days
    );
    Ok(())
}

pub fn skills_list(cfg: &Config) -> String {
    let skills = axiom_core::skills::all_skills(&cfg.disabled_skills);
    let mut s = String::from("Skills:\n\n");
    for sk in &skills {
        s.push_str(&format!(
            "  {:<20} {:<4} {:<10} {}\n",
            sk.id,
            if sk.enabled { "on" } else { "off" },
            sk.version,
            sk.description
        ));
    }
    s
}

pub async fn skills_search(cfg: &Config, query: &str) -> Result<()> {
    let entries = axiom_core::skills::fetch_registry(&cfg.skill_registry_url).await?;
    let q = query.to_ascii_lowercase();
    let mut shown = 0;
    for e in &entries {
        if q.is_empty()
            || e.id.to_ascii_lowercase().contains(&q)
            || e.description.to_ascii_lowercase().contains(&q)
        {
            println!("{:<24} {:<10} {}", e.id, e.version, e.description);
            shown += 1;
        }
    }
    if shown == 0 {
        println!("no skills matched");
    }
    Ok(())
}

pub async fn skills_install(cfg: &Config, id: &str) -> Result<()> {
    let installed = axiom_core::skills::install_skill(&cfg.skill_registry_url, id).await?;
    println!("installed skill {}", installed);
    Ok(())
}

pub fn skills_set_enabled(cfg: &mut Config, id: &str, enabled: bool) -> Result<()> {
    let path = axiom_core::skills::skills_dir().join(format!("{}.toml", id.replace('/', "_")));
    if path.exists() {
        axiom_core::skills::set_skill_enabled(id, enabled)?;
        println!(
            "skill {} {}",
            id,
            if enabled { "enabled" } else { "disabled" }
        );
        return Ok(());
    }
    if enabled {
        cfg.disabled_skills.retain(|d| d != id);
    } else if !cfg.disabled_skills.iter().any(|d| d == id) {
        cfg.disabled_skills.push(id.to_string());
    }
    save_config(cfg)?;
    println!(
        "skill {} {}",
        id,
        if enabled { "enabled" } else { "disabled" }
    );
    Ok(())
}

pub fn mcp_list(cfg: &Config) -> String {
    let mut s = String::from("MCP servers:\n\n");
    if cfg.mcp_servers.is_empty() {
        s.push_str("  (none configured — add [[mcp_servers]] to config.toml)\n");
        return s;
    }
    for server in &cfg.mcp_servers {
        s.push_str(&format!(
            "  {:<20} {:<6} {} {}\n",
            server.name,
            if server.enabled { "on" } else { "off" },
            server.command,
            server.args.join(" ")
        ));
    }
    s
}

pub async fn mcp_tools(cfg: &Config) -> Result<()> {
    let (pool, warnings) = axiom_core::mcp::McpPool::connect_all(cfg).await;
    for w in &warnings {
        eprintln!("warning: {}", w);
    }
    let mut any = false;
    for (name, tools) in pool.list_tools().await {
        any = true;
        println!("{}:", name);
        for t in &tools {
            println!(
                "  {} — {}",
                t.get("name").and_then(|v| v.as_str()).unwrap_or("?"),
                t.get("description").and_then(|v| v.as_str()).unwrap_or("")
            );
        }
    }
    if !any {
        println!("no MCP servers connected");
    }
    Ok(())
}

pub fn update_status(cfg: &Config) -> String {
    let state = axiom_core::update::load_state();
    format!(
        "Update\n  current: {}\n  channel: {}\n  policy: {}\n  last checked: {}\n  last seen: {}\n  platform: {} ({})",
        axiom_core::VERSION,
        cfg.update.channel,
        cfg.update.policy,
        if state.last_checked.is_empty() { "never".into() } else { state.last_checked },
        if state.last_seen_version.is_empty() { "-".into() } else { state.last_seen_version },
        axiom_core::update::platform_label(),
        axiom_core::update::arch_label(),
    )
}

pub async fn update_check(cfg: &Config) -> Result<axiom_core::update::UpdateInfo> {
    axiom_core::update::check_for_update(axiom_core::VERSION, &cfg.update.channel).await
}

pub fn completions(shell: &str) -> String {
    let subs = "chat run code sessions provider providers models model config doctor proof cost skills skill mcp update init auth onboarding completions";
    match shell.to_ascii_lowercase().as_str() {
        "bash" => format!("# bash completion for axiom\n_axiom() {{\n  local cur=${{COMP_WORDS[COMP_CWORD]}}\n  COMPREPLY=( $(compgen -W \"{} --help --version\" -- \"$cur\") )\n}}\ncomplete -F _axiom axiom\n", subs),
        "zsh" => format!("#compdef axiom\n_axiom() {{\n  local -a opts=({})\n  compadd -- $opts\n}}\n_axiom\n", subs.split_whitespace().map(|s| format!("'{}'", s)).collect::<Vec<_>>().join(" ")),
        "fish" => subs.split_whitespace().map(|s| format!("complete -c axiom -n \"__fish_use_subcommand\" -a {}\n", s)).collect::<String>(),
        "powershell" => format!("Register-ArgumentCompleter -CommandName axiom -ScriptBlock {{ param($wordToComplete) @({}) | Where-Object {{ $_ -like \"$wordToComplete*\" }} }}\n", subs.split_whitespace().map(|s| format!("'{}'", s)).collect::<Vec<_>>().join(",")),
        other => format!("unknown shell {} (bash|zsh|fish|powershell)", other),
    }
}

pub fn init_workspace(workspace: &std::path::Path) -> Result<()> {
    std::fs::create_dir_all(workspace)?;
    let instructions = workspace.join("AXIOM.md");
    if !instructions.exists() {
        std::fs::write(&instructions, "# Axiom instructions\n\nProject conventions Axiom should follow:\n\n- (add your build/test/format commands here)\n- (add style rules here)\n")?;
        println!("created {}", instructions.display());
    } else {
        println!("{} already exists", instructions.display());
    }
    let ignore = workspace.join(".axiomignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "target/\nnode_modules/\ndist/\n*.log\n")?;
        println!("created {}", ignore.display());
    }
    Ok(())
}

pub fn auth_status(cfg: &Config) -> String {
    let mut s = String::from("Auth status:\n\n");
    for (id, p) in &cfg.providers {
        s.push_str(&format!("  {:<16} key: {}\n", id, key_source(id, p)));
    }
    if cfg.providers.is_empty() {
        s.push_str("  (no providers configured)\n");
    }
    s
}

pub fn auth_login(provider_id: &str) -> Result<()> {
    eprint!("Paste API key for {} (hidden): ", provider_id);
    let secret = rpassword::prompt_password("")?;
    if secret.trim().is_empty() {
        anyhow::bail!("empty key");
    }
    if store_key(provider_id, secret.trim()) {
        println!("saved to OS keychain");
    } else {
        anyhow::bail!("keychain unavailable on this system; set the provider env var instead");
    }
    Ok(())
}

pub fn auth_logout(provider_id: &str) {
    delete_key(provider_id);
    println!(
        "removed stored key for {} (env vars are unaffected)",
        provider_id
    );
}

pub async fn draft_commit(
    runtime: &mut ChatRuntime,
    approver: Arc<dyn axiom_core::tools::Approver>,
) -> Result<String> {
    eprintln!("drafting commit message from the current diff...");
    let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let prompt = "Write exactly one git commit subject line (max 72 chars) for the current uncommitted changes. Output only the subject line, no quotes, no preamble.";
    let fut = runtime.execute_turn(
        prompt,
        Mode::Plan,
        false,
        false,
        Some(approver.clone()),
        tx,
        cancel,
    );
    let drain = async { while rx.recv().await.is_some() {} };
    let (outcome, _) = tokio::join!(fut, drain);
    let outcome = outcome?;
    let message = outcome
        .final_text
        .lines()
        .map(|l| l.trim().trim_matches(|c| c == '"' || c == '`' || c == '\''))
        .find(|l| !l.is_empty())
        .unwrap_or("chore: update code")
        .to_string();
    let decision = approver
        .approve(axiom_core::tools::ApprovalRequest {
            tool: "git_commit".into(),
            summary: format!("git commit -m \"{}\" (after git add -A)", message),
            effect: "git_write",
            diff: Some(axiom_core::context::cap_chars(
                &crate::chatcmd::git_diff_text(&runtime.workspace),
                2000,
            )),
            path: None,
        })
        .await;
    if decision == axiom_core::tools::ApprovalDecision::Deny {
        return Ok("commit cancelled".into());
    }
    let add = std::process::Command::new("git")
        .args(["add", "-A"])
        .current_dir(&runtime.workspace)
        .output()?;
    if !add.status.success() {
        anyhow::bail!("git add failed: {}", String::from_utf8_lossy(&add.stderr));
    }
    let commit = std::process::Command::new("git")
        .args(["commit", "-m", &message])
        .current_dir(&runtime.workspace)
        .output()?;
    if commit.status.success() {
        Ok(format!(
            "committed: {}\n{}",
            message,
            String::from_utf8_lossy(&commit.stdout).trim()
        ))
    } else {
        Ok(format!(
            "commit failed: {}",
            String::from_utf8_lossy(&commit.stderr).trim()
        ))
    }
}

mod chatcmd;
mod commands;
mod headless;
mod inline;
mod onboarding;
mod runtime;
mod themes;
mod tui;

use anyhow::{Context, Result};
use axiom_core::config::{
    ensure_dirs, load_config, presets, profile_from_preset, resolve_workspace,
};
use axiom_core::types::Mode;
use clap::{Parser, Subcommand};
use std::io::IsTerminal;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "axiom", version, about = "Axiom — a terminal coding agent")]
struct Args {
    #[arg(
        long,
        global = true,
        help = "Run inline instead of the full-screen TUI"
    )]
    inline: bool,
    #[arg(long, global = true, help = "Workspace directory")]
    workspace: Option<PathBuf>,
    #[arg(long, global = true, help = "Provider id")]
    provider: Option<String>,
    #[arg(long, global = true, help = "Model id")]
    model: Option<String>,
    #[arg(long, global = true, help = "Start in plan mode")]
    plan: bool,
    #[arg(long, global = true, help = "Auto-approve tool approvals")]
    yes: bool,
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    #[command(about = "Open interactive chat (default)")]
    Chat {
        #[arg(long, help = "Resume a previous session by id")]
        resume: Option<String>,
    },
    #[command(about = "Run one prompt non-interactively")]
    Run {
        #[arg(required = true, help = "Prompt text")]
        prompt: Vec<String>,
        #[arg(long, help = "Disable tools")]
        no_tools: bool,
        #[arg(long, help = "Do not record a proof")]
        no_proof: bool,
        #[arg(long, help = "Output as one JSON object")]
        json: bool,
        #[arg(long, help = "Stream JSON events")]
        stream_json: bool,
        #[arg(long, help = "Resume a session by id")]
        resume: Option<String>,
    },
    #[command(about = "Coding assistant: scan, plan, apply, or test")]
    Code {
        #[arg(help = "Task prompt")]
        prompt: Option<String>,
        #[arg(long, help = "Print a workspace scan and exit")]
        scan: bool,
        #[arg(long, help = "Produce a plan only (no writes)")]
        plan_only: bool,
        #[arg(long, help = "Plan and apply with tools")]
        apply: bool,
        #[arg(long, help = "Run the detected test command and exit")]
        test: bool,
    },
    #[command(about = "Manage saved sessions")]
    Sessions {
        #[command(subcommand)]
        action: SessionsAction,
    },
    #[command(about = "Manage model providers")]
    Provider {
        #[command(subcommand)]
        action: ProviderAction,
    },
    #[command(about = "List and select models")]
    Models {
        #[command(subcommand)]
        action: ModelsAction,
    },
    #[command(about = "Inspect and edit configuration")]
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    #[command(about = "Run diagnostics")]
    Doctor {
        #[arg(long, help = "Output JSON")]
        json: bool,
    },
    #[command(about = "Inspect proof reports")]
    Proof {
        #[command(subcommand)]
        action: ProofAction,
    },
    #[command(about = "Show token and cost usage")]
    Cost,
    #[command(about = "Manage skills")]
    Skills {
        #[command(subcommand)]
        action: SkillsAction,
    },
    #[command(about = "Model Context Protocol tools")]
    Mcp {
        #[command(subcommand)]
        action: McpAction,
    },
    #[command(about = "Self-update management (DemonZ)")]
    Update {
        #[command(subcommand)]
        action: UpdateAction,
    },
    #[command(about = "Scaffold AXIOM.md and .axiomignore")]
    Init {
        #[arg(long, help = "Workspace directory")]
        workspace: Option<PathBuf>,
    },
    #[command(about = "Manage stored API keys")]
    Auth {
        #[command(subcommand)]
        action: AuthAction,
    },
    #[command(about = "Interactive or scripted setup")]
    Onboarding {
        #[arg(
            long,
            help = "Provider preset id (openai, anthropic, gemini, openrouter, groq, cloudflare, ollama, mock, ...)"
        )]
        provider: Option<String>,
        #[arg(long, help = "Model id")]
        model: Option<String>,
        #[arg(long, help = "Base URL override")]
        base_url: Option<String>,
        #[arg(long, help = "Env var holding the API key")]
        key_env: Option<String>,
        #[arg(long, help = "Workspace directory")]
        workspace: Option<PathBuf>,
        #[arg(long, help = "Skip prompts")]
        non_interactive: bool,
        #[arg(long, help = "Accept defaults")]
        yes: bool,
    },
    #[command(about = "Print shell completions")]
    Completions {
        #[arg(help = "bash, zsh, fish, or powershell")]
        shell: String,
    },
}

#[derive(Subcommand)]
enum SessionsAction {
    #[command(about = "List sessions")]
    List,
    #[command(about = "Delete a session")]
    Delete { id: String },
}

#[derive(Subcommand)]
enum ProviderAction {
    #[command(about = "List configured providers")]
    List,
    #[command(about = "List provider presets you can add")]
    ListPresets,
    #[command(about = "Switch the active provider")]
    Use { id: String },
    #[command(about = "Add a provider from a preset")]
    Add {
        preset: String,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        key_env: Option<String>,
    },
    #[command(about = "Remove a provider profile")]
    Remove { id: String },
}

#[derive(Subcommand)]
enum ModelsAction {
    #[command(about = "List models from a provider catalog")]
    List {
        #[arg(long, help = "Provider id (default: active)")]
        provider: Option<String>,
        #[arg(long, help = "Substring filter")]
        filter: Option<String>,
    },
    #[command(about = "Set the active model (accepts provider/model)")]
    Use { value: String },
}

#[derive(Subcommand)]
enum ConfigAction {
    #[command(about = "Print the full config")]
    List,
    #[command(about = "Print one config value")]
    Get { key: String },
    #[command(about = "Set one config value")]
    Set { key: String, value: String },
    #[command(about = "Print the config file path")]
    Path,
    #[command(about = "Open the config in $EDITOR")]
    Edit,
}

#[derive(Subcommand)]
enum ProofAction {
    #[command(about = "List proof reports")]
    List,
    #[command(about = "Show a proof report (id or 'latest')")]
    Show { id: String },
    #[command(about = "Export a proof as markdown")]
    Export { id: String },
    #[command(about = "Delete old proofs")]
    Clean {
        #[arg(long, default_value = "30", help = "Delete proofs older than N days")]
        older_than: u64,
    },
}

#[derive(Subcommand)]
enum SkillsAction {
    #[command(about = "List installed and built-in skills")]
    List,
    #[command(about = "Search the skill registry")]
    Search { query: String },
    #[command(about = "Install a skill from the registry")]
    Install { id: String },
    #[command(about = "Check registry for skill updates")]
    Update,
    #[command(about = "Enable a skill")]
    Enable { id: String },
    #[command(about = "Disable a skill")]
    Disable { id: String },
}

#[derive(Subcommand)]
enum McpAction {
    #[command(about = "List configured MCP servers")]
    List,
    #[command(about = "Connect and list MCP tools")]
    Tools,
    #[command(about = "Serve Axiom tools over MCP stdio")]
    Serve {
        #[arg(long, help = "Only expose read-only tools")]
        read_only: bool,
        #[arg(long, help = "Workspace directory")]
        workspace: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum UpdateAction {
    #[command(about = "Show update status")]
    Status,
    #[command(about = "Check DemonZ for a newer version")]
    Check,
    #[command(about = "Download and install the latest version")]
    Install,
    #[command(about = "Restore the previous binary")]
    Rollback,
    #[command(about = "Set release channel (stable or nightly)")]
    SetChannel { channel: String },
    #[command(about = "Set update policy (notify or off)")]
    SetPolicy { policy: String },
}

#[derive(Subcommand)]
enum AuthAction {
    #[command(about = "Show where each provider key comes from")]
    Status,
    #[command(about = "Store an API key in the OS keychain")]
    Login { provider: String },
    #[command(about = "Remove a keychain-stored key")]
    Logout { provider: String },
}

struct CommonOpts {
    inline: bool,
    workspace: Option<PathBuf>,
    provider: Option<String>,
    model: Option<String>,
    plan: bool,
    yes: bool,
}

#[tokio::main]
async fn main() {
    let code = match run().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {:#}", e);
            1
        }
    };
    std::process::exit(code);
}

async fn run() -> Result<i32> {
    let args = Args::parse();
    ensure_dirs()?;
    let common = CommonOpts {
        inline: args.inline,
        workspace: args.workspace.clone(),
        provider: args.provider.clone(),
        model: args.model.clone(),
        plan: args.plan,
        yes: args.yes,
    };
    match args.command {
        None => start_chat(&common, None).await,
        Some(Commands::Chat { resume }) => start_chat(&common, resume).await,
        Some(Commands::Run {
            prompt,
            no_tools,
            no_proof,
            json,
            stream_json,
            resume,
        }) => {
            let text = prompt.join(" ");
            let mut rt = build_runtime(&common, resume.as_deref(), false).await?;
            let fmt = if stream_json {
                headless::OutFormat::StreamJson
            } else if json {
                headless::OutFormat::Json
            } else {
                headless::OutFormat::Text
            };
            let mode = if common.plan { Mode::Plan } else { Mode::Build };
            headless::run_headless(&mut rt, &text, mode, !no_tools, common.yes, no_proof, fmt).await
        }
        Some(Commands::Code {
            prompt,
            scan,
            plan_only,
            apply,
            test,
        }) => {
            let mut cfg = load_config()?;
            let workspace = resolve_workspace(&cfg, common.workspace.as_deref());
            if scan {
                println!("{}", axiom_core::context::project_snapshot(&workspace));
                return Ok(0);
            }
            if test {
                match axiom_core::context::detect_test_command(&workspace) {
                    Some(cmd) => {
                        println!("running: {}", cmd);
                        let (ok, out) = axiom_core::context::run_test_command(
                            &workspace,
                            &cmd,
                            cfg.agent.shell_timeout_secs.max(300),
                        )
                        .await?;
                        println!("{}", out);
                        return Ok(if ok { 0 } else { 1 });
                    }
                    None => {
                        println!("no test command detected for this workspace");
                        return Ok(1);
                    }
                }
            }
            match prompt {
                Some(text) => {
                    let mut rt = build_runtime(&common, None, false).await?;
                    let mode = if plan_only || !apply {
                        Mode::Plan
                    } else {
                        Mode::Build
                    };
                    let mode = if apply { Mode::Build } else { mode };
                    headless::run_headless(
                        &mut rt,
                        &text,
                        mode,
                        true,
                        common.yes,
                        false,
                        headless::OutFormat::Text,
                    )
                    .await
                }
                None => {
                    let _ = &mut cfg;
                    start_chat(&common, None).await
                }
            }
        }
        Some(Commands::Sessions { action }) => {
            match action {
                SessionsAction::List => {
                    let list = axiom_core::session::list_sessions()?;
                    if list.is_empty() {
                        println!("no saved sessions");
                    } else {
                        for s in list {
                            println!(
                                "{}\t{} turns={}\t[{} {}]\t{}",
                                s.id, s.updated_at, s.turns, s.provider, s.model, s.title
                            );
                        }
                    }
                }
                SessionsAction::Delete { id } => {
                    if axiom_core::session::delete_session(&id)? {
                        println!("deleted session {}", id);
                    } else {
                        println!("session {} not found", id);
                    }
                }
            }
            Ok(0)
        }
        Some(Commands::Provider { action }) => {
            let mut cfg = load_config()?;
            match action {
                ProviderAction::List => println!("{}", commands::providers_list(&cfg)),
                ProviderAction::ListPresets => println!("{}", commands::providers_list_presets()),
                ProviderAction::Use { id } => {
                    if !cfg.providers.contains_key(&id) {
                        anyhow::bail!("unknown provider {} (see: axiom provider list)", id);
                    }
                    cfg.active_provider = id.clone();
                    axiom_core::config::save_config(&cfg)?;
                    println!("active provider: {}", id);
                }
                ProviderAction::Add {
                    preset,
                    base_url,
                    model,
                    key_env,
                } => {
                    commands::providers_add(&mut cfg, &preset, base_url, model, key_env)?;
                }
                ProviderAction::Remove { id } => {
                    cfg.providers.remove(&id);
                    if cfg.active_provider == id {
                        cfg.active_provider =
                            cfg.providers.keys().next().cloned().unwrap_or_default();
                    }
                    axiom_core::config::save_config(&cfg)?;
                    println!("removed provider {}", id);
                }
            }
            Ok(0)
        }
        Some(Commands::Models { action }) => {
            let mut cfg = load_config()?;
            match action {
                ModelsAction::List { provider, filter } => {
                    commands::models_list(&cfg, provider, filter).await?
                }
                ModelsAction::Use { value } => commands::models_use(&mut cfg, &value)?,
            }
            Ok(0)
        }
        Some(Commands::Config { action }) => {
            let mut cfg = load_config()?;
            match action {
                ConfigAction::List => commands::config_list(&cfg)?,
                ConfigAction::Get { key } => println!("{}", commands::config_get(&cfg, &key)?),
                ConfigAction::Set { key, value } => commands::config_set(&mut cfg, &key, &value)?,
                ConfigAction::Path => println!("{}", axiom_core::config::config_path().display()),
                ConfigAction::Edit => {
                    let path = axiom_core::config::config_path();
                    let editor = std::env::var("EDITOR").unwrap_or_else(|_| {
                        if cfg!(windows) {
                            "notepad".into()
                        } else {
                            "vi".into()
                        }
                    });
                    let status = std::process::Command::new(&editor)
                        .arg(&path)
                        .status()
                        .context("launching editor")?;
                    if !status.success() {
                        anyhow::bail!("editor exited with {}", status);
                    }
                }
            }
            Ok(0)
        }
        Some(Commands::Doctor { json }) => {
            let cfg = load_config()?;
            let workspace = resolve_workspace(&cfg, common.workspace.as_deref());
            let pid = if cfg.active_provider.is_empty() {
                "none".into()
            } else {
                cfg.active_provider.clone()
            };
            if json {
                println!("{}", commands::doctor_json(&cfg, &workspace, &pid)?);
            } else {
                let mut text = String::from("Axiom doctor\n\n");
                for c in commands::doctor_checks(&cfg, &workspace, &pid) {
                    text.push_str(&format!(
                        "  [{:<4}] {:<24} {}\n",
                        c.status, c.name, c.detail
                    ));
                }
                println!("{}", text);
            }
            Ok(0)
        }
        Some(Commands::Proof { action }) => {
            match action {
                ProofAction::List => commands::proof_list()?,
                ProofAction::Show { id } => commands::proof_show(&id, "json")?,
                ProofAction::Export { id } => commands::proof_show(&id, "markdown")?,
                ProofAction::Clean { older_than } => commands::proof_clean(older_than)?,
            }
            Ok(0)
        }
        Some(Commands::Cost) => {
            let cfg = load_config()?;
            println!("{}", commands::cost_text_from(&cfg, None, 0.0));
            Ok(0)
        }
        Some(Commands::Skills { action }) => {
            let mut cfg = load_config()?;
            match action {
                SkillsAction::List => println!("{}", commands::skills_list(&cfg)),
                SkillsAction::Search { query } => commands::skills_search(&cfg, &query).await?,
                SkillsAction::Install { id } => commands::skills_install(&cfg, &id).await?,
                SkillsAction::Update => {
                    let entries =
                        axiom_core::skills::fetch_registry(&cfg.skill_registry_url).await?;
                    let local = axiom_core::skills::load_local_skills();
                    let mut updates = 0;
                    for e in &entries {
                        if let Some(l) = local.iter().find(|x| x.id == e.id) {
                            if !e.version.is_empty() && e.version != l.version {
                                println!(
                                    "update available: {} {} -> {}",
                                    e.id, l.version, e.version
                                );
                                updates += 1;
                            }
                        }
                    }
                    if updates == 0 {
                        println!(
                            "all installed skills are up to date ({} registry entries)",
                            entries.len()
                        );
                    }
                }
                SkillsAction::Enable { id } => commands::skills_set_enabled(&mut cfg, &id, true)?,
                SkillsAction::Disable { id } => commands::skills_set_enabled(&mut cfg, &id, false)?,
            }
            Ok(0)
        }
        Some(Commands::Mcp { action }) => {
            let cfg = load_config()?;
            match action {
                McpAction::List => println!("{}", commands::mcp_list(&cfg)),
                McpAction::Tools => commands::mcp_tools(&cfg).await?,
                McpAction::Serve {
                    read_only,
                    workspace,
                } => {
                    let ws = resolve_workspace(
                        &cfg,
                        workspace.as_deref().or(common.workspace.as_deref()),
                    );
                    return axiom_core::mcp::serve_stdio(
                        ws,
                        cfg.policy.clone(),
                        read_only,
                        common.yes,
                    )
                    .await
                    .map(|_| 0);
                }
            }
            Ok(0)
        }
        Some(Commands::Update { action }) => {
            let mut cfg = load_config()?;
            match action {
                UpdateAction::Status => println!("{}", commands::update_status(&cfg)),
                UpdateAction::Check => match commands::update_check(&cfg).await {
                    Ok(info) => {
                        if info.update_available {
                            println!(
                                "update available: {} -> {}",
                                axiom_core::VERSION,
                                info.latest_version
                            );
                            println!("run `axiom update install` to upgrade");
                        } else {
                            println!(
                                "axiom {} is up to date (channel {})",
                                axiom_core::VERSION,
                                cfg.update.channel
                            );
                        }
                    }
                    Err(e) => eprintln!("update check failed: {} (offline?)", e),
                },
                UpdateAction::Install => {
                    let info = commands::update_check(&cfg).await?;
                    if !info.update_available {
                        println!("already up to date ({})", axiom_core::VERSION);
                    } else {
                        println!("updating to {} ...", info.latest_version);
                        println!("{}", axiom_core::update::download_and_install(&info).await?);
                    }
                }
                UpdateAction::Rollback => println!("{}", axiom_core::update::rollback()?),
                UpdateAction::SetChannel { channel } => {
                    cfg.update.channel = channel.clone();
                    axiom_core::config::save_config(&cfg)?;
                    println!("update channel: {}", channel);
                }
                UpdateAction::SetPolicy { policy } => {
                    cfg.update.policy = policy.clone();
                    axiom_core::config::save_config(&cfg)?;
                    println!("update policy: {}", policy);
                }
            }
            Ok(0)
        }
        Some(Commands::Init { workspace }) => {
            let cfg = load_config()?;
            let ws = resolve_workspace(&cfg, workspace.as_deref().or(common.workspace.as_deref()));
            commands::init_workspace(&ws)?;
            Ok(0)
        }
        Some(Commands::Auth { action }) => {
            let cfg = load_config()?;
            match action {
                AuthAction::Status => println!("{}", commands::auth_status(&cfg)),
                AuthAction::Login { provider } => commands::auth_login(&provider)?,
                AuthAction::Logout { provider } => commands::auth_logout(&provider),
            }
            Ok(0)
        }
        Some(Commands::Onboarding {
            provider,
            model,
            base_url,
            key_env,
            workspace,
            non_interactive,
            yes: _,
        }) => {
            onboarding::run_onboarding(onboarding::OnboardOptions {
                provider,
                model,
                base_url,
                key_env,
                workspace,
                non_interactive,
            })
            .await?;
            Ok(0)
        }
        Some(Commands::Completions { shell }) => {
            println!("{}", commands::completions(&shell));
            Ok(0)
        }
    }
}

async fn ensure_configured(
    cfg: &mut axiom_core::config::Config,
    opts: &CommonOpts,
) -> Result<String> {
    if let Some(pid) = &opts.provider {
        if !cfg.providers.contains_key(pid) {
            if let Some(preset) = presets()
                .into_iter()
                .find(|p| p.id == pid.to_ascii_lowercase())
            {
                let profile = profile_from_preset(&preset);
                cfg.providers.insert(pid.clone(), profile);
                cfg.active_provider = pid.clone();
                axiom_core::config::save_config(cfg)?;
            } else {
                anyhow::bail!(
                    "unknown provider {} (see: axiom provider list-presets)",
                    pid
                );
            }
        }
        cfg.active_provider = pid.clone();
        return Ok(pid.clone());
    }
    if cfg.providers.is_empty() && onboarding::auto_configure_from_env(cfg) {
        if cfg.workspace.is_empty() {
            cfg.workspace = std::env::current_dir()?.display().to_string();
        }
        axiom_core::config::save_config(cfg)?;
        if !cfg.active_provider.is_empty() {
            return Ok(cfg.active_provider.clone());
        }
    }
    if cfg.providers.is_empty() && std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
    {
        onboarding::run_onboarding(onboarding::OnboardOptions {
            provider: None,
            model: opts.model.clone(),
            base_url: None,
            key_env: None,
            workspace: opts.workspace.clone(),
            non_interactive: false,
        })
        .await?;
        *cfg = load_config()?;
    }
    if cfg.providers.is_empty() {
        anyhow::bail!("no provider configured. Run `axiom onboarding`, set an API key env var (e.g. OPENAI_API_KEY), or use --provider mock for offline demos.");
    }
    if cfg.active_provider.is_empty() || !cfg.providers.contains_key(&cfg.active_provider) {
        cfg.active_provider = cfg.providers.keys().next().cloned().unwrap_or_default();
    }
    Ok(cfg.active_provider.clone())
}

async fn build_runtime(
    opts: &CommonOpts,
    resume: Option<&str>,
    allow_mock_fallback: bool,
) -> Result<runtime::ChatRuntime> {
    let mut cfg = load_config()?;
    let pid = ensure_configured(&mut cfg, opts).await?;
    if let Some(model) = &opts.model {
        if let Some(p) = cfg.providers.get_mut(&pid) {
            p.model = model.clone();
        }
        axiom_core::config::save_config(&cfg).ok();
    }
    if opts.workspace.is_none()
        && !cfg.workspace.is_empty()
        && !std::path::Path::new(&cfg.workspace).exists()
    {
        eprintln!(
            "warning: configured workspace {} does not exist; using the current directory (fix with: axiom config set workspace <path>)",
            cfg.workspace
        );
    }
    let workspace = resolve_workspace(&cfg, opts.workspace.as_deref());
    let profile = cfg
        .providers
        .get(&pid)
        .cloned()
        .context("active provider missing")?;
    let session = runtime::load_or_create_session(&cfg, &workspace, &pid, &profile.model, resume)?;
    let key_missing = axiom_core::creds::key_required(&profile)
        && axiom_core::creds::resolve_key(&pid, &profile).is_none();
    let mut rt = if allow_mock_fallback && opts.provider.is_none() && key_missing {
        let env_name = profile.api_key_env.clone().unwrap_or_else(|| {
            format!(
                "AXIOM_{}_API_KEY",
                pid.to_ascii_uppercase().replace('-', "_")
            )
        });
        eprintln!(
            "warning: no API key found for provider '{}'. Set ${} in your environment or store one with `axiom auth login {}` (saved in your OS keychain).",
            pid, env_name, pid
        );
        eprintln!(
            "warning: starting this session with the offline mock provider. Add a key with /key, then switch with /provider."
        );
        let mock_preset = presets()
            .into_iter()
            .find(|p| p.id == "mock")
            .expect("mock preset exists");
        let mock_profile = profile_from_preset(&mock_preset);
        let mut fallback_session = session.clone();
        fallback_session.provider = "mock".into();
        fallback_session.model = mock_profile.model.clone();
        runtime::ChatRuntime::new(
            cfg,
            workspace,
            "mock".to_string(),
            mock_profile,
            fallback_session,
        )?
    } else {
        runtime::ChatRuntime::new(cfg, workspace, pid, profile, session)?
    };
    if opts.plan {
        rt.session.mode = Mode::Plan;
    }
    rt.connect_mcp().await;
    for w in &rt.mcp_warnings {
        eprintln!("warning: {}", w);
    }
    Ok(rt)
}

async fn start_chat(opts: &CommonOpts, resume: Option<String>) -> Result<i32> {
    let mut rt = build_runtime(opts, resume.as_deref(), true).await?;
    let use_inline = opts.inline
        || std::env::var("AXIOM_TUI")
            .map(|v| v == "0")
            .unwrap_or(false)
        || std::env::var("AXIOM_INLINE")
            .map(|v| v == "1")
            .unwrap_or(false)
        || !std::io::stdout().is_terminal()
        || rt.cfg.ui.inline;
    if rt.cfg.update.check_on_startup && rt.cfg.update.policy != "off" {
        let channel = rt.cfg.update.channel.clone();
        if use_inline {
            tokio::spawn(async move {
                if let Ok(info) =
                    axiom_core::update::check_for_update(axiom_core::VERSION, &channel).await
                {
                    if info.update_available {
                        eprintln!(
                            "[axiom] update available: {} — run /update in chat or `axiom update install`",
                            info.latest_version
                        );
                    }
                }
            });
        } else {
            let slot = rt.pending_update.clone();
            tokio::spawn(async move {
                if let Ok(info) =
                    axiom_core::update::check_for_update(axiom_core::VERSION, &channel).await
                {
                    if info.update_available {
                        if let Ok(mut guard) = slot.lock() {
                            *guard = Some(info.latest_version.clone());
                        }
                    }
                }
            });
        }
    }
    if use_inline {
        inline::run_inline(&mut rt, opts.yes).await
    } else {
        tui::run_tui(rt, opts.yes).await
    }
}

pub(crate) fn compact_json(v: &serde_json::Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 160 {
        format!("{}…", s.chars().take(160).collect::<String>())
    } else {
        s
    }
}

pub(crate) fn preview_lines(text: &str, max: usize) -> String {
    text.lines().take(max).collect::<Vec<_>>().join("\n")
}

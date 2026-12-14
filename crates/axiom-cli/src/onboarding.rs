use anyhow::{Context, Result};
use axiom_core::config::{
    axiom_home, ensure_dirs, load_config, presets, profile_from_preset, save_config, Preset,
};
use axiom_core::creds::store_key;
use axiom_core::llm::fetch_models;
use std::io::{BufRead, Write};
use std::path::PathBuf;

pub struct OnboardOptions {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub key_env: Option<String>,
    pub workspace: Option<PathBuf>,
    pub non_interactive: bool,
}

fn stdin_line(prompt: &str) -> String {
    eprint!("{}", prompt);
    let _ = std::io::stderr().flush();
    let mut s = String::new();
    let _ = std::io::stdin().lock().read_line(&mut s);
    s.trim().to_string()
}

fn pick_preset_interactive() -> Result<Preset> {
    let mut list = presets();
    eprintln!("\nAxiom setup — choose a provider:\n");
    for (i, p) in list.iter().enumerate() {
        let hint = if p.free_hint.is_empty() {
            String::new()
        } else {
            format!("  ({})", p.free_hint)
        };
        eprintln!(
            "  {:>2}. {:<28} {}{}",
            i + 1,
            p.label,
            p.default_model,
            hint
        );
    }
    loop {
        let answer = stdin_line("\nProvider number or id: ");
        if let Ok(n) = answer.parse::<usize>() {
            if n >= 1 && n <= list.len() {
                return Ok(list.remove(n - 1));
            }
        }
        if let Some(p) = list.iter().find(|p| p.id == answer.to_ascii_lowercase()) {
            return Ok(Preset {
                id: p.id,
                label: p.label,
                kind: p.kind,
                base_url: p.base_url,
                env_var: p.env_var,
                default_model: p.default_model,
                needs_key: p.needs_key,
                free_hint: p.free_hint,
            });
        }
        eprintln!("Please enter a number from the list.");
    }
}

async fn choose_model(
    preset: &Preset,
    profile: &mut axiom_core::config::ProviderProfile,
    key: Option<String>,
) -> Result<()> {
    match fetch_models(preset.id, profile, key).await {
        Ok(models) if !models.is_empty() => {
            eprintln!("\nAvailable models (first 40):");
            for (i, m) in models.iter().take(40).enumerate() {
                eprintln!("  {:>2}. {}", i + 1, m.id);
            }
            let answer = stdin_line("\nModel number, exact model id, or Enter for default: ");
            if answer.is_empty() {
                return Ok(());
            }
            if let Ok(n) = answer.parse::<usize>() {
                if n >= 1 && n <= models.len() {
                    profile.model = models[n - 1].id.clone();
                    return Ok(());
                }
            }
            profile.model = answer;
        }
        Ok(_) => {
            eprintln!(
                "No models returned; keeping default {}.",
                preset.default_model
            );
        }
        Err(e) => {
            eprintln!(
                "Could not fetch model catalog ({}); keeping default {}.",
                e, preset.default_model
            );
        }
    }
    Ok(())
}

async fn setup_one(
    preset: Preset,
    opts: &OnboardOptions,
    interactive: bool,
) -> Result<axiom_core::config::ProviderProfile> {
    let mut profile = profile_from_preset(&preset);
    if let Some(url) = &opts.base_url {
        profile.base_url = url.clone();
    }
    if let Some(env_name) = &opts.key_env {
        profile.api_key_env = Some(env_name.clone());
    }
    if let Some(m) = &opts.model {
        profile.model = m.clone();
    }
    let mut key_for_catalog: Option<String> = None;
    if preset.needs_key {
        let env_name = profile
            .api_key_env
            .clone()
            .unwrap_or_else(|| preset.env_var.to_string());
        let from_env = std::env::var(&env_name)
            .ok()
            .filter(|v| !v.trim().is_empty());
        if let Some(v) = from_env {
            key_for_catalog = Some(v);
            profile.api_key_env = Some(env_name);
        } else if interactive {
            eprintln!("\nPaste your {} key (hidden, stored in your OS keychain; Enter to skip and use env var {}):", preset.label, env_name);
            match rpassword::prompt_password("") {
                Ok(secret) if !secret.trim().is_empty() => {
                    if store_key(preset.id, secret.trim()) {
                        eprintln!("Saved to keychain.");
                    } else {
                        eprintln!(
                            "Keychain unavailable; set {} in your environment instead.",
                            env_name
                        );
                    }
                    key_for_catalog = Some(secret.trim().to_string());
                    profile.api_key_env = Some(env_name);
                }
                _ => {
                    profile.api_key_env = Some(env_name);
                }
            }
        } else {
            profile.api_key_env = Some(env_name);
        }
    }
    if interactive {
        if preset.needs_key || preset.id == "cloudflare" {
            let url_answer = stdin_line(&format!("Base URL [{}]: ", profile.base_url));
            if !url_answer.is_empty() {
                profile.base_url = url_answer;
            }
        }
        choose_model(&preset, &mut profile, key_for_catalog).await?;
    }
    Ok(profile)
}

pub async fn run_onboarding(opts: OnboardOptions) -> Result<()> {
    ensure_dirs()?;
    let mut cfg = load_config().unwrap_or_default();
    let interactive = !opts.non_interactive;
    let preset = match &opts.provider {
        Some(id) => presets()
            .into_iter()
            .find(|p| p.id == id.to_ascii_lowercase())
            .with_context(|| format!("unknown provider preset {}", id))?,
        None => {
            if interactive {
                pick_preset_interactive()?
            } else {
                presets().into_iter().find(|p| p.id == "mock").unwrap()
            }
        }
    };
    let profile = setup_one(preset, &opts, interactive).await?;
    let pid = opts.provider.clone().unwrap_or_else(|| {
        presets()
            .iter()
            .find(|p| p.default_model == profile.model)
            .map(|p| p.id.to_string())
            .unwrap_or_else(|| "custom".into())
    });
    cfg.providers.insert(pid.clone(), profile);
    cfg.active_provider = pid.clone();
    if let Some(ws) = &opts.workspace {
        cfg.workspace = ws.display().to_string();
    } else if !cfg.workspace.is_empty() {
    } else {
        cfg.workspace = std::env::current_dir()?.display().to_string();
    }
    if cfg.skill_registry_url.is_empty() {
        cfg.skill_registry_url =
            "https://raw.githubusercontent.com/NexaraAI/axiom-skills/main/registry.json".into();
    }
    save_config(&cfg)?;
    eprintln!(
        "Axiom configured: provider={} model={}",
        pid,
        cfg.providers
            .get(&pid)
            .map(|p| p.model.clone())
            .unwrap_or_default()
    );
    eprintln!("Config: {}", axiom_home().join("config.toml").display());
    eprintln!("Run `axiom` to start chatting.");
    Ok(())
}

pub fn auto_configure_from_env(cfg: &mut axiom_core::config::Config) -> bool {
    for preset in presets() {
        if preset.needs_key
            && !preset.env_var.is_empty()
            && std::env::var(preset.env_var)
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
        {
            let profile = profile_from_preset(&preset);
            if cfg.active_provider.is_empty() {
                cfg.active_provider = preset.id.into();
            }
            cfg.providers.entry(preset.id.into()).or_insert(profile);
            return true;
        }
    }
    false
}

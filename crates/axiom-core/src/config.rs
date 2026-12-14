use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    OpenAiCompat,
    Anthropic,
    Gemini,
    Ollama,
    Mock,
}

impl ProviderKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "openai_compat" | "openai_compatible" | "openai" | "openai-compatible" | "compat" => {
                Some(Self::OpenAiCompat)
            }
            "anthropic" => Some(Self::Anthropic),
            "gemini" | "google" => Some(Self::Gemini),
            "ollama" => Some(Self::Ollama),
            "mock" => Some(Self::Mock),
            _ => None,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            ProviderKind::OpenAiCompat => "openai_compat",
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::Gemini => "gemini",
            ProviderKind::Ollama => "ollama",
            ProviderKind::Mock => "mock",
        }
    }
}

fn default_provider_kind() -> ProviderKind {
    ProviderKind::OpenAiCompat
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderProfile {
    #[serde(default = "default_provider_kind")]
    pub kind: ProviderKind,
    #[serde(default)]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyConfig {
    #[serde(default = "d_allow")]
    pub filesystem_read: String,
    #[serde(default = "d_ask")]
    pub filesystem_write: String,
    #[serde(default = "d_ask")]
    pub process: String,
    #[serde(default = "d_ask")]
    pub network: String,
    #[serde(default = "d_ask")]
    pub git_write: String,
    #[serde(default = "d_deny")]
    pub delete: String,
}

fn d_allow() -> String {
    "allow".into()
}
fn d_ask() -> String {
    "ask".into()
}
fn d_deny() -> String {
    "deny".into()
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            filesystem_read: d_allow(),
            filesystem_write: d_ask(),
            process: d_ask(),
            network: d_ask(),
            git_write: d_ask(),
            delete: d_deny(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    #[serde(default = "d_max_steps")]
    pub max_steps: usize,
    #[serde(default = "d_max_context")]
    pub max_context_tokens: u64,
    #[serde(default)]
    pub max_cost_usd: Option<f64>,
    #[serde(default)]
    pub session_budget_usd: Option<f64>,
    #[serde(default)]
    pub monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub input_cost_per_million: Option<f64>,
    #[serde(default)]
    pub output_cost_per_million: Option<f64>,
    #[serde(default = "d_true")]
    pub lens_enabled: bool,
    #[serde(default = "d_true")]
    pub proof_enabled: bool,
    #[serde(default)]
    pub shell_timeout_secs: u64,
    #[serde(default)]
    pub tool_output_limit: usize,
}

fn d_max_steps() -> usize {
    25
}
fn d_max_context() -> u64 {
    200_000
}
fn d_true() -> bool {
    true
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_steps: d_max_steps(),
            max_context_tokens: d_max_context(),
            max_cost_usd: None,
            session_budget_usd: None,
            monthly_budget_usd: None,
            input_cost_per_million: None,
            output_cost_per_million: None,
            lens_enabled: true,
            proof_enabled: true,
            shell_timeout_secs: 120,
            tool_output_limit: 12_000,
        }
    }
}

impl AgentConfig {
    pub fn has_pricing(&self) -> bool {
        self.input_cost_per_million.is_some() && self.output_cost_per_million.is_some()
    }
    pub fn estimate_cost(&self, usage: &crate::types::Usage) -> Option<f64> {
        match (self.input_cost_per_million, self.output_cost_per_million) {
            (Some(i), Some(o)) => {
                Some((usage.input_tokens as f64 * i + usage.output_tokens as f64 * o) / 1_000_000.0)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default = "d_theme")]
    pub theme: String,
    #[serde(default)]
    pub inline: bool,
    #[serde(default = "d_true")]
    pub bell_on_done: bool,
    #[serde(default)]
    pub show_cost: bool,
}

fn d_theme() -> String {
    "ember".into()
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: d_theme(),
            inline: false,
            bell_on_done: true,
            show_cost: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub name: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConfig {
    #[serde(default = "d_channel")]
    pub channel: String,
    #[serde(default = "d_policy")]
    pub policy: String,
    #[serde(default = "d_true_upd")]
    pub check_on_startup: bool,
}

fn d_channel() -> String {
    "stable".into()
}
fn d_policy() -> String {
    "notify".into()
}
fn d_true_upd() -> bool {
    true
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            channel: d_channel(),
            policy: d_policy(),
            check_on_startup: true,
        }
    }
}

fn d_config_version() -> u32 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "d_config_version")]
    pub config_version: u32,
    #[serde(default)]
    pub active_provider: String,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderProfile>,
    #[serde(default)]
    pub policy: PolicyConfig,
    #[serde(default)]
    pub agent: AgentConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    #[serde(default)]
    pub skill_registry_url: String,
    #[serde(default)]
    pub disabled_skills: Vec<String>,
    #[serde(default)]
    pub workspace: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: d_config_version(),
            active_provider: String::new(),
            providers: BTreeMap::new(),
            policy: PolicyConfig::default(),
            agent: AgentConfig::default(),
            ui: UiConfig::default(),
            update: UpdateConfig::default(),
            mcp_servers: Vec::new(),
            skill_registry_url: String::new(),
            disabled_skills: Vec::new(),
            workspace: String::new(),
        }
    }
}

impl Config {
    pub fn active(&self) -> Option<(&String, &ProviderProfile)> {
        if self.providers.is_empty() {
            return None;
        }
        if let Some(p) = self.providers.get(&self.active_provider) {
            return Some((&self.active_provider, p));
        }
        self.providers.iter().next()
    }

    pub fn active_mut(&mut self) -> Option<(&String, &mut ProviderProfile)> {
        if self.providers.is_empty() {
            return None;
        }
        if self.providers.contains_key(&self.active_provider) {
            let key = self.active_provider.clone();
            return self
                .providers
                .get_mut(&key)
                .map(|p| (&self.active_provider, p));
        }
        let key = self.providers.keys().next()?.clone();
        self.active_provider = key.clone();
        self.providers
            .get_mut(&key)
            .map(|p| (&self.active_provider, p))
    }

    pub fn validate(&self) -> Result<()> {
        for (side, value) in [
            ("filesystem_read", &self.policy.filesystem_read),
            ("filesystem_write", &self.policy.filesystem_write),
            ("process", &self.policy.process),
            ("network", &self.policy.network),
            ("git_write", &self.policy.git_write),
            ("delete", &self.policy.delete),
        ] {
            if !matches!(value.as_str(), "allow" | "ask" | "deny") {
                anyhow::bail!("policy.{} must be allow, ask or deny, got {}", side, value);
            }
        }
        Ok(())
    }
}

pub fn axiom_home() -> PathBuf {
    if let Ok(v) = std::env::var("AXIOM_HOME") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    if let Some(mut p) = dirs::config_dir() {
        p.push("axiom-agent");
        return p;
    }
    PathBuf::from(".axiom")
}

pub fn config_path() -> PathBuf {
    axiom_home().join("config.toml")
}

pub fn load_config() -> Result<Config> {
    let path = config_path();
    if !path.exists() {
        return Ok(Config::default());
    }
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    if is_legacy_config(&text) {
        return Ok(match migrate_and_rewrite(&path, &text) {
            Ok(cfg) => cfg,
            Err(e) => {
                warn_broken_config(&path, &text, &e);
                Config::default()
            }
        });
    }
    let strict: Result<Config> = toml::from_str::<Config>(&text)
        .map_err(anyhow::Error::from)
        .and_then(|cfg| cfg.validate().map(|_| cfg));
    match strict {
        Ok(cfg) => Ok(cfg),
        Err(parse_err) => match migrate_and_rewrite(&path, &text) {
            Ok(cfg) => Ok(cfg),
            Err(_) => {
                warn_broken_config(&path, &text, &parse_err);
                Ok(Config::default())
            }
        },
    }
}

fn warn_broken_config(path: &Path, text: &str, err: &anyhow::Error) {
    let stamp = crate::types::now_iso().replace(':', "-");
    let dir = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let backup = dir.join(format!("config.toml.broken-{}.bak", stamp));
    let backup_note = if std::fs::write(&backup, text).is_ok() {
        format!("; original backed up to {}", backup.display())
    } else {
        String::new()
    };
    eprintln!(
        "axiom: warning: could not parse {} ({}){}; starting with a default config (run `axiom doctor` or fix the file)",
        path.display(),
        err,
        backup_note
    );
}

fn migrate_and_rewrite(path: &Path, text: &str) -> Result<Config> {
    let cfg = migrate_legacy_config(text)?;
    cfg.validate()?;
    let backup = backup_path_for(path);
    std::fs::write(&backup, text)
        .with_context(|| format!("backing up legacy config to {}", backup.display()))?;
    save_config(&cfg)?;
    eprintln!(
        "axiom: migrated your existing config to the v2 format (backup: {})",
        backup.display()
    );
    Ok(cfg)
}

fn backup_path_for(path: &Path) -> PathBuf {
    let stamp = crate::types::now_iso().replace(':', "-");
    let dir = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    dir.join(format!("config.toml.v1-backup-{}.bak", stamp))
}

fn ptr<'a>(value: &'a toml::Value, path: &str) -> Option<&'a toml::Value> {
    let mut current = value;
    for key in path.trim_start_matches('/').split('/') {
        current = current.get(key)?;
    }
    Some(current)
}

pub fn is_legacy_config(text: &str) -> bool {
    let Ok(value) = text.parse::<toml::Value>() else {
        return false;
    };
    match value.get("config_version").and_then(|v| v.as_integer()) {
        Some(2) => return false,
        Some(_) => return true,
        None => {}
    }
    if ptr(&value, "/llm/active_provider").is_some() {
        return true;
    }
    if let Some(providers) = value.get("providers").and_then(|p| p.as_table()) {
        for entry in providers.values() {
            if entry.get("type").is_some() || entry.get("kind").is_none() {
                return true;
            }
        }
    }
    false
}

pub fn migrate_legacy_config(text: &str) -> Result<Config> {
    let root: toml::Value = text.parse().context("parsing legacy config")?;
    let mut cfg = Config::default();
    let get_str = |v: &toml::Value, keys: &[&str]| -> Option<String> {
        for k in keys {
            if let Some(s) = v.get(*k).and_then(|x| x.as_str()) {
                if !s.is_empty() {
                    return Some(s.to_string());
                }
            }
        }
        None
    };
    cfg.active_provider = get_str(&root, &["active_provider"])
        .or_else(|| {
            ptr(&root, "/llm/active_provider")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_default();
    let provider_models: BTreeMap<String, String> = ptr(&root, "/llm/provider_models")
        .and_then(|v| v.as_table())
        .map(|t| {
            t.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let active_model = ptr(&root, "/llm/active_model")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if let Some(providers) = root.get("providers").and_then(|p| p.as_table()) {
        for (id, entry) in providers {
            let kind = get_str(entry, &["kind", "type", "provider_type"])
                .and_then(|s| ProviderKind::parse(&s))
                .unwrap_or_else(|| heuristic_kind(id));
            let preset = presets()
                .into_iter()
                .find(|p| p.id == id.to_ascii_lowercase());
            let model = get_str(entry, &["model", "model_id", "default_model"])
                .or_else(|| provider_models.get(id).cloned())
                .filter(|m| !m.is_empty())
                .or_else(|| {
                    if cfg.active_provider == *id && !active_model.is_empty() {
                        Some(active_model.clone())
                    } else {
                        None
                    }
                })
                .or_else(|| preset.as_ref().map(|p| p.default_model.to_string()))
                .unwrap_or_default();
            let base_url = get_str(
                entry,
                &["base_url", "baseUrl", "api_base", "endpoint", "url"],
            )
            .or_else(|| preset.as_ref().map(|p| p.base_url.to_string()))
            .unwrap_or_default();
            let api_key_env = get_str(
                entry,
                &[
                    "api_key_env",
                    "api_key_env_var",
                    "env_var",
                    "env",
                    "key_env",
                ],
            );
            let mut headers = BTreeMap::new();
            if let Some(h) = entry.get("headers").and_then(|v| v.as_table()) {
                for (k, v) in h {
                    if let Some(s) = v.as_str() {
                        headers.insert(k.clone(), s.to_string());
                    }
                }
            }
            let enabled = entry
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            cfg.providers.insert(
                id.clone(),
                ProviderProfile {
                    kind,
                    base_url,
                    api_key_env,
                    model,
                    headers,
                    enabled,
                },
            );
        }
    }
    if !cfg.providers.is_empty()
        && (cfg.active_provider.is_empty() || !cfg.providers.contains_key(&cfg.active_provider))
    {
        cfg.active_provider = cfg.providers.keys().next().cloned().unwrap_or_default();
    }
    if let Some(agent) = root.get("agent") {
        if let Ok(parsed) = AgentConfig::deserialize(agent.clone()) {
            cfg.agent = parsed;
        }
        if let Some(n) = agent
            .get("max_tool_iterations")
            .and_then(|v| v.as_integer())
        {
            cfg.agent.max_steps = n.max(1) as usize;
        } else if let Some(n) = agent.get("max_iterations").and_then(|v| v.as_integer()) {
            cfg.agent.max_steps = n.max(1) as usize;
        }
        if let Some(n) = agent.get("max_tokens").and_then(|v| v.as_integer()) {
            cfg.agent.max_context_tokens = n.max(1) as u64;
        }
        if let Some(ws) = agent.get("default_workspace").and_then(|v| v.as_str()) {
            cfg.workspace = expand_tilde(ws);
        }
    }
    if let Some(proof) = root.get("proof") {
        if let Some(enabled) = proof.get("enabled").and_then(|v| v.as_bool()) {
            cfg.agent.proof_enabled = enabled;
        }
    }
    if let Some(ui) = root.get("ui") {
        if let Ok(parsed) = UiConfig::deserialize(ui.clone()) {
            cfg.ui = parsed;
        }
        if cfg.ui.theme == "blood_red" {
            cfg.ui.theme = "ember".into();
        }
        if ui.get("color").and_then(|v| v.as_bool()) == Some(false) {
            cfg.ui.theme = "none".into();
        }
    }
    if let Some(policy) = root.get("policy") {
        if let Ok(parsed) = PolicyConfig::deserialize(policy.clone()) {
            cfg.policy = parsed;
        }
        if let Some(git) = policy.get("git").and_then(|v| v.as_str()) {
            cfg.policy.git_write = git.to_string();
        }
    }
    if let Some(update) = root.get("update") {
        if let Ok(parsed) = UpdateConfig::deserialize(update.clone()) {
            cfg.update = parsed;
        }
    }
    if let Some(servers) = ptr(&root, "/mcp/servers")
        .and_then(|v| v.as_array())
        .cloned()
        .or_else(|| root.get("mcp_servers").and_then(|v| v.as_array()).cloned())
    {
        let mut parsed_servers = Vec::new();
        for server in &servers {
            if let Ok(s) = McpServerConfig::deserialize(server.clone()) {
                if !s.name.is_empty() && !s.command.is_empty() {
                    parsed_servers.push(s);
                }
            }
        }
        cfg.mcp_servers = parsed_servers;
    }
    cfg.skill_registry_url = get_str(&root, &["skill_registry_url"])
        .or_else(|| {
            ptr(&root, "/skills/registry_url")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_default();
    if let Some(list) = root.get("disabled_skills").and_then(|v| v.as_array()) {
        cfg.disabled_skills = list
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
    }
    Ok(cfg)
}

fn heuristic_kind(id: &str) -> ProviderKind {
    match id.to_ascii_lowercase().as_str() {
        "anthropic" | "claude" => ProviderKind::Anthropic,
        "gemini" | "google" => ProviderKind::Gemini,
        "ollama" => ProviderKind::Ollama,
        "mock" => ProviderKind::Mock,
        _ => ProviderKind::OpenAiCompat,
    }
}

fn expand_tilde(s: &str) -> String {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).display().to_string();
        }
    }
    if s == "~" {
        if let Some(home) = dirs::home_dir() {
            return home.display().to_string();
        }
    }
    s.to_string()
}

pub fn save_config(cfg: &Config) -> Result<()> {
    cfg.validate()?;
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(cfg)?;
    crate::atomic::write_atomic(&path, text.as_bytes())?;
    Ok(())
}

pub fn ensure_dirs() -> Result<PathBuf> {
    let home = axiom_home();
    for sub in [
        "sessions",
        "proofs",
        "skills",
        "checkpoints",
        "spills",
        "registry-cache",
        "updates",
    ] {
        std::fs::create_dir_all(home.join(sub))?;
    }
    Ok(home)
}

pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: ProviderKind,
    pub base_url: &'static str,
    pub env_var: &'static str,
    pub default_model: &'static str,
    pub needs_key: bool,
    pub free_hint: &'static str,
}

pub fn presets() -> Vec<Preset> {
    vec![
        Preset {
            id: "openai",
            label: "OpenAI",
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://api.openai.com/v1",
            env_var: "OPENAI_API_KEY",
            default_model: "gpt-5-mini",
            needs_key: true,
            free_hint: "",
        },
        Preset {
            id: "anthropic",
            label: "Anthropic",
            kind: ProviderKind::Anthropic,
            base_url: "https://api.anthropic.com",
            env_var: "ANTHROPIC_API_KEY",
            default_model: "claude-sonnet-4-5",
            needs_key: true,
            free_hint: "",
        },
        Preset {
            id: "gemini",
            label: "Google Gemini",
            kind: ProviderKind::Gemini,
            base_url: "https://generativelanguage.googleapis.com/v1beta",
            env_var: "GEMINI_API_KEY",
            default_model: "gemini-2.5-flash",
            needs_key: true,
            free_hint: "Free tier on AI Studio",
        },
        Preset {
            id: "openrouter",
            label: "OpenRouter",
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://openrouter.ai/api/v1",
            env_var: "OPENROUTER_API_KEY",
            default_model: "openrouter/free",
            needs_key: true,
            free_hint: "Free models available",
        },
        Preset {
            id: "groq",
            label: "Groq",
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://api.groq.com/openai/v1",
            env_var: "GROQ_API_KEY",
            default_model: "llama-3.3-70b-versatile",
            needs_key: true,
            free_hint: "Free tier available",
        },
        Preset {
            id: "cloudflare",
            label: "Cloudflare AI Gateway",
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://gateway.ai.cloudflare.com/v1/{account}/{gateway}/openai",
            env_var: "CLOUDFLARE_API_KEY",
            default_model: "@cf/meta/llama-3.3-70b-instruct-fp8-fast",
            needs_key: true,
            free_hint: "Set account/gateway in base_url",
        },
        Preset {
            id: "github",
            label: "GitHub Models",
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://models.github.ai/inference",
            env_var: "GITHUB_TOKEN",
            default_model: "gpt-4o-mini",
            needs_key: true,
            free_hint: "Uses a GitHub token",
        },
        Preset {
            id: "nvidia",
            label: "NVIDIA NIM",
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://integrate.api.nvidia.com/v1",
            env_var: "NVIDIA_API_KEY",
            default_model: "meta/llama-3.3-70b-instruct",
            needs_key: true,
            free_hint: "Free credits available",
        },
        Preset {
            id: "xai",
            label: "xAI",
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://api.x.ai/v1",
            env_var: "XAI_API_KEY",
            default_model: "grok-4",
            needs_key: true,
            free_hint: "",
        },
        Preset {
            id: "deepseek",
            label: "DeepSeek",
            kind: ProviderKind::OpenAiCompat,
            base_url: "https://api.deepseek.com",
            env_var: "DEEPSEEK_API_KEY",
            default_model: "deepseek-chat",
            needs_key: true,
            free_hint: "",
        },
        Preset {
            id: "ollama",
            label: "Ollama (local)",
            kind: ProviderKind::Ollama,
            base_url: "http://localhost:11434",
            env_var: "",
            default_model: "llama3.2",
            needs_key: false,
            free_hint: "Runs locally, no key",
        },
        Preset {
            id: "lmstudio",
            label: "LM Studio (local)",
            kind: ProviderKind::OpenAiCompat,
            base_url: "http://localhost:1234/v1",
            env_var: "",
            default_model: "local-model",
            needs_key: false,
            free_hint: "Runs locally, no key",
        },
        Preset {
            id: "mock",
            label: "Mock (offline demo)",
            kind: ProviderKind::Mock,
            base_url: "",
            env_var: "",
            default_model: "mock-1",
            needs_key: false,
            free_hint: "Deterministic, for tests/demos",
        },
    ]
}

pub fn profile_from_preset(p: &Preset) -> ProviderProfile {
    ProviderProfile {
        kind: p.kind,
        base_url: p.base_url.to_string(),
        api_key_env: if p.env_var.is_empty() {
            None
        } else {
            Some(p.env_var.to_string())
        },
        model: p.default_model.to_string(),
        headers: BTreeMap::new(),
        enabled: true,
    }
}

pub fn resolve_workspace(cfg: &Config, override_path: Option<&Path>) -> PathBuf {
    if let Some(p) = override_path {
        return canonical_or_raw(p);
    }
    let cwd = canonical_or_raw(&std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    if !cfg.workspace.is_empty() {
        let configured = canonical_or_raw(Path::new(&cfg.workspace));
        let cwd_is_home = dirs::home_dir()
            .map(|h| canonical_or_raw(&h) == cwd)
            .unwrap_or(false);
        if configured.exists() && cwd_is_home {
            return configured;
        }
        if configured.exists() && !cwd.exists() {
            return configured;
        }
        return cwd;
    }
    cwd
}

pub fn strip_verbatim_prefix(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", rest));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest.to_string());
    }
    p.to_path_buf()
}

pub fn canonical_or_raw(p: &Path) -> PathBuf {
    let resolved = p.canonicalize().unwrap_or_else(|_| {
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(p)
        }
    });
    strip_verbatim_prefix(&resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn strips_verbatim_prefix() {
        let p = strip_verbatim_prefix(Path::new(r"\\?\C:\Users\satya\Axiom\README.md"));
        assert_eq!(p.display().to_string(), r"C:\Users\satya\Axiom\README.md");
        let unc = strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\file.txt"));
        assert_eq!(unc.display().to_string(), r"\\server\share\file.txt");
        let plain = strip_verbatim_prefix(Path::new(r"C:\plain\path"));
        assert_eq!(plain.display().to_string(), r"C:\plain\path");
    }

    #[test]
    fn serialized_config_carries_version() {
        let text = toml::to_string_pretty(&Config::default()).unwrap();
        assert!(text.contains("config_version = 2"), "{}", text);
        assert!(!is_legacy_config(&text));
    }

    #[test]
    fn defaults_validate() {
        assert!(Config::default().validate().is_ok());
    }

    #[test]
    fn partial_pricing_is_unpriced() {
        let mut cfg = Config::default();
        cfg.agent.input_cost_per_million = Some(1.0);
        assert!(cfg.validate().is_ok());
        assert!(!cfg.agent.has_pricing());
        assert!(cfg
            .agent
            .estimate_cost(&crate::types::Usage::default())
            .is_none());
        cfg.agent.output_cost_per_million = Some(2.0);
        assert!(cfg.agent.has_pricing());
        assert!(cfg
            .agent
            .estimate_cost(&crate::types::Usage::default())
            .is_some());
    }

    #[test]
    fn migrates_v1_config_shape() {
        let text = r#"
config_version = 3

[agent]
max_tool_iterations = 20
max_tokens = 200000
max_cost_usd = 1.0
default_workspace = "~/Axiom"

[llm]
active_provider = "openrouter"
active_model = "openai/gpt-4o-mini"

[llm.provider_models]
nvidia = "meta/llama-3.3-70b-instruct"
openrouter = "openai/gpt-4o-mini"

[providers.nvidia]
type = "openai_compatible"
base_url = "https://integrate.api.nvidia.com/v1"
api_key_env = "NVIDIA_API_KEY"

[providers.openrouter]
type = "openai_compatible"
base_url = "https://openrouter.ai/api/v1"
api_key_env = "OPENROUTER_API_KEY"

[providers.anthropic]
base_url = "https://api.anthropic.com"
api_key_env = "ANTHROPIC_API_KEY"

[skills]
registry_url = "https://example.com/registry.json"

[ui]
color = true
theme = "blood_red"

[policy]
filesystem_read = "allow"
filesystem_write = "ask"
git = "deny"

[proof]
enabled = false
"#;
        assert!(is_legacy_config(text));
        let cfg = migrate_legacy_config(text).unwrap();
        assert_eq!(cfg.active_provider, "openrouter");
        let nvidia = cfg.providers.get("nvidia").unwrap();
        assert_eq!(nvidia.kind, ProviderKind::OpenAiCompat);
        assert_eq!(nvidia.model, "meta/llama-3.3-70b-instruct");
        assert_eq!(nvidia.api_key_env.as_deref(), Some("NVIDIA_API_KEY"));
        let anthropic = cfg.providers.get("anthropic").unwrap();
        assert_eq!(anthropic.kind, ProviderKind::Anthropic);
        assert_eq!(anthropic.model, "claude-sonnet-4-5");
        assert_eq!(cfg.agent.max_steps, 20);
        assert_eq!(cfg.agent.max_context_tokens, 200000);
        assert_eq!(cfg.agent.max_cost_usd, Some(1.0));
        assert!(!cfg.agent.proof_enabled);
        assert_eq!(cfg.ui.theme, "ember");
        assert_eq!(cfg.policy.git_write, "deny");
        assert_eq!(cfg.skill_registry_url, "https://example.com/registry.json");
        assert!(cfg.workspace.ends_with("Axiom"));
        assert!(cfg.validate().is_ok());
        let rewritten = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            !is_legacy_config(&rewritten),
            "migrated config must parse as v2 in future loads:\n{}",
            rewritten
        );
    }

    #[test]
    fn presets_cover_major_providers() {
        let ids: Vec<&str> = presets().iter().map(|p| p.id).collect();
        for want in [
            "openai",
            "anthropic",
            "gemini",
            "openrouter",
            "groq",
            "cloudflare",
            "ollama",
            "mock",
        ] {
            assert!(ids.contains(&want), "missing preset {}", want);
        }
    }
}

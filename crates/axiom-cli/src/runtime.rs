use anyhow::{Context, Result};
use async_trait::async_trait;
use axiom_core::agent::{run_turn, TurnOutcome, TurnRequest};
use axiom_core::config::{save_config, Config, ProviderProfile};
use axiom_core::creds::{key_source, resolve_key};
use axiom_core::llm::{create_provider, Provider};
use axiom_core::mcp::McpPool;
use axiom_core::proof::ProofRecorder;
use axiom_core::session::{save_session, Session};
use axiom_core::skills::{all_skills, render_cards, select_skills};
use axiom_core::tools::{ApprovalDecision, ApprovalRequest, Approver, ToolContext};
use axiom_core::types::{AgentEvent, Message, Mode};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub struct ChatRuntime {
    pub cfg: Config,
    pub workspace: PathBuf,
    pub provider: Box<dyn Provider>,
    pub provider_id: String,
    pub session: Session,
    pub mcp: Option<Arc<McpPool>>,
    pub mcp_warnings: Vec<String>,
    pub last_selected_skills: Vec<String>,
    pub pending_update: Arc<Mutex<Option<String>>>,
}

impl ChatRuntime {
    pub fn new(
        cfg: Config,
        workspace: PathBuf,
        provider_id: String,
        profile: ProviderProfile,
        session: Session,
    ) -> Result<Self> {
        let key = resolve_key(&provider_id, &profile);
        let provider = create_provider(&provider_id, &profile, key)
            .with_context(|| format!("creating provider {}", provider_id))?;
        Ok(Self {
            cfg,
            workspace,
            provider,
            provider_id,
            session,
            mcp: None,
            mcp_warnings: Vec::new(),
            last_selected_skills: Vec::new(),
            pending_update: Arc::new(Mutex::new(None)),
        })
    }

    pub async fn connect_mcp(&mut self) {
        if self.cfg.mcp_servers.iter().any(|s| s.enabled) {
            let (pool, warnings) = McpPool::connect_all(&self.cfg).await;
            self.mcp_warnings = warnings;
            self.mcp = Some(Arc::new(pool));
        }
    }

    pub fn profile(&self) -> Option<ProviderProfile> {
        self.cfg.providers.get(&self.provider_id).cloned()
    }

    pub fn model(&self) -> String {
        self.profile()
            .map(|p| p.model)
            .unwrap_or_else(|| self.session.model.clone())
    }

    pub fn set_model(&mut self, model: &str) -> Result<()> {
        let profile = {
            let p = self
                .cfg
                .providers
                .get_mut(&self.provider_id)
                .context("active provider missing")?;
            p.model = model.into();
            p.clone()
        };
        save_config(&self.cfg)?;
        self.rebuild_provider(&profile)?;
        self.session.model = model.into();
        self.save()?;
        Ok(())
    }

    pub fn switch_provider(&mut self, id: &str, model: Option<&str>) -> Result<()> {
        let mut profile = self
            .cfg
            .providers
            .get(id)
            .cloned()
            .with_context(|| format!("unknown provider {}", id))?;
        if let Some(m) = model {
            profile.model = m.into();
            if let Some(p) = self.cfg.providers.get_mut(id) {
                p.model = m.into();
            }
        }
        self.cfg.active_provider = id.into();
        save_config(&self.cfg)?;
        self.provider_id = id.into();
        self.rebuild_provider(&profile)?;
        self.session.provider = id.into();
        self.session.model = profile.model.clone();
        self.save()?;
        Ok(())
    }

    pub fn resume_with(&mut self, loaded: Session) -> Result<()> {
        if loaded.provider != self.provider_id || loaded.model != self.model() {
            if let Some(mut profile) = self.cfg.providers.get(&loaded.provider).cloned() {
                profile.model = loaded.model.clone();
                self.provider_id = loaded.provider.clone();
                self.rebuild_provider(&profile)?;
            }
        }
        self.session = loaded;
        self.save()?;
        Ok(())
    }

    pub fn refresh_provider_key(&mut self) -> Result<()> {
        let profile = self.profile().context("active provider profile missing")?;
        self.rebuild_provider(&profile)
    }

    pub fn provider_needs_key(&self, provider_id: &str) -> bool {
        match self.cfg.providers.get(provider_id) {
            Some(profile) => {
                axiom_core::creds::key_required(profile)
                    && axiom_core::creds::resolve_key(provider_id, profile).is_none()
            }
            None => false,
        }
    }

    pub fn add_provider_from_preset(&mut self, preset_id: &str) -> Result<()> {
        let preset = axiom_core::config::presets()
            .into_iter()
            .find(|p| p.id == preset_id)
            .with_context(|| format!("unknown provider preset {}", preset_id))?;
        if !self.cfg.providers.contains_key(preset_id) {
            let profile = axiom_core::config::profile_from_preset(&preset);
            self.cfg.providers.insert(preset_id.to_string(), profile);
            save_config(&self.cfg)?;
        }
        Ok(())
    }

    fn rebuild_provider(&mut self, profile: &ProviderProfile) -> Result<()> {
        let key = resolve_key(&self.provider_id, profile);
        self.provider = create_provider(&self.provider_id, profile, key)?;
        Ok(())
    }

    pub fn save(&self) -> Result<()> {
        save_session(&self.session)
    }

    pub fn key_hint(&self) -> String {
        match self.profile() {
            Some(p) => key_source(&self.provider_id, &p),
            None => "missing".into(),
        }
    }

    pub fn expand_mentions(&self, text: &str) -> String {
        let mut extra = String::new();
        for token in text.split_whitespace() {
            if token.len() > 1 && token.starts_with('@') {
                let rel = token.trim_start_matches('@').trim_end_matches([',', ';']);
                if rel.contains('/') || rel.contains('.') {
                    if let Ok(path) = axiom_core::tools::guard_path(&self.workspace, rel) {
                        if path.is_file() {
                            if let Ok(content) = std::fs::read_to_string(&path) {
                                extra.push_str(&format!(
                                    "\n\n[File: {}]\n{}",
                                    rel,
                                    axiom_core::context::cap_chars(&content, 8000)
                                ));
                            }
                        }
                    }
                }
            }
        }
        format!("{}{}", text, extra)
    }

    pub fn select_skills_for(&self, prompt: &str) -> (String, Vec<String>) {
        if !self.session.lens_enabled {
            return (String::new(), Vec::new());
        }
        let skills = all_skills(&self.cfg.disabled_skills);
        let selected = select_skills(&skills, prompt, 5, 3500);
        let ids: Vec<String> = selected.iter().map(|s| s.id.clone()).collect();
        (render_cards(&selected), ids)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_request(
        &self,
        mode: Mode,
        tools_enabled: bool,
        auto_approve: bool,
        approver: Option<Arc<dyn Approver>>,
        proof: Option<Arc<Mutex<ProofRecorder>>>,
        skills_card: String,
        selected: Vec<String>,
        event_tx: mpsc::Sender<AgentEvent>,
        cancel: Arc<AtomicBool>,
    ) -> TurnRequest {
        let on_save: Arc<dyn Fn(&Session) + Send + Sync> = Arc::new(|s: &Session| {
            let _ = save_session(s);
        });
        TurnRequest {
            workspace: self.workspace.clone(),
            policy: self.cfg.policy.clone(),
            agent_cfg: self.cfg.agent.clone(),
            skills_card,
            selected_skills: selected,
            mode,
            tools_enabled,
            auto_approve,
            approver,
            proof,
            mcp: self.mcp.clone(),
            event_tx,
            cancel,
            on_save: Some(on_save),
            depth: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn execute_turn(
        &mut self,
        prompt: &str,
        mode: Mode,
        tools_enabled: bool,
        auto_approve: bool,
        approver: Option<Arc<dyn Approver>>,
        event_tx: mpsc::Sender<AgentEvent>,
        cancel: Arc<AtomicBool>,
    ) -> Result<TurnOutcome> {
        let expanded = self.expand_mentions(prompt);
        self.session.messages.push(Message::user(expanded));
        self.session.touch_title(prompt);
        let (card, selected) = self.select_skills_for(prompt);
        self.last_selected_skills = selected.clone();
        let proof_enabled = self.session.proof_enabled;
        let recorder = Arc::new(Mutex::new(ProofRecorder::new(
            &self.session.id,
            &self.provider_id,
            &self.model(),
            &self.workspace.display().to_string(),
            proof_enabled,
        )));
        let req = self.build_request(
            mode,
            tools_enabled,
            auto_approve,
            approver,
            Some(recorder.clone()),
            card,
            selected,
            event_tx.clone(),
            cancel,
        );
        let outcome = run_turn(&*self.provider, &mut self.session, &req).await;
        self.save().ok();
        match &outcome {
            Ok(out) => {
                if let Ok(g) = recorder.lock() {
                    let label = if out.cancelled {
                        "cancelled"
                    } else {
                        "completed"
                    };
                    if let Ok(Some(path)) = g.finish(prompt, &out.final_text, label) {
                        let _ = event_tx
                            .try_send(AgentEvent::ProofRecorded(path.display().to_string()));
                    }
                }
                if let Some(cost) = out.cost_usd {
                    if let Some(max) = self.cfg.agent.max_cost_usd {
                        if cost > max {
                            let _ = event_tx.try_send(AgentEvent::Notice(format!(
                                "turn cost ${:.4} exceeds max_cost_usd ${:.2}",
                                cost, max
                            )));
                        }
                    }
                }
                Ok(TurnOutcome {
                    final_text: out.final_text.clone(),
                    usage: out.usage,
                    cost_usd: out.cost_usd,
                    steps: out.steps,
                    cancelled: out.cancelled,
                })
            }
            Err(e) => Err(anyhow::anyhow!("{}", e)),
        }
    }

    pub async fn run_bang_shell(
        &self,
        command: &str,
        approver: Option<Arc<dyn Approver>>,
    ) -> Result<String> {
        let mut ctx = ToolContext::new(
            self.workspace.clone(),
            self.cfg.policy.clone(),
            self.session.id.clone(),
        );
        ctx.approver = approver;
        ctx.shell_timeout_secs = self.cfg.agent.shell_timeout_secs;
        let args = serde_json::json!({"command": command});
        let out = axiom_core::tools::execute_tool(&mut ctx, "run_shell", &args).await;
        Ok(out.text)
    }
}

pub struct InlineApprover {
    pub auto: bool,
}

#[async_trait]
impl Approver for InlineApprover {
    async fn approve(&self, request: ApprovalRequest) -> ApprovalDecision {
        if self.auto {
            return ApprovalDecision::AllowOnce;
        }
        eprintln!("\nApproval needed [{}] {}", request.effect, request.summary);
        if let Some(diff) = &request.diff {
            eprintln!("{}", axiom_core::context::cap_chars(diff, 4000));
        }
        let auto = self.auto;
        let decision = tokio::task::spawn_blocking(move || {
            if auto {
                return ApprovalDecision::AllowOnce;
            }
            eprint!("Allow this? [y]es once / [a]lways this session / [n]o: ");
            use std::io::Write;
            let _ = std::io::stderr().flush();
            let mut line = String::new();
            if std::io::stdin().read_line(&mut line).is_err() {
                return ApprovalDecision::Deny;
            }
            match line.trim().to_ascii_lowercase().as_str() {
                "y" | "yes" => ApprovalDecision::AllowOnce,
                "a" | "always" => ApprovalDecision::AllowAlways,
                _ => ApprovalDecision::Deny,
            }
        })
        .await
        .unwrap_or(ApprovalDecision::Deny);
        decision
    }
}

pub struct AutoApprover;

#[async_trait]
impl Approver for AutoApprover {
    async fn approve(&self, _request: ApprovalRequest) -> ApprovalDecision {
        ApprovalDecision::AllowOnce
    }
}

pub fn auto_approver() -> Arc<dyn Approver> {
    Arc::new(AutoApprover)
}

pub fn inline_approver(auto: bool) -> Arc<dyn Approver> {
    Arc::new(InlineApprover { auto })
}

pub fn load_or_create_session(
    cfg: &Config,
    workspace: &Path,
    provider_id: &str,
    model: &str,
    resume: Option<&str>,
) -> Result<Session> {
    if let Some(id) = resume {
        let mut s = axiom_core::session::load_session(id).context("loading session")?;
        s.workspace = workspace.display().to_string();
        return Ok(s);
    }
    let mut s = Session::new(workspace, provider_id, model);
    s.lens_enabled = cfg.agent.lens_enabled;
    s.proof_enabled = cfg.agent.proof_enabled;
    save_session(&s)?;
    Ok(s)
}

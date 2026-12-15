use crate::chatcmd::{handle_slash, is_bang_shell, parse_slash, SlashResult, COMMANDS};
use crate::runtime::ChatRuntime;
use crate::themes::{theme_names, Theme};
use anyhow::Result;
use async_trait::async_trait;
use axiom_core::agent::TurnOutcome;
use axiom_core::config::ProviderProfile;
use axiom_core::tools::{ApprovalDecision, ApprovalRequest, Approver};
use axiom_core::types::{AgentEvent, Mode, TodoItem, Usage};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Terminal;
use std::io::{self, Stdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use unicode_width::UnicodeWidthChar;

enum UiMsg {
    Agent(AgentEvent),
    Approval {
        request: ApprovalRequest,
        responder: oneshot::Sender<ApprovalDecision>,
    },
    TurnFinished {
        runtime: ChatRuntime,
        result: std::result::Result<TurnOutcome, String>,
        commit_draft: bool,
    },
    ShellFinished {
        runtime: ChatRuntime,
        output: String,
    },
    UpdateAvailable(axiom_core::update::UpdateInfo),
    UpdateNone(String),
    UpdateFinished {
        runtime: ChatRuntime,
        message: String,
    },
    ModelsFetched {
        list: Vec<String>,
        provider: String,
    },
    ModelsError {
        message: String,
    },
}

#[derive(Clone, PartialEq)]
enum ToolStatus {
    Running,
    Done,
    Error,
}

enum Entry {
    User(String),
    Assistant(String),
    Tool {
        id: String,
        name: String,
        summary: String,
        output: String,
        status: ToolStatus,
        duration_ms: Option<u64>,
    },
    Notice(String),
    Output(String),
}

enum Modal {
    Approval {
        request: ApprovalRequest,
        responder: oneshot::Sender<ApprovalDecision>,
        scroll: usize,
    },
    Help {
        scroll: usize,
    },
    Diff {
        text: String,
        scroll: usize,
    },
    Models {
        list: Vec<String>,
        provider: String,
        selected: usize,
        query: String,
    },
    Palette {
        query: String,
        selected: usize,
    },
    Themes {
        selected: usize,
    },
    Providers {
        list: Vec<ProviderChoice>,
        selected: usize,
        query: String,
    },
    ApiKey {
        provider: String,
        env_name: String,
        buffer: String,
        switch_after: bool,
    },
    AddProvider {
        list: Vec<PresetChoice>,
        selected: usize,
        query: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PresetChoice {
    pub id: String,
    pub label: String,
    pub model: String,
    pub needs_key: bool,
    pub configured: bool,
    pub has_key: bool,
}

fn preset_choices(cfg: &axiom_core::config::Config) -> Vec<PresetChoice> {
    axiom_core::config::presets()
        .iter()
        .map(|p| {
            let configured = cfg.providers.contains_key(p.id);
            let has_key = match cfg.providers.get(p.id) {
                Some(profile) => {
                    !axiom_core::creds::key_required(profile)
                        || axiom_core::creds::resolve_key(p.id, profile).is_some()
                }
                None => false,
            };
            PresetChoice {
                id: p.id.to_string(),
                label: p.label.to_string(),
                model: p.default_model.to_string(),
                needs_key: p.needs_key,
                configured,
                has_key,
            }
        })
        .collect()
}

fn filtered_presets(list: &[PresetChoice], query: &str) -> Vec<PresetChoice> {
    let q = query.to_ascii_lowercase();
    list.iter()
        .filter(|p| {
            q.is_empty()
                || p.id.to_ascii_lowercase().contains(&q)
                || p.label.to_ascii_lowercase().contains(&q)
                || p.model.to_ascii_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderChoice {
    pub id: String,
    pub model: String,
    pub kind_label: String,
    pub active: bool,
}

fn provider_choices(cfg: &axiom_core::config::Config) -> Vec<ProviderChoice> {
    cfg.providers
        .iter()
        .map(|(id, profile)| ProviderChoice {
            id: id.clone(),
            model: profile.model.clone(),
            kind_label: profile.kind.label().to_string(),
            active: *id == cfg.active_provider,
        })
        .collect()
}

fn filtered_providers(list: &[ProviderChoice], query: &str) -> Vec<ProviderChoice> {
    let q = query.to_ascii_lowercase();
    list.iter()
        .filter(|p| {
            q.is_empty()
                || p.id.to_ascii_lowercase().contains(&q)
                || p.model.to_ascii_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

const PALETTE_ACTIONS: &[(&str, &str, &str)] = &[
    (
        "provider",
        "Switch provider…",
        "pick from configured providers",
    ),
    (
        "add_provider",
        "Add provider…",
        "configure a preset provider",
    ),
    (
        "key",
        "Set API key…",
        "store a provider key in the keychain",
    ),
    ("model", "Switch model…", "pick from the provider catalog"),
    (
        "theme",
        "Switch theme…",
        "ember, ash, mono, high_contrast, none",
    ),
    ("plan", "Toggle plan mode", "read-only inspection"),
    ("build", "Build mode", "allow edits and shell"),
    ("new", "New session", "start fresh"),
    ("sessions", "List sessions", "saved chats"),
    ("diff", "View git diff", "uncommitted changes"),
    ("compact", "Compact history", "fit more in context"),
    ("lens", "Toggle Skill Lens", "skill card selection"),
    ("proof", "Toggle proof recording", "per-turn reports"),
    ("clear", "Clear view", "empty the transcript"),
    ("help", "Help", "all commands and keys"),
    ("export", "Export session", "markdown file"),
    ("doctor", "Run doctor", "diagnostics"),
    ("cost", "Show cost", "tokens and spend"),
    (
        "update",
        "Update Axiom…",
        "check and install the latest version",
    ),
    ("quit", "Exit Axiom", "leave the TUI"),
];

struct TuiApprover {
    tx: mpsc::Sender<UiMsg>,
}

#[async_trait]
impl Approver for TuiApprover {
    async fn approve(&self, request: ApprovalRequest) -> ApprovalDecision {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(UiMsg::Approval {
                request,
                responder: tx,
            })
            .await
            .is_err()
        {
            return ApprovalDecision::Deny;
        }
        rx.await.unwrap_or(ApprovalDecision::Deny)
    }
}

struct Completion {
    kind: CompletionKind,
    items: Vec<String>,
    selected: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum CompletionKind {
    Command,
    File,
}

pub struct App {
    runtime: Option<ChatRuntime>,
    entries: Vec<Entry>,
    input: String,
    cursor: usize,
    history: Vec<String>,
    history_idx: usize,
    scroll_up: usize,
    busy: bool,
    cancel: Arc<AtomicBool>,
    tick: u64,
    expand_all: bool,
    modal: Option<Modal>,
    completion: Option<Completion>,
    todos: Vec<TodoItem>,
    usage_turn: Usage,
    last_proof: String,
    commit_pending: Option<String>,
    quit: bool,
    theme: Theme,
    last_selected_skills: Vec<String>,
    toasts: Vec<(String, std::time::Instant)>,
    ui_tx: Option<mpsc::Sender<UiMsg>>,
    pending_update_info: Option<axiom_core::update::UpdateInfo>,
    update_available: Option<String>,
}

pub async fn run_tui(runtime: ChatRuntime, auto_approve: bool) -> Result<i32> {
    let theme = Theme::get(&runtime.cfg.ui.theme.clone());
    let mut entries = Vec::new();
    entries.push(Entry::Output(format!(
        "◆ AXIOM — terminal coding agent {}\nSession {} · {}/{}",
        axiom_core::VERSION,
        runtime.session.id,
        runtime.provider_id,
        runtime.model()
    )));
    for m in runtime.session.messages.clone() {
        match m.role {
            axiom_core::types::Role::User => {
                entries.push(Entry::User(truncate_middle(&m.content, 4000)))
            }
            axiom_core::types::Role::Assistant if !m.content.is_empty() => {
                entries.push(Entry::Assistant(m.content.clone()));
            }
            _ => {}
        }
    }
    let (ui_tx, ui_rx) = mpsc::channel::<UiMsg>(4096);
    let mut app = App {
        runtime: Some(runtime),
        entries,
        input: String::new(),
        cursor: 0,
        history: Vec::new(),
        history_idx: 0,
        scroll_up: 0,
        busy: false,
        cancel: Arc::new(AtomicBool::new(false)),
        tick: 0,
        expand_all: false,
        modal: None,
        completion: None,
        todos: Vec::new(),
        usage_turn: Usage::default(),
        last_proof: String::new(),
        commit_pending: None,
        quit: false,
        theme,
        last_selected_skills: Vec::new(),
        toasts: Vec::new(),
        ui_tx: None,
        pending_update_info: None,
        update_available: None,
    };
    app.todos = app
        .runtime
        .as_ref()
        .map(|r| r.session.todos.clone())
        .unwrap_or_default();
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        crossterm::event::EnableMouseCapture,
        crossterm::event::EnableBracketedPaste
    )?;
    let backend = ratatui::backend::CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    app.ui_tx = Some(ui_tx.clone());
    let result = app
        .run_loop(&mut terminal, ui_tx.clone(), ui_rx, auto_approve)
        .await;
    disable_raw_mode().ok();
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        crossterm::event::DisableMouseCapture,
        crossterm::event::DisableBracketedPaste
    )
    .ok();
    terminal.show_cursor().ok();
    result
}

fn truncate_middle(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

impl App {
    async fn run_loop(
        &mut self,
        terminal: &mut Terminal<ratatui::backend::CrosstermBackend<Stdout>>,
        ui_tx: mpsc::Sender<UiMsg>,
        mut ui_rx: mpsc::Receiver<UiMsg>,
        auto_approve: bool,
    ) -> Result<i32> {
        loop {
            while let Ok(msg) = ui_rx.try_recv() {
                self.handle_msg(msg, &ui_tx);
            }
            if self.update_available.is_none() {
                let ready = self
                    .runtime
                    .as_ref()
                    .and_then(|rt| rt.pending_update.lock().ok().and_then(|mut g| g.take()));
                if let Some(version) = ready {
                    self.update_available = Some(version.clone());
                    self.push_toast(format!("update available: {} — run /update", version));
                }
            }
            terminal.draw(|f| self.render(f))?;
            if self.quit {
                break;
            }
            if event::poll(std::time::Duration::from_millis(90))? {
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        self.handle_key(key.code, key.modifiers, &ui_tx, auto_approve)
                            .await;
                    }
                    Event::Paste(text) => {
                        let mut handled = false;
                        if let Some(Modal::ApiKey { buffer, .. }) = &mut self.modal {
                            for c in text.chars() {
                                if !c.is_whitespace() {
                                    buffer.push(c);
                                }
                            }
                            handled = true;
                        }
                        if !handled && self.modal.is_none() {
                            self.insert_text(&text.replace('\r', ""));
                        }
                    }
                    Event::Mouse(mouse) => match mouse.kind {
                        MouseEventKind::ScrollUp => {
                            self.scroll_up = self.scroll_up.saturating_add(3)
                        }
                        MouseEventKind::ScrollDown => {
                            self.scroll_up = self.scroll_up.saturating_sub(3)
                        }
                        _ => {}
                    },
                    Event::Resize(_, _) => {}
                    _ => {}
                }
            }
            self.tick = self.tick.wrapping_add(1);
        }
        Ok(0)
    }

    fn handle_msg(&mut self, msg: UiMsg, _ui_tx: &mpsc::Sender<UiMsg>) {
        match msg {
            UiMsg::Agent(ev) => self.handle_agent(ev),
            UiMsg::Approval { request, responder } => {
                self.modal = Some(Modal::Approval {
                    request,
                    responder,
                    scroll: 0,
                });
            }
            UiMsg::TurnFinished {
                runtime,
                result,
                commit_draft,
            } => {
                self.busy = false;
                self.usage_turn = runtime.session.usage;
                self.last_selected_skills = runtime.last_selected_skills.clone();
                let final_text = match &result {
                    Ok(out) => out.final_text.clone(),
                    Err(e) => format!("error: {}", e),
                };
                let cancelled = result.as_ref().map(|o| o.cancelled).unwrap_or(false);
                self.runtime = Some(runtime);
                self.sync_theme_and_todos();
                if commit_draft && result.is_ok() {
                    let _ = cancelled;
                    let message = final_text
                        .lines()
                        .map(|l| l.trim().trim_matches(|c| c == '"' || c == '`' || c == '\''))
                        .find(|l| !l.is_empty())
                        .unwrap_or("chore: update code")
                        .to_string();
                    self.commit_pending = Some(message.clone());
                    let (tx, _rx) = oneshot::channel();
                    self.modal = Some(Modal::Approval {
                        request: ApprovalRequest {
                            tool: "git_commit".into(),
                            summary: format!("git commit -m \"{}\") (after git add -A)", message),
                            effect: "git_write",
                            diff: Some(axiom_core::context::cap_chars(
                                &crate::chatcmd::git_diff_text(
                                    &self.runtime.as_ref().unwrap().workspace,
                                ),
                                2500,
                            )),
                            path: None,
                        },
                        responder: tx,
                        scroll: 0,
                    });
                } else if !final_text.is_empty()
                    && !self
                        .entries
                        .iter()
                        .rev()
                        .take(3)
                        .any(|e| matches!(e, Entry::Assistant(t) if t == &final_text))
                {
                    self.entries.push(Entry::Assistant(final_text));
                }
                if cancelled {
                    self.entries.push(Entry::Notice("turn cancelled".into()));
                }
            }
            UiMsg::ShellFinished { runtime, output } => {
                self.busy = false;
                self.runtime = Some(runtime);
                self.entries.push(Entry::Output(output));
            }
            UiMsg::ModelsFetched { list, provider } => {
                self.modal = Some(Modal::Models {
                    list,
                    provider,
                    selected: 0,
                    query: String::new(),
                });
            }
            UiMsg::ModelsError { message } => {
                self.entries.push(Entry::Notice(message));
            }
            UiMsg::UpdateAvailable(info) => {
                self.open_update_approval(info);
            }
            UiMsg::UpdateNone(message) => {
                self.entries.push(Entry::Notice(message));
            }
            UiMsg::UpdateFinished { runtime, message } => {
                self.busy = false;
                self.runtime = Some(runtime);
                self.update_available = None;
                self.sync_theme_and_todos();
                self.push_toast("update installed — restart Axiom".into());
                self.entries.push(Entry::Output(message));
            }
        }
    }

    fn open_update_approval(&mut self, info: axiom_core::update::UpdateInfo) {
        let file_label = if info.file_name.is_empty() {
            info.download_url.clone()
        } else {
            info.file_name.clone()
        };
        let summary = format!(
            "install axiom-agent {} ({}) — restart Axiom afterwards",
            info.latest_version, file_label
        );
        let diff = if info.notes.trim().is_empty() {
            None
        } else {
            Some(axiom_core::context::cap_chars(&info.notes, 1800))
        };
        self.pending_update_info = Some(info);
        let (tx, _rx) = oneshot::channel();
        self.modal = Some(Modal::Approval {
            request: ApprovalRequest {
                tool: "self_update".into(),
                summary,
                effect: "write",
                diff,
                path: None,
            },
            responder: tx,
            scroll: 0,
        });
    }

    fn spawn_update_install(&mut self) {
        let Some(info) = self.pending_update_info.take() else {
            return;
        };
        let Some(rt) = self.runtime.take() else {
            self.pending_update_info = Some(info);
            return;
        };
        let Some(tx) = self.ui_tx.clone() else {
            self.runtime = Some(rt);
            self.pending_update_info = Some(info);
            return;
        };
        self.busy = true;
        self.entries.push(Entry::Notice(format!(
            "downloading axiom-agent {} …",
            info.latest_version
        )));
        tokio::spawn(async move {
            let message = match axiom_core::update::download_and_install(&info).await {
                Ok(detail) => format!(
                    "updated to axiom-agent {} — restart Axiom to finish ({})",
                    info.latest_version, detail
                ),
                Err(e) => format!("update failed: {}", e),
            };
            let _ = tx
                .send(UiMsg::UpdateFinished {
                    runtime: rt,
                    message,
                })
                .await;
        });
    }

    fn sync_theme_and_todos(&mut self) {
        if let Some(rt) = &self.runtime {
            self.theme = Theme::get(&rt.cfg.ui.theme);
            self.todos = rt.session.todos.clone();
        }
    }

    fn handle_agent(&mut self, ev: AgentEvent) {
        match ev {
            AgentEvent::TextDelta(delta) => match self.entries.last_mut() {
                Some(Entry::Assistant(text)) => text.push_str(&delta),
                _ => self.entries.push(Entry::Assistant(delta)),
            },
            AgentEvent::ToolStarted {
                id,
                name,
                arguments,
            } => {
                self.entries.push(Entry::Tool {
                    id,
                    name,
                    summary: crate::compact_json(&arguments),
                    output: String::new(),
                    status: ToolStatus::Running,
                    duration_ms: None,
                });
            }
            AgentEvent::ToolFinished {
                id,
                output,
                is_error,
                duration_ms,
                ..
            } => {
                for entry in self.entries.iter_mut().rev() {
                    if let Entry::Tool {
                        id: eid,
                        output: eout,
                        status,
                        duration_ms: edur,
                        ..
                    } = entry
                    {
                        if *eid == id {
                            *eout = output;
                            *status = if is_error {
                                ToolStatus::Error
                            } else {
                                ToolStatus::Done
                            };
                            *edur = Some(duration_ms);
                            break;
                        }
                    }
                }
            }
            AgentEvent::TodosUpdated(todos) => self.todos = todos,
            AgentEvent::UsageUpdated { session, .. } => self.usage_turn = session,
            AgentEvent::Notice(n) => {
                self.push_toast(n.clone());
                self.entries.push(Entry::Notice(n));
            }
            AgentEvent::ProofRecorded(p) => {
                let file = p.rsplit(['/', '\\']).next().unwrap_or(&p).to_string();
                self.push_toast(format!("proof recorded · {}", file));
                self.last_proof = p;
            }
        }
    }

    fn insert_text(&mut self, text: &str) {
        let byte_idx = char_to_byte(&self.input, self.cursor);
        self.input.insert_str(byte_idx, text);
        self.cursor += text.chars().count();
        self.refresh_completion();
    }

    fn refresh_completion(&mut self) {
        let ws = self
            .runtime
            .as_ref()
            .map(|r| r.workspace.clone())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        self.completion = compute_completion(&self.input, self.cursor, &ws);
        if let Some(c) = &mut self.completion {
            if c.selected >= c.items.len() {
                c.selected = 0;
            }
        }
    }

    async fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        ui_tx: &mpsc::Sender<UiMsg>,
        auto_approve: bool,
    ) {
        if self.modal.is_some() {
            self.handle_modal_key(code, modifiers);
            return;
        }
        let ctrl = modifiers.contains(KeyModifiers::CONTROL);
        match code {
            KeyCode::Char('c') if ctrl => {
                if self.busy {
                    self.cancel.store(true, Ordering::Relaxed);
                    self.entries.push(Entry::Notice("cancelling…".into()));
                } else {
                    self.quit = true;
                }
                return;
            }
            KeyCode::Char('l') if ctrl => {
                self.entries.clear();
                return;
            }
            KeyCode::Char('e') if ctrl => {
                self.expand_all = !self.expand_all;
                return;
            }
            KeyCode::Char('p') if ctrl => {
                if !self.busy {
                    self.modal = Some(Modal::Palette {
                        query: String::new(),
                        selected: 0,
                    });
                }
                return;
            }
            KeyCode::Char('j') if ctrl => {
                if !self.busy {
                    self.insert_text("\n");
                }
                return;
            }
            KeyCode::PageUp => {
                self.scroll_up = self.scroll_up.saturating_add(10);
                return;
            }
            KeyCode::PageDown => {
                self.scroll_up = self.scroll_up.saturating_sub(10);
                return;
            }
            _ => {}
        }
        match code {
            KeyCode::Enter => {
                if self.busy {
                    if modifiers.contains(KeyModifiers::ALT) {
                        self.insert_text("\n");
                    }
                    return;
                }
                if modifiers.contains(KeyModifiers::ALT) {
                    self.insert_text("\n");
                    return;
                }
                if self.accept_completion(true) {
                    return;
                }
                if self.input.ends_with('\\') {
                    self.input.pop();
                    self.cursor = self.cursor.saturating_sub(1);
                    self.insert_text("\n");
                    return;
                }
                self.submit(ui_tx, auto_approve).await;
            }
            KeyCode::Backspace => {
                if delete_before_cursor(&mut self.input, &mut self.cursor) {
                    self.refresh_completion();
                }
            }
            KeyCode::Delete => {
                if delete_at_cursor(&mut self.input, &mut self.cursor) {
                    self.refresh_completion();
                }
            }
            KeyCode::Left => {
                if ctrl {
                    self.cursor = prev_word(&self.input, self.cursor);
                } else {
                    self.cursor = self.cursor.saturating_sub(1);
                }
            }
            KeyCode::Right => {
                if ctrl {
                    self.cursor = next_word(&self.input, self.cursor);
                } else if self.cursor < self.input.chars().count() {
                    self.cursor += 1;
                }
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.input.chars().count(),
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.input.chars().count(),
            KeyCode::Char('u') if ctrl => {
                self.input.clear();
                self.cursor = 0;
                self.completion = None;
            }
            KeyCode::Char('w') if ctrl => {
                let start = prev_word(&self.input, self.cursor);
                let a = char_to_byte(&self.input, start);
                let b = char_to_byte(&self.input, self.cursor);
                self.input.replace_range(a..b, "");
                self.cursor = start;
            }
            KeyCode::Up => {
                if let Some(c) = &mut self.completion {
                    c.selected = nav_up(c.selected, c.items.len());
                } else if self.history_idx > 0 {
                    self.history_idx -= 1;
                    if let Some(h) = self.history.get(self.history_idx).cloned() {
                        self.input = h;
                        self.cursor = self.input.chars().count();
                    }
                }
            }
            KeyCode::Down => {
                if let Some(c) = &mut self.completion {
                    c.selected = nav_down(c.selected, c.items.len());
                } else if self.history_idx + 1 < self.history.len() {
                    self.history_idx += 1;
                    if let Some(h) = self.history.get(self.history_idx).cloned() {
                        self.input = h;
                        self.cursor = self.input.chars().count();
                    }
                }
            }
            KeyCode::Tab => {
                self.accept_completion(false);
            }
            KeyCode::Char(c) => {
                self.insert_text(&c.to_string());
            }
            _ => {}
        }
    }

    fn completion_is_exact(&self, kind: &CompletionKind, choice: &str) -> bool {
        let before = &self.input[..char_to_byte(&self.input, self.cursor)];
        match kind {
            CompletionKind::Command => {
                let token = before
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("");
                token == choice && !before.contains(' ')
            }
            CompletionKind::File => match before.rfind('@') {
                Some(at) => &before[at + 1..] == choice,
                None => false,
            },
        }
    }

    fn accept_completion(&mut self, submit_intent: bool) -> bool {
        let Some(comp) = self.completion.take() else {
            return false;
        };
        if comp.items.is_empty() {
            return false;
        }
        let choice = comp.items.get(comp.selected).cloned().unwrap_or_default();
        if submit_intent && comp.selected == 0 && self.completion_is_exact(&comp.kind, &choice) {
            return false;
        }
        match comp.kind {
            CompletionKind::Command => {
                self.input = format!("/{} ", choice);
                self.cursor = self.input.chars().count();
            }
            CompletionKind::File => {
                if let Some(at) = self.input[..char_to_byte(&self.input, self.cursor)].rfind('@') {
                    let mut next = self.input[..at].to_string();
                    next.push('@');
                    next.push_str(&choice);
                    next.push(' ');
                    next.push_str(&self.input[char_to_byte(&self.input, self.cursor)..]);
                    self.cursor = next[..next.rfind(' ').unwrap_or(next.len())]
                        .chars()
                        .count()
                        .min(next.chars().count());
                    self.input = next;
                    let space_pos = self.input[..char_to_byte(&self.input, self.cursor)]
                        .rfind(' ')
                        .map(|_| self.cursor)
                        .unwrap_or(self.cursor);
                    let _ = space_pos;
                    self.cursor += self.input.chars().take_while(|_| false).count();
                }
            }
        }
        self.completion = None;
        true
    }

    fn handle_modal_key(&mut self, code: KeyCode, _modifiers: KeyModifiers) {
        let action = match &mut self.modal {
            None => return,
            Some(Modal::Approval {
                responder, scroll, ..
            }) => match code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    Some(ApprovalDecision::AllowOnce)
                }
                KeyCode::Char('a') | KeyCode::Char('A') => Some(ApprovalDecision::AllowAlways),
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    Some(ApprovalDecision::Deny)
                }
                KeyCode::PageUp => {
                    *scroll = scroll.saturating_add(6);
                    None
                }
                KeyCode::PageDown => {
                    *scroll = scroll.saturating_sub(6);
                    None
                }
                _ => None,
            }
            .map(|d| (d, std::mem::replace(responder, oneshot::channel().0))),
            Some(Modal::Models {
                list,
                provider,
                selected,
                query,
            }) => {
                match code {
                    KeyCode::Esc => {
                        self.modal = None;
                        return;
                    }
                    KeyCode::Down => {
                        let filtered = filtered_models(list, query);
                        *selected = nav_down(*selected, filtered.len());
                    }
                    KeyCode::Up => {
                        let filtered = filtered_models(list, query);
                        *selected = nav_up(*selected, filtered.len());
                    }
                    KeyCode::PageDown => {
                        let filtered = filtered_models(list, query);
                        if !filtered.is_empty() {
                            *selected = (*selected + 10).min(filtered.len() - 1);
                        }
                    }
                    KeyCode::PageUp => {
                        *selected = selected.saturating_sub(10);
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        *selected = 0;
                    }
                    KeyCode::Enter => {
                        let filtered = filtered_models(list, query);
                        if let Some(model) = filtered.get(*selected).cloned() {
                            let provider = provider.clone();
                            if let Some(rt) = &mut self.runtime {
                                if *provider != rt.provider_id {
                                    let _ = rt.switch_provider(&provider, Some(&model));
                                } else {
                                    let _ = rt.set_model(&model);
                                }
                                self.entries.push(Entry::Notice(format!(
                                    "model set to {} ({})",
                                    model, provider
                                )));
                            }
                        }
                        self.modal = None;
                    }
                    KeyCode::Char(c) => {
                        query.push(c);
                        *selected = 0;
                    }
                    _ => {}
                }
                return;
            }
            Some(Modal::Palette { query, selected }) => {
                let filtered = palette_filtered(query);
                match code {
                    KeyCode::Esc => {
                        self.modal = None;
                    }
                    KeyCode::Down => {
                        *selected = nav_down(*selected, filtered.len());
                    }
                    KeyCode::Up => {
                        *selected = nav_up(*selected, filtered.len());
                    }
                    KeyCode::PageDown => {
                        if !filtered.is_empty() {
                            *selected = (*selected + 10).min(filtered.len() - 1);
                        }
                    }
                    KeyCode::PageUp => {
                        *selected = selected.saturating_sub(10);
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        *selected = 0;
                    }
                    KeyCode::Enter => {
                        if let Some(action) = filtered.get(*selected).cloned() {
                            self.modal = None;
                            self.run_palette_action(&action);
                        }
                    }
                    KeyCode::Char(c) => {
                        query.push(c);
                        *selected = 0;
                    }
                    _ => {}
                }
                return;
            }
            Some(Modal::Themes { selected }) => {
                let names = theme_names();
                match code {
                    KeyCode::Esc => {
                        self.modal = None;
                    }
                    KeyCode::Down => {
                        *selected = nav_down(*selected, names.len());
                    }
                    KeyCode::Up => {
                        *selected = nav_up(*selected, names.len());
                    }
                    KeyCode::Enter => {
                        let name = names[*selected].to_string();
                        if let Some(rt) = &mut self.runtime {
                            rt.cfg.ui.theme = name.clone();
                            axiom_core::config::save_config(&rt.cfg).ok();
                        }
                        self.theme = Theme::get(&name);
                        self.push_toast(format!("theme: {}", name));
                        self.modal = None;
                    }
                    _ => {}
                }
                return;
            }
            Some(Modal::ApiKey {
                provider,
                buffer,
                switch_after,
                ..
            }) => {
                match code {
                    KeyCode::Esc => {
                        self.modal = None;
                    }
                    KeyCode::Enter => {
                        let provider_id = provider.clone();
                        let secret = buffer.trim().to_string();
                        let do_switch = *switch_after;
                        if secret.is_empty() {
                        } else if axiom_core::creds::store_key(&provider_id, &secret) {
                            self.modal = None;
                            self.entries.push(Entry::Notice(format!(
                                "API key saved to keychain for {}",
                                provider_id
                            )));
                            self.push_toast(format!("key saved · {}", provider_id));
                            if do_switch {
                                self.switch_and_notice(&provider_id);
                            } else if self
                                .runtime
                                .as_ref()
                                .map(|rt| rt.provider_id == provider_id)
                                .unwrap_or(false)
                            {
                                if let Some(rt) = &mut self.runtime {
                                    let _ = rt.refresh_provider_key();
                                }
                            }
                        } else {
                            self.modal = None;
                            self.entries.push(Entry::Notice(
                                "keychain unavailable on this system — set the env var instead (see axiom auth status)"
                                    .into(),
                            ));
                        }
                    }
                    KeyCode::Backspace => {
                        buffer.pop();
                    }
                    KeyCode::Char(c) if !c.is_control() => {
                        buffer.push(c);
                    }
                    _ => {}
                }
                return;
            }
            Some(Modal::AddProvider {
                list,
                selected,
                query,
            }) => {
                match code {
                    KeyCode::Esc => {
                        self.modal = None;
                    }
                    KeyCode::Down => {
                        let filtered = filtered_presets(list, query);
                        *selected = nav_down(*selected, filtered.len());
                    }
                    KeyCode::Up => {
                        let filtered = filtered_presets(list, query);
                        *selected = nav_up(*selected, filtered.len());
                    }
                    KeyCode::PageDown => {
                        let filtered = filtered_presets(list, query);
                        if !filtered.is_empty() {
                            *selected = (*selected + 10).min(filtered.len() - 1);
                        }
                    }
                    KeyCode::PageUp => {
                        *selected = selected.saturating_sub(10);
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        *selected = 0;
                    }
                    KeyCode::Enter => {
                        let filtered = filtered_presets(list, query);
                        if let Some(choice) = filtered.get(*selected).cloned() {
                            let id = choice.id.clone();
                            match self
                                .runtime
                                .as_mut()
                                .map(|rt| rt.add_provider_from_preset(&id))
                            {
                                Some(Ok(())) => {
                                    let needs_key = self
                                        .runtime
                                        .as_ref()
                                        .map(|rt| rt.provider_needs_key(&id))
                                        .unwrap_or(false);
                                    if needs_key {
                                        self.open_key_modal(&id, true);
                                    } else {
                                        self.modal = None;
                                        self.switch_and_notice(&id);
                                    }
                                }
                                Some(Err(e)) => {
                                    self.modal = None;
                                    self.entries
                                        .push(Entry::Notice(format!("add provider failed: {}", e)));
                                }
                                None => {
                                    self.modal = None;
                                }
                            }
                        } else {
                            self.modal = None;
                        }
                    }
                    KeyCode::Char(c) => {
                        query.push(c);
                        *selected = 0;
                    }
                    _ => {}
                }
                return;
            }
            Some(Modal::Providers {
                list,
                selected,
                query,
            }) => {
                match code {
                    KeyCode::Esc => {
                        self.modal = None;
                    }
                    KeyCode::Down => {
                        let filtered = filtered_providers(list, query);
                        *selected = nav_down(*selected, filtered.len());
                    }
                    KeyCode::Up => {
                        let filtered = filtered_providers(list, query);
                        *selected = nav_up(*selected, filtered.len());
                    }
                    KeyCode::PageDown => {
                        let filtered = filtered_providers(list, query);
                        if !filtered.is_empty() {
                            *selected = (*selected + 10).min(filtered.len() - 1);
                        }
                    }
                    KeyCode::PageUp => {
                        *selected = selected.saturating_sub(10);
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        *selected = 0;
                    }
                    KeyCode::Enter => {
                        let filtered = filtered_providers(list, query);
                        if let Some(choice) = filtered.get(*selected).cloned() {
                            let needs_key = self
                                .runtime
                                .as_ref()
                                .map(|rt| rt.provider_needs_key(&choice.id))
                                .unwrap_or(false);
                            if needs_key {
                                self.open_key_modal(&choice.id.clone(), true);
                            } else {
                                self.modal = None;
                                self.switch_and_notice(&choice.id.clone());
                            }
                        } else {
                            self.modal = None;
                        }
                    }
                    KeyCode::Char(c) => {
                        query.push(c);
                        *selected = 0;
                    }
                    _ => {}
                }
                return;
            }
            Some(Modal::Help { scroll }) | Some(Modal::Diff { scroll, .. }) => {
                match code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.modal = None;
                    }
                    KeyCode::PageUp | KeyCode::Up => *scroll = scroll.saturating_add(4),
                    KeyCode::PageDown | KeyCode::Down => *scroll = scroll.saturating_sub(4),
                    KeyCode::Char('g') => *scroll = 0,
                    _ => {}
                }
                return;
            }
        };
        if let Some((decision, responder)) = action {
            let _ = responder.send(decision);
            let is_commit = self.commit_pending.is_some();
            let is_update = self.pending_update_info.is_some();
            self.modal = None;
            if is_update && decision != ApprovalDecision::Deny {
                self.spawn_update_install();
            } else if is_update {
                self.pending_update_info = None;
                self.entries.push(Entry::Notice("update cancelled".into()));
            } else if is_commit && decision != ApprovalDecision::Deny {
                self.run_pending_commit();
            } else if is_commit {
                self.commit_pending = None;
                self.entries.push(Entry::Notice("commit cancelled".into()));
            }
        }
    }

    fn open_providers_modal(&mut self) {
        let Some(rt) = &self.runtime else {
            return;
        };
        let list = provider_choices(&rt.cfg);
        if list.is_empty() {
            self.entries.push(Entry::Notice(
                "no providers configured — run axiom onboarding".into(),
            ));
            return;
        }
        let selected = list.iter().position(|c| c.active).unwrap_or(0);
        self.modal = Some(Modal::Providers {
            list,
            selected,
            query: String::new(),
        });
    }

    fn open_key_modal(&mut self, provider_id: &str, switch_after: bool) {
        let Some(rt) = &self.runtime else {
            return;
        };
        let Some(profile) = rt.cfg.providers.get(provider_id) else {
            self.entries.push(Entry::Notice(format!(
                "unknown provider {} — see /provider",
                provider_id
            )));
            return;
        };
        let env_name = profile.api_key_env.clone().unwrap_or_else(|| {
            format!(
                "AXIOM_{}_API_KEY",
                provider_id.to_ascii_uppercase().replace('-', "_")
            )
        });
        self.modal = Some(Modal::ApiKey {
            provider: provider_id.to_string(),
            env_name,
            buffer: String::new(),
            switch_after,
        });
    }

    fn open_add_provider_modal(&mut self, initial_query: &str) {
        let Some(rt) = &self.runtime else {
            return;
        };
        let list = preset_choices(&rt.cfg);
        let filtered = filtered_presets(&list, initial_query);
        let selected = filtered
            .iter()
            .position(|c| c.id == rt.cfg.active_provider)
            .unwrap_or(0);
        self.modal = Some(Modal::AddProvider {
            list,
            selected,
            query: initial_query.to_string(),
        });
    }

    fn switch_and_notice(&mut self, id: &str) {
        match self.runtime.as_mut().map(|rt| rt.switch_provider(id, None)) {
            Some(Ok(())) => {
                let model = self
                    .runtime
                    .as_ref()
                    .map(|rt| rt.model())
                    .unwrap_or_default();
                self.push_toast(format!("provider: {}", id));
                self.entries.push(Entry::Notice(format!(
                    "provider set to {} (model {})",
                    id, model
                )));
            }
            Some(Err(e)) => {
                self.entries
                    .push(Entry::Notice(format!("provider switch failed: {}", e)));
            }
            None => {}
        }
    }

    fn run_palette_action(&mut self, id: &str) {
        match id {
            "key" => {
                let target = self
                    .runtime
                    .as_ref()
                    .map(|rt| rt.provider_id.clone())
                    .unwrap_or_default();
                if !target.is_empty() {
                    self.open_key_modal(&target, false);
                }
            }
            "add_provider" => self.open_add_provider_modal(""),
            "provider" => self.open_providers_modal(),
            "model" => {
                if let Some(tx) = self.ui_tx.clone() {
                    self.spawn_models_fetch(tx);
                }
            }
            "theme" => {
                let names = theme_names();
                let current = self.theme.name.clone();
                let selected = names.iter().position(|n| *n == current).unwrap_or(0);
                self.modal = Some(Modal::Themes { selected });
            }
            "plan" | "build" => {
                let mode = if id == "plan" {
                    Mode::Plan
                } else {
                    Mode::Build
                };
                if let Some(rt) = &mut self.runtime {
                    rt.session.mode = mode;
                    rt.save().ok();
                }
                self.entries
                    .push(Entry::Notice(format!("{} mode on", mode.label())));
            }
            "new" => {
                if let Some(rt) = &self.runtime {
                    let session = axiom_core::session::Session::new(
                        &rt.workspace,
                        &rt.provider_id.clone(),
                        &rt.model(),
                    );
                    axiom_core::session::save_session(&session).ok();
                    if let Some(runtime) = &mut self.runtime {
                        runtime.session = session;
                    }
                    self.entries.clear();
                    self.push_toast("new session".into());
                }
            }
            "sessions" => match axiom_core::session::list_sessions() {
                Ok(list) if !list.is_empty() => {
                    let mut text = String::from("Sessions (newest first):\n\n");
                    for item in list.iter().take(15) {
                        text.push_str(&format!(
                            "  {}  {}  [{} {}] turns={}\n",
                            item.id, item.title, item.provider, item.model, item.turns
                        ));
                    }
                    self.entries.push(Entry::Output(text));
                }
                Ok(_) => self
                    .entries
                    .push(Entry::Notice("no saved sessions yet".into())),
                Err(e) => self.entries.push(Entry::Notice(format!("error: {}", e))),
            },
            "diff" => {
                if let Some(rt) = &self.runtime {
                    let text = crate::chatcmd::git_diff_text(&rt.workspace);
                    self.modal = Some(Modal::Diff { text, scroll: 0 });
                }
            }
            "compact" => {
                if let Some(rt) = &mut self.runtime {
                    let cap = rt.cfg.agent.max_context_tokens;
                    rt.session.messages =
                        axiom_core::agent::compact_messages(&rt.session.messages, cap / 2);
                    rt.save().ok();
                    self.entries.push(Entry::Notice("history compacted".into()));
                }
            }
            "lens" | "proof" => {
                if let Some(rt) = &mut self.runtime {
                    if id == "lens" {
                        rt.session.lens_enabled = !rt.session.lens_enabled;
                    } else {
                        rt.session.proof_enabled = !rt.session.proof_enabled;
                    }
                    rt.save().ok();
                    let on = if id == "lens" {
                        rt.session.lens_enabled
                    } else {
                        rt.session.proof_enabled
                    };
                    self.entries.push(Entry::Notice(format!(
                        "{} {}",
                        id,
                        if on { "on" } else { "off" }
                    )));
                }
            }
            "clear" => self.entries.clear(),
            "help" => self.modal = Some(Modal::Help { scroll: 0 }),
            "export" => {
                if let Some(rt) = &self.runtime {
                    let dir = rt.workspace.join(".axiom");
                    if std::fs::create_dir_all(&dir).is_ok() {
                        let short: String = rt.session.id.chars().take(16).collect();
                        let path = dir.join(format!("session-{}.md", short));
                        if std::fs::write(&path, crate::chatcmd::export_markdown(rt)).is_ok() {
                            self.push_toast(format!("exported: {}", path.display()));
                        }
                    }
                }
            }
            "doctor" => {
                if let Some(rt) = &self.runtime {
                    self.entries
                        .push(Entry::Output(crate::commands::doctor_text(rt)));
                }
            }
            "cost" => {
                if let Some(rt) = &self.runtime {
                    self.entries
                        .push(Entry::Output(crate::commands::cost_text(rt)));
                }
            }
            "update" => {
                let Some(tx) = self.ui_tx.clone() else {
                    return;
                };
                let channel = self
                    .runtime
                    .as_ref()
                    .map(|rt| rt.cfg.update.channel.clone())
                    .unwrap_or_else(|| "stable".into());
                self.push_toast("checking for updates…".into());
                tokio::spawn(async move {
                    match axiom_core::update::check_for_update(axiom_core::VERSION, &channel).await
                    {
                        Ok(info) if info.update_available => {
                            let _ = tx.send(UiMsg::UpdateAvailable(info)).await;
                        }
                        Ok(info) => {
                            let _ = tx
                                .send(UiMsg::UpdateNone(format!(
                                    "axiom-agent {} is up to date (latest {})",
                                    axiom_core::VERSION,
                                    info.latest_version
                                )))
                                .await;
                        }
                        Err(e) => {
                            let _ = tx
                                .send(UiMsg::UpdateNone(format!("update check failed: {}", e)))
                                .await;
                        }
                    }
                });
            }
            "quit" => self.quit = true,
            _ => {}
        }
    }

    fn run_pending_commit(&mut self) {
        let Some(message) = self.commit_pending.take() else {
            return;
        };
        let Some(rt) = &self.runtime else { return };
        let ws = rt.workspace.clone();
        let add = std::process::Command::new("git")
            .args(["add", "-A"])
            .current_dir(&ws)
            .output();
        match add {
            Ok(o) if o.status.success() => {
                let commit = std::process::Command::new("git")
                    .args(["commit", "-m", &message])
                    .current_dir(&ws)
                    .output();
                match commit {
                    Ok(o) if o.status.success() => self
                        .entries
                        .push(Entry::Notice(format!("committed: {}", message))),
                    Ok(o) => self.entries.push(Entry::Notice(format!(
                        "commit failed: {}",
                        String::from_utf8_lossy(&o.stderr).trim()
                    ))),
                    Err(e) => self
                        .entries
                        .push(Entry::Notice(format!("commit failed: {}", e))),
                }
            }
            Ok(o) => self.entries.push(Entry::Notice(format!(
                "git add failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ))),
            Err(e) => self
                .entries
                .push(Entry::Notice(format!("commit failed: {}", e))),
        }
    }

    async fn submit(&mut self, ui_tx: &mpsc::Sender<UiMsg>, auto_approve: bool) {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.history.push(text.clone());
        self.history_idx = self.history.len();
        self.input.clear();
        self.cursor = 0;
        self.completion = None;
        self.scroll_up = 0;
        self.entries.push(Entry::User(text.clone()));

        if let Some(cmd) = is_bang_shell(&text) {
            self.spawn_shell(cmd, ui_tx.clone());
            return;
        }
        if let Some((cmd, args)) = parse_slash(&text) {
            if cmd == "help" {
                self.modal = Some(Modal::Help { scroll: 0 });
                return;
            }
            if cmd == "key" {
                let target = args
                    .split_whitespace()
                    .next()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        self.runtime
                            .as_ref()
                            .map(|rt| rt.provider_id.clone())
                            .unwrap_or_default()
                    });
                if target.is_empty() {
                    self.entries
                        .push(Entry::Notice("no active provider — /provider first".into()));
                } else {
                    self.open_key_modal(&target, false);
                }
                return;
            }
            if (cmd == "provider" || cmd == "providers") && args.trim() == "add" {
                self.open_add_provider_modal("");
                return;
            }
            if (cmd == "provider" || cmd == "providers") && args.trim().starts_with("add ") {
                let initial = args.trim()[4..].trim().to_string();
                self.open_add_provider_modal(&initial);
                return;
            }
            if (cmd == "provider" || cmd == "providers") && args.is_empty() {
                let has_providers = self
                    .runtime
                    .as_ref()
                    .map(|rt| !rt.cfg.providers.is_empty())
                    .unwrap_or(false);
                if has_providers {
                    self.open_providers_modal();
                } else {
                    self.entries.push(Entry::Notice(
                        "no providers configured — run axiom onboarding".into(),
                    ));
                }
                return;
            }
            if cmd == "theme" && args.is_empty() {
                let names = theme_names();
                let current = self.theme.name.clone();
                let selected = names.iter().position(|n| *n == current).unwrap_or(0);
                self.modal = Some(Modal::Themes { selected });
                return;
            }
            let result = {
                let Some(rt) = self.runtime.as_mut() else {
                    return;
                };
                handle_slash(rt, &cmd, &args, &theme_names()).await
            };
            match result {
                Ok(SlashResult::Exit) => self.quit = true,
                Ok(SlashResult::Clear) => self.entries.clear(),
                Ok(SlashResult::Message(m)) => self.entries.push(Entry::Output(m)),
                Ok(SlashResult::ThemeChanged) => {
                    self.sync_theme_and_todos();
                    self.entries.push(Entry::Notice("theme updated".into()));
                }
                Ok(SlashResult::PickModel) => self.spawn_models_fetch(ui_tx.clone()),
                Ok(SlashResult::ViewDiff(t)) => {
                    self.modal = Some(Modal::Diff { text: t, scroll: 0 })
                }
                Ok(SlashResult::Turn { prompt, mode }) => {
                    self.entries.push(Entry::User(prompt.clone()));
                    self.spawn_turn(prompt, mode, true, false, ui_tx.clone(), auto_approve);
                }
                Ok(SlashResult::ConfirmUpdate(info)) => {
                    self.open_update_approval(info);
                }
                Ok(SlashResult::DraftCommit) => {
                    let prompt = "Write exactly one git commit subject line (max 72 chars) for the current uncommitted changes. Output only the subject line, no quotes, no preamble.".to_string();
                    self.spawn_turn(prompt, Mode::Plan, false, true, ui_tx.clone(), auto_approve);
                }
                Ok(SlashResult::Multi) => self.entries.push(Entry::Notice(
                    "multiline is native here: Alt+Enter for a new line".into(),
                )),
                Err(e) => self.entries.push(Entry::Notice(format!("error: {}", e))),
            }
            return;
        }
        let mode = self
            .runtime
            .as_ref()
            .map(|r| r.session.mode)
            .unwrap_or(Mode::Build);
        self.spawn_turn(text, mode, true, false, ui_tx.clone(), auto_approve);
    }

    fn spawn_shell(&mut self, command: String, ui_tx: mpsc::Sender<UiMsg>) {
        let Some(rt) = self.runtime.take() else {
            return;
        };
        self.busy = true;
        let approver: Arc<dyn Approver> = Arc::new(TuiApprover { tx: ui_tx.clone() });
        tokio::spawn(async move {
            let rt = rt;
            let output = match rt.run_bang_shell(&command, Some(approver)).await {
                Ok(o) => o,
                Err(e) => format!("shell error: {}", e),
            };
            let _ = ui_tx
                .send(UiMsg::ShellFinished {
                    runtime: rt,
                    output,
                })
                .await;
        });
    }

    fn spawn_models_fetch(&mut self, ui_tx: mpsc::Sender<UiMsg>) {
        let Some(rt) = &self.runtime else { return };
        let Some(profile) = rt.profile() else {
            self.entries
                .push(Entry::Notice("no active provider".into()));
            return;
        };
        let pid = rt.provider_id.clone();
        let key = axiom_core::creds::resolve_key(&pid, &profile);
        tokio::spawn(async move {
            match axiom_core::llm::fetch_models(&pid, &profile, key).await {
                Ok(models) => {
                    let list: Vec<String> = models.into_iter().map(|m| m.id).collect();
                    let _ = ui_tx
                        .send(UiMsg::ModelsFetched {
                            list,
                            provider: pid,
                        })
                        .await;
                }
                Err(e) => {
                    let _ = ui_tx
                        .send(UiMsg::ModelsError {
                            message: format!("could not list models: {}", e),
                        })
                        .await;
                }
            }
        });
    }

    fn spawn_turn(
        &mut self,
        prompt: String,
        mode: Mode,
        tools_enabled: bool,
        commit_draft: bool,
        ui_tx: mpsc::Sender<UiMsg>,
        _auto_approve: bool,
    ) {
        let Some(mut rt) = self.runtime.take() else {
            return;
        };
        let profile: Option<ProviderProfile> = rt.profile();
        let _ = profile;
        self.busy = true;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let approver: Arc<dyn Approver> = Arc::new(TuiApprover { tx: ui_tx.clone() });
        let (event_tx, mut event_rx) = mpsc::channel::<AgentEvent>(4096);
        let fwd_tx = ui_tx.clone();
        let forwarder = tokio::spawn(async move {
            while let Some(ev) = event_rx.recv().await {
                if fwd_tx.send(UiMsg::Agent(ev)).await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            for w in &rt.mcp_warnings {
                let _ = event_tx.try_send(AgentEvent::Notice(w.clone()));
            }
            let result = rt
                .execute_turn(
                    &prompt,
                    mode,
                    tools_enabled,
                    false,
                    Some(approver),
                    event_tx.clone(),
                    cancel,
                )
                .await;
            drop(event_tx);
            let _ = forwarder.await;
            let result = result.map_err(|e| e.to_string());
            let _ = ui_tx
                .send(UiMsg::TurnFinished {
                    runtime: rt,
                    result,
                    commit_draft,
                })
                .await;
        });
    }
}

fn delete_before_cursor(input: &mut String, cursor: &mut usize) -> bool {
    if *cursor == 0 || input.is_empty() {
        return false;
    }
    let byte_idx = char_to_byte(input, *cursor - 1);
    if byte_idx >= input.len() {
        return false;
    }
    input.remove(byte_idx);
    *cursor -= 1;
    true
}

fn delete_at_cursor(input: &mut String, cursor: &mut usize) -> bool {
    if *cursor >= input.chars().count() {
        return false;
    }
    let byte_idx = char_to_byte(input, *cursor);
    if byte_idx >= input.len() {
        return false;
    }
    input.remove(byte_idx);
    true
}

fn nav_down(selected: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        (selected + 1) % len
    }
}

fn nav_up(selected: usize, len: usize) -> usize {
    if len == 0 || selected == 0 {
        len.saturating_sub(1)
    } else {
        selected - 1
    }
}

fn window_start(selected: usize, len: usize, window: usize) -> usize {
    if len <= window || window == 0 {
        return 0;
    }
    selected.saturating_sub(window / 2).min(len - window)
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or_else(|| s.len())
}

fn prev_word(s: &str, cursor: usize) -> usize {
    let chars: Vec<char> = s.chars().collect();
    let mut i = cursor.min(chars.len());
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    while i > 0 && !chars[i - 1].is_whitespace() {
        i -= 1;
    }
    i
}

fn next_word(s: &str, cursor: usize) -> usize {
    let chars: Vec<char> = s.chars().collect();
    let mut i = cursor.min(chars.len());
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    while i < chars.len() && !chars[i].is_whitespace() {
        i += 1;
    }
    i
}

fn palette_filtered(query: &str) -> Vec<String> {
    let q = query.to_ascii_lowercase();
    PALETTE_ACTIONS
        .iter()
        .filter(|(id, label, hint)| {
            q.is_empty()
                || id.contains(&q)
                || label.to_ascii_lowercase().contains(&q)
                || hint.to_ascii_lowercase().contains(&q)
        })
        .map(|(id, _, _)| id.to_string())
        .collect()
}

fn filtered_models(list: &[String], query: &str) -> Vec<String> {
    let q = query.to_ascii_lowercase();
    list.iter()
        .filter(|m| q.is_empty() || m.to_ascii_lowercase().contains(&q))
        .cloned()
        .collect()
}

const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

impl App {
    fn render(&mut self, frame: &mut ratatui::Frame) {
        let area = frame.area();
        let theme = self.theme.clone();
        frame.render_widget(Block::default().style(Style::default().bg(theme.bg)), area);
        let branch = self
            .runtime
            .as_ref()
            .and_then(|r| axiom_core::context::git_branch(&r.workspace))
            .unwrap_or_default();
        let (provider, model, mode_label, workspace_name) = match &self.runtime {
            Some(rt) => (
                rt.provider_id.clone(),
                rt.model(),
                rt.session.mode.label().to_string(),
                short_path(&rt.workspace),
            ),
            None => ("…".into(), "…".into(), "build".into(), "…".into()),
        };
        let input_lines = self.input.lines().count().max(1);
        let input_height = (input_lines + 2).clamp(3, 8) as u16;
        let todos_height: u16 = if self.todos.is_empty() {
            0
        } else if self.todos.len() > 4 {
            5
        } else {
            self.todos.len() as u16
        };
        let mut constraints = vec![Constraint::Length(1), Constraint::Min(0)];
        if todos_height > 0 {
            constraints.push(Constraint::Length(todos_height));
        }
        constraints.push(Constraint::Length(input_height));
        constraints.push(Constraint::Length(1));
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);
        self.render_header(
            frame,
            chunks[0],
            &theme,
            &provider,
            &model,
            &workspace_name,
            &branch,
        );
        let content_w = if area.width > 116 { 112 } else { area.width };
        let content_x = area.x + area.width.saturating_sub(content_w) / 2;
        let content_rect = Rect {
            x: content_x,
            y: chunks[1].y,
            width: content_w,
            height: chunks[1].height,
        };
        self.render_transcript(frame, content_rect, &theme);
        self.render_toasts(frame, content_rect, &theme);
        let mut idx = 2usize;
        if todos_height > 0 {
            self.render_todos(frame, chunks[idx], &theme);
            idx += 1;
        }
        let input_rect = Rect {
            x: content_x,
            y: chunks[idx].y,
            width: content_w,
            height: chunks[idx].height,
        };
        let cursor_pos = self.render_input(frame, input_rect, &theme, &mode_label, &model);
        if let Some(c) = &self.completion {
            self.render_completion(frame, input_rect, content_rect, c, &theme);
        }
        frame.set_cursor_position(cursor_pos);
        self.render_status(
            frame,
            chunks[idx + 1],
            &theme,
            &provider,
            &model,
            &mode_label,
        );
        if self.modal.is_some() {
            self.render_modal(frame, area, &theme);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_header(
        &self,
        frame: &mut ratatui::Frame,
        area: Rect,
        theme: &Theme,
        provider: &str,
        model: &str,
        workspace: &str,
        branch: &str,
    ) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(area);
        let left = Line::from(vec![
            Span::styled(" ◆ AXIOM ", theme.bold(theme.accent)),
            Span::styled(format!("v{}  ", axiom_core::VERSION), theme.dim()),
            Span::styled(workspace.to_string(), theme.fg(theme.text)),
            Span::styled(
                if branch.is_empty() {
                    String::new()
                } else {
                    format!("  ⎇ {}", branch)
                },
                theme.dim(),
            ),
        ]);
        frame.render_widget(Paragraph::new(left), cols[0]);
        let right = Line::from(vec![
            Span::styled(format!("{} · ", provider), theme.dim()),
            Span::styled(model.to_string(), theme.bold(theme.accent2)),
            Span::styled(" ", theme.dim()),
        ]);
        frame.render_widget(Paragraph::new(right).alignment(Alignment::Right), cols[1]);
    }

    fn render_transcript(&mut self, frame: &mut ratatui::Frame, area: Rect, theme: &Theme) {
        let has_user = self.entries.iter().any(|e| matches!(e, Entry::User(_)));
        if !has_user {
            self.render_home(frame, area, theme);
            return;
        }
        let width = area.width.saturating_sub(2) as usize;
        let mut lines: Vec<Line> = Vec::new();
        for entry in &self.entries {
            lines.extend(self.entry_lines(entry, theme, width.max(10)));
            lines.push(Line::raw(""));
        }
        let height = area.height as usize;
        let total = lines.len();
        let max_scroll = total.saturating_sub(height);
        let start = max_scroll.saturating_sub(self.scroll_up.min(max_scroll));
        if self.scroll_up > max_scroll {
            self.scroll_up = max_scroll;
        }
        let visible: Vec<Line> = lines.into_iter().skip(start).take(height).collect();
        frame.render_widget(
            Paragraph::new(visible).style(Style::default().bg(theme.bg)),
            area,
        );
    }

    fn render_home(&self, frame: &mut ratatui::Frame, area: Rect, theme: &Theme) {
        frame.render_widget(
            Paragraph::new("").style(Style::default().bg(theme.bg)),
            area,
        );
        let logo = [
            " ████   ██  ██   ████   ████   ██   ██",
            "██  ██   ████    ██   ██  ██  ███ ███",
            "██████    ██     ██   ██  ██  ██ █ ██",
            "██  ██   ████    ██   ██  ██  ██   ██",
            "██  ██  ██  ██  ████   ████   ██   ██",
        ];
        let (provider, model, workspace_name) = match &self.runtime {
            Some(rt) => (
                rt.provider_id.clone(),
                rt.model(),
                short_path(&rt.workspace),
            ),
            None => ("…".into(), "…".into(), "…".into()),
        };
        let mut lines: Vec<Line> = Vec::new();
        for row in logo {
            lines.push(Line::from(Span::styled(
                row.to_string(),
                theme.bold(theme.accent),
            )));
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("terminal coding agent · v{}", axiom_core::VERSION),
            theme.dim(),
        )));
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("{} · {} · {}", provider, model, workspace_name),
            theme.fg(theme.accent2),
        )));
        lines.push(Line::raw(""));
        lines.push(Line::raw(""));
        for tip in [
            "/help        every command",
            "/model       switch model (or Ctrl+P)",
            "@file        attach a file to your message",
            "!shell       run a shell command directly",
            "ctrl+p       command palette",
        ] {
            lines.push(Line::from(Span::styled(format!("  {}", tip), theme.dim())));
        }
        let block_height = lines.len() as u16;
        let start_y = area.y + area.height.saturating_sub(block_height) / 3;
        for (i, line) in lines.into_iter().enumerate() {
            let rect = Rect {
                x: area.x,
                y: start_y + i as u16,
                width: area.width,
                height: 1,
            };
            if rect.y < area.y + area.height {
                frame.render_widget(Paragraph::new(line).alignment(Alignment::Center), rect);
            }
        }
    }

    fn render_todos(&self, frame: &mut ratatui::Frame, area: Rect, theme: &Theme) {
        let mut lines: Vec<Line> = Vec::new();
        for todo in self.todos.iter().take(4) {
            let (mark, style) = if todo.done {
                ("☑", theme.dim().add_modifier(Modifier::CROSSED_OUT))
            } else {
                ("☐", theme.fg(theme.text))
            };
            lines.push(Line::from(vec![
                Span::styled(format!(" {} ", mark), theme.fg(theme.accent)),
                Span::styled(
                    truncate_middle(&todo.text, area.width.saturating_sub(6) as usize),
                    style,
                ),
            ]));
        }
        if self.todos.len() > 4 {
            lines.push(Line::from(Span::styled(
                format!("  … +{} more", self.todos.len() - 4),
                theme.dim(),
            )));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(theme.bg)),
            area,
        );
    }

    fn render_toasts(&mut self, frame: &mut ratatui::Frame, area: Rect, theme: &Theme) {
        self.toasts
            .retain(|(_, at)| at.elapsed() < std::time::Duration::from_secs(4));
        if self.toasts.is_empty() {
            return;
        }
        let w = 48u16.min(area.width);
        let h = (self.toasts.len() + 2) as u16;
        let rect = Rect {
            x: area.x + area.width.saturating_sub(w + 1),
            y: area.y,
            width: w,
            height: h.min(area.height),
        };
        let lines: Vec<Line> = self
            .toasts
            .iter()
            .map(|(msg, _)| {
                Line::from(Span::styled(
                    format!(" {}", truncate_middle(msg, 44)),
                    theme.fg(theme.text),
                ))
            })
            .collect();
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(theme.fg(theme.border))
            .style(Style::default().bg(theme.panel));
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }

    fn push_toast(&mut self, message: String) {
        self.toasts.push((message, std::time::Instant::now()));
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    fn entry_lines(&self, entry: &Entry, theme: &Theme, width: usize) -> Vec<Line<'static>> {
        match entry {
            Entry::User(text) => {
                let bg = Style::default().bg(theme.panel);
                let bar = Span::styled("▌", Style::default().fg(theme.user).bg(theme.panel));
                let mut out = Vec::new();
                for w in wrap_text(text, width.saturating_sub(4)) {
                    let disp: usize = w
                        .chars()
                        .map(|c| UnicodeWidthChar::width(c).unwrap_or(0))
                        .sum();
                    let pad = width.saturating_sub(2 + disp);
                    out.push(Line::from(vec![
                        bar.clone(),
                        Span::styled(
                            format!(" {} {}", w, " ".repeat(pad)),
                            Style::default().fg(theme.text).bg(theme.panel),
                        ),
                    ]));
                }
                let _ = bg;
                out
            }
            Entry::Assistant(text) => md_lines(text, theme, width),
            Entry::Notice(text) => wrap_text(text, width)
                .into_iter()
                .map(|l| {
                    Line::from(vec![
                        Span::styled(" • ", theme.fg(theme.accent)),
                        Span::styled(l, theme.dim()),
                    ])
                })
                .collect(),
            Entry::Output(text) => {
                let mut out = Vec::new();
                for raw in text.lines() {
                    for w in wrap_text(raw, width.saturating_sub(2)) {
                        out.push(Line::from(vec![
                            Span::styled("  ", theme.dim()),
                            diff_span(&w, theme),
                        ]));
                    }
                }
                if out.is_empty() {
                    out.push(Line::raw(""));
                }
                out
            }
            Entry::Tool {
                name,
                summary,
                output,
                status,
                duration_ms,
                ..
            } => {
                let (icon, color) = match status {
                    ToolStatus::Running => (
                        SPINNER[(self.tick as usize / 3) % SPINNER.len()].to_string(),
                        theme.accent,
                    ),
                    ToolStatus::Done => ("✓".into(), theme.success),
                    ToolStatus::Error => ("✗".into(), theme.error),
                };
                let dur = duration_ms.map(|d| format!("{}ms", d)).unwrap_or_default();
                let summary_text = truncate_middle(summary, 90);
                let left_plain = format!(" {} {}  {}", icon, name, summary_text);
                let left_width: usize = left_plain
                    .chars()
                    .map(|c| UnicodeWidthChar::width(c).unwrap_or(0))
                    .sum();
                let pad = width
                    .saturating_sub(left_width + dur.chars().count() + 2)
                    .max(1);
                let mut out = vec![Line::from(vec![
                    Span::styled(format!(" {} ", icon), theme.bold(color)),
                    Span::styled(name.clone(), theme.bold(theme.tool)),
                    Span::styled(format!("  {}", summary_text), theme.dim()),
                    Span::styled(" ".repeat(pad), theme.dim()),
                    Span::styled(dur, theme.dim()),
                ])];
                let out_lines: Vec<&str> = output.lines().collect();
                let show = if self.expand_all {
                    out_lines.len()
                } else {
                    out_lines.len().min(6)
                };
                for raw in out_lines.iter().take(show) {
                    for w in wrap_text(raw, width.saturating_sub(3)) {
                        out.push(Line::from(vec![
                            Span::styled("  │ ", theme.dim()),
                            diff_span(&w, theme),
                        ]));
                    }
                }
                if !self.expand_all && out_lines.len() > 6 {
                    out.push(Line::from(Span::styled(
                        format!(
                            "  … +{} more lines (Ctrl+E expand · /show for full spill)",
                            out_lines.len() - 6
                        ),
                        theme.dim(),
                    )));
                }
                out
            }
        }
    }

    fn render_input(
        &self,
        frame: &mut ratatui::Frame,
        area: Rect,
        theme: &Theme,
        mode_label: &str,
        model: &str,
    ) -> (u16, u16) {
        let is_plan = mode_label == "plan";
        let border_color = if is_plan { theme.accent2 } else { theme.accent };
        let block = Block::default()
            .title(Span::styled(
                format!(" {} · {} ", mode_label, model),
                theme.bold(border_color),
            ))
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(theme.fg(border_color))
            .style(Style::default().bg(theme.panel));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if self.input.is_empty() {
            let lines = vec![Line::from(vec![
                Span::styled("❯ ", theme.bold(border_color)),
                Span::styled(
                    "Ask anything…  (/ commands · @ attaches a file · ! runs a shell command)",
                    theme.dim().add_modifier(Modifier::ITALIC),
                ),
            ])];
            frame.render_widget(Paragraph::new(lines), inner);
            return (inner.x + 2, inner.y);
        }
        let wrapped = wrap_text(&self.input, (inner.width.max(1)) as usize);
        let mut lines: Vec<Line> = Vec::new();
        let cursor_row = cursor_visual_row(&self.input, self.cursor, inner.width.max(1) as usize);
        let mut remaining = self.cursor;
        let mut cursor_offset = 0usize;
        for (i, w) in wrapped.iter().enumerate() {
            let wlen = w.chars().count();
            let mut spans = Vec::new();
            if i == cursor_row {
                spans.push(Span::styled("❯ ", theme.bold(border_color)));
                let local = remaining.min(wlen);
                let before: String = w.chars().take(local).collect();
                let cursor_char = w
                    .chars()
                    .nth(local)
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| " ".into());
                let after: String = w.chars().skip(local + 1).collect();
                if !before.is_empty() {
                    spans.push(Span::styled(before, theme.fg(theme.text)));
                }
                spans.push(Span::styled(
                    cursor_char,
                    Style::default()
                        .fg(theme.bg)
                        .bg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ));
                if !after.is_empty() {
                    spans.push(Span::styled(after, theme.fg(theme.text)));
                }
                cursor_offset = 2 + local;
            } else {
                spans.push(Span::styled("  ", theme.dim()));
                spans.push(Span::styled(w.clone(), theme.fg(theme.text)));
            }
            remaining = remaining.saturating_sub(wlen);
            lines.push(Line::from(spans));
        }
        if lines.is_empty() {
            lines.push(Line::from(vec![
                Span::styled("❯ ", theme.bold(border_color)),
                Span::styled("type a message, /help for commands…", theme.dim()),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
        let y = inner.y + (cursor_row.min(inner.height.saturating_sub(1) as usize)) as u16;
        let x = inner.x + (cursor_offset.min(inner.width.saturating_sub(1) as usize)) as u16;
        (x, y)
    }

    fn render_completion(
        &self,
        frame: &mut ratatui::Frame,
        _input_area: Rect,
        transcript_area: Rect,
        comp: &Completion,
        theme: &Theme,
    ) {
        let start = window_start(comp.selected, comp.items.len(), 8);
        let show: Vec<&String> = comp.items.iter().skip(start).take(8).collect();
        if show.is_empty() {
            return;
        }
        let h = (show.len() + 2) as u16;
        let w = (transcript_area.width / 2).clamp(24, 56);
        let x = transcript_area.x + 2;
        let y = transcript_area.y + transcript_area.height.saturating_sub(h + 1);
        let rect = Rect {
            x,
            y,
            width: w,
            height: h,
        };
        frame.render_widget(Clear, rect);
        let block = Block::default()
            .title(Span::styled(
                if comp.kind == CompletionKind::Command {
                    " commands "
                } else {
                    " files "
                },
                theme.bold(theme.accent),
            ))
            .borders(Borders::ALL)
            .border_style(theme.fg(theme.accent))
            .style(Style::default().bg(theme.panel));
        let mut lines = Vec::new();
        for (offset, item) in show.iter().enumerate() {
            let i = start + offset;
            let style = if i == comp.selected {
                Style::default()
                    .fg(theme.bg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                theme.fg(theme.text)
            };
            let label = if comp.kind == CompletionKind::Command {
                let desc = COMMANDS
                    .iter()
                    .find(|(n, _)| *n == item.as_str())
                    .map(|(_, d)| *d)
                    .unwrap_or("");
                format!("{:<16} {}", format!("/{}", item), desc)
            } else {
                item.to_string()
            };
            lines.push(Line::from(Span::styled(format!(" {} ", label), style)));
        }
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }

    fn render_status(
        &self,
        frame: &mut ratatui::Frame,
        area: Rect,
        theme: &Theme,
        provider: &str,
        model: &str,
        mode_label: &str,
    ) {
        let is_plan = mode_label == "plan";
        let mode_style = if is_plan {
            Style::default()
                .fg(theme.bg)
                .bg(theme.warn)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.bg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        };
        let spinner = if self.busy {
            format!(
                " {} working… ",
                SPINNER[(self.tick as usize / 3) % SPINNER.len()]
            )
        } else {
            " ready ".into()
        };
        let (lens, proof) = match &self.runtime {
            Some(rt) => (rt.session.lens_enabled, rt.session.proof_enabled),
            None => (true, true),
        };
        let cost = self
            .runtime
            .as_ref()
            .and_then(|rt| rt.cfg.agent.estimate_cost(&rt.session.usage))
            .map(|c| format!(" · ${:.4}", c))
            .unwrap_or_default();
        let mut spans = vec![
            Span::styled(format!(" {} ", mode_label.to_uppercase()), mode_style),
            Span::styled(format!(" {} · {} ", provider, model), theme.dim()),
            Span::styled(
                format!(
                    "in {} · out {}{}",
                    self.usage_turn.input_tokens, self.usage_turn.output_tokens, cost
                ),
                theme.fg(theme.text),
            ),
            Span::styled(
                format!(
                    " · proof:{} lens:{}",
                    if proof { "on" } else { "off" },
                    if lens { "on" } else { "off" }
                ),
                theme.dim(),
            ),
        ];
        if let Some(version) = &self.update_available {
            spans.push(Span::styled(
                format!(" update {} ready (/update) ", version),
                theme.bold(theme.accent2),
            ));
        }
        spans.push(Span::styled(spinner, theme.fg(theme.accent2)));
        let line = Line::from(spans);
        let right_text = match &self.runtime {
            Some(rt) => {
                let branch = axiom_core::context::git_branch(&rt.workspace).unwrap_or_default();
                format!(
                    "{} {} · {} · {} ",
                    short_path(&rt.workspace),
                    if branch.is_empty() {
                        String::new()
                    } else {
                        format!("⎇{}", branch)
                    },
                    short_id(&rt.session.id),
                    self.theme.name
                )
            }
            None => String::new(),
        };
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(0), Constraint::Length(44)])
            .split(area);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(theme.panel)),
            cols[0],
        );
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(right_text, theme.dim())))
                .alignment(Alignment::Right)
                .style(Style::default().bg(theme.panel)),
            cols[1],
        );
    }

    fn render_modal(&mut self, frame: &mut ratatui::Frame, area: Rect, theme: &Theme) {
        let Some(modal) = &self.modal else { return };
        let (title, body_lines): (String, Vec<Line>) = match modal {
            Modal::Approval { request, .. } => {
                let mut lines = vec![
                    Line::from(vec![
                        Span::styled(" tool: ", theme.dim()),
                        Span::styled(request.tool.clone(), theme.bold(theme.tool)),
                    ]),
                    Line::from(vec![
                        Span::styled(" effect: ", theme.dim()),
                        Span::styled(request.effect.to_string(), theme.fg(theme.warn)),
                    ]),
                    Line::from(Span::styled(
                        format!(" {}", request.summary),
                        theme.fg(theme.text),
                    )),
                    Line::raw(""),
                ];
                if let Some(diff) = &request.diff {
                    for l in diff.lines() {
                        lines.push(Line::from(vec![
                            Span::styled(" ", theme.dim()),
                            diff_span(l, theme),
                        ]));
                    }
                }
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![
                    Span::styled(" [y] ", theme.bold(theme.success)),
                    Span::styled("once   ", theme.fg(theme.text)),
                    Span::styled("[a] ", theme.bold(theme.accent2)),
                    Span::styled("always   ", theme.fg(theme.text)),
                    Span::styled("[n] ", theme.bold(theme.error)),
                    Span::styled("deny", theme.fg(theme.text)),
                ]));
                (format!(" Approve: {} ", request.tool), lines)
            }
            Modal::Help { .. } => {
                let mut lines: Vec<Line> = crate::chatcmd::help_text()
                    .lines()
                    .map(|l| Line::from(Span::styled(l.to_string(), theme.fg(theme.text))))
                    .collect();
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled(
                    " Esc closes · PgUp/PgDn scrolls ",
                    theme.dim(),
                )));
                ((" Axiom help ").to_string(), lines)
            }
            Modal::Diff { text, .. } => {
                let lines: Vec<Line> = text
                    .lines()
                    .map(|l| Line::from(diff_span(l, theme)))
                    .collect();
                ((" Git diff ").to_string(), lines)
            }
            Modal::Models {
                list,
                provider,
                selected,
                query,
            } => {
                let filtered = filtered_models(list, query);
                let mut lines = vec![
                    Line::from(vec![
                        Span::styled(" provider: ", theme.dim()),
                        Span::styled(provider.clone(), theme.bold(theme.accent2)),
                        Span::styled(format!("  filter: {}", query), theme.dim()),
                    ]),
                    Line::raw(""),
                ];
                let start = window_start(*selected, filtered.len(), 14);
                for (i, m) in filtered.iter().enumerate().skip(start).take(14) {
                    let style = if i == *selected {
                        Style::default()
                            .fg(theme.bg)
                            .bg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        theme.fg(theme.text)
                    };
                    let marker = if i == *selected { "❯" } else { " " };
                    lines.push(Line::from(Span::styled(
                        format!(" {} {} ", marker, m),
                        style,
                    )));
                }
                if filtered.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "  no models match (provider may be offline)",
                        theme.dim(),
                    )));
                }
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled(
                    " ↑↓ navigate · type to filter · Enter select · Esc close ",
                    theme.dim(),
                )));
                ((format!(" Models · {} ", provider)), lines)
            }
            Modal::Palette { query, selected } => {
                let filtered = palette_filtered(query);
                let mut lines = vec![Line::from(vec![
                    Span::styled(" ❯ ", theme.bold(theme.accent)),
                    Span::styled(
                        if query.is_empty() {
                            "type to search actions…".to_string()
                        } else {
                            query.clone()
                        },
                        if query.is_empty() {
                            theme.dim()
                        } else {
                            theme.fg(theme.text)
                        },
                    ),
                ])];
                lines.push(Line::raw(""));
                let start = window_start(*selected, filtered.len(), 12);
                for (i, id) in filtered.iter().enumerate().skip(start).take(12) {
                    let entry = PALETTE_ACTIONS
                        .iter()
                        .find(|(aid, _, _)| aid == id)
                        .cloned()
                        .unwrap_or((id.as_str(), "", ""));
                    let style = if i == *selected {
                        Style::default()
                            .fg(theme.bg)
                            .bg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        theme.fg(theme.text)
                    };
                    let marker = if i == *selected { "❯" } else { " " };
                    lines.push(Line::from(Span::styled(
                        format!(" {} {:<22} {}", marker, entry.1, entry.2),
                        style,
                    )));
                }
                if filtered.is_empty() {
                    lines.push(Line::from(Span::styled("  no actions match", theme.dim())));
                }
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled(
                    " ↑↓ navigate · Enter run · Esc close ",
                    theme.dim(),
                )));
                ((" Command palette ").to_string(), lines)
            }
            Modal::Themes { selected } => {
                let names = theme_names();
                let mut lines = vec![Line::raw("")];
                for (i, name) in names.iter().enumerate() {
                    let style = if i == *selected {
                        Style::default()
                            .fg(theme.bg)
                            .bg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        theme.fg(theme.text)
                    };
                    let mark = if *name == self.theme.name { " ●" } else { "" };
                    let cursor = if i == *selected { "❯" } else { " " };
                    lines.push(Line::from(Span::styled(
                        format!(" {} {} {} ", cursor, name, mark),
                        style,
                    )));
                }
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled(
                    " ↑↓ navigate · Enter apply · Esc close ",
                    theme.dim(),
                )));
                ((" Theme ").to_string(), lines)
            }
            Modal::Providers {
                list,
                selected,
                query,
            } => {
                let filtered = filtered_providers(list, query);
                let mut lines = vec![Line::from(vec![
                    Span::styled(" providers: ", theme.dim()),
                    Span::styled(format!("filter: {}", query), theme.dim()),
                ])];
                lines.push(Line::raw(""));
                let start = window_start(*selected, filtered.len(), 12);
                for (i, choice) in filtered.iter().enumerate().skip(start).take(12) {
                    let style = if i == *selected {
                        Style::default()
                            .fg(theme.bg)
                            .bg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        theme.fg(theme.text)
                    };
                    let marker = if i == *selected { "❯" } else { " " };
                    let active_mark = if choice.active { " ●" } else { "" };
                    lines.push(Line::from(Span::styled(
                        format!(
                            " {} {:<16} {:<32} [{}]{} ",
                            marker, choice.id, choice.model, choice.kind_label, active_mark
                        ),
                        style,
                    )));
                }
                if filtered.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "  no providers match",
                        theme.dim(),
                    )));
                }
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled(
                    " ↑↓ navigate · PgUp/PgDn jump · type to filter · Enter switch · Esc close ",
                    theme.dim(),
                )));
                ((" Providers ").to_string(), lines)
            }
            Modal::ApiKey {
                provider,
                env_name,
                buffer,
                ..
            } => {
                let dots = "•".repeat(buffer.chars().count().min(48));
                let key_line = if buffer.is_empty() {
                    Line::from(vec![
                        Span::styled(" key: ", theme.dim()),
                        Span::styled("paste or type the API key…", theme.dim()),
                    ])
                } else {
                    Line::from(vec![
                        Span::styled(" key: ", theme.dim()),
                        Span::styled(dots, theme.fg(theme.text)),
                    ])
                };
                let lines = vec![
                    Line::from(vec![
                        Span::styled(" provider: ", theme.dim()),
                        Span::styled(provider.clone(), theme.bold(theme.accent2)),
                    ]),
                    Line::raw(""),
                    key_line,
                    Line::raw(""),
                    Line::from(Span::styled(
                        " Stored only in your OS keychain. Never written to config or logs.",
                        theme.dim(),
                    )),
                    Line::from(Span::styled(
                        format!(" Env var alternative: ${}", env_name),
                        theme.dim(),
                    )),
                    Line::raw(""),
                    Line::from(Span::styled(" Enter save · Esc cancel ", theme.dim())),
                ];
                ((format!(" API key · {} ", provider)), lines)
            }
            Modal::AddProvider {
                list,
                selected,
                query,
            } => {
                let filtered = filtered_presets(list, query);
                let mut lines = vec![Line::from(vec![
                    Span::styled(" presets: ", theme.dim()),
                    Span::styled(format!("filter: {}", query), theme.dim()),
                ])];
                lines.push(Line::raw(""));
                let start = window_start(*selected, filtered.len(), 12);
                for (i, choice) in filtered.iter().enumerate().skip(start).take(12) {
                    let style = if i == *selected {
                        Style::default()
                            .fg(theme.bg)
                            .bg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        theme.fg(theme.text)
                    };
                    let marker = if i == *selected { "❯" } else { " " };
                    let badge = if choice.configured {
                        " [added]"
                    } else if choice.needs_key && !choice.has_key {
                        " [needs key]"
                    } else {
                        ""
                    };
                    lines.push(Line::from(Span::styled(
                        format!(
                            " {} {:<14} {:<26} {}{} ",
                            marker, choice.id, choice.label, choice.model, badge
                        ),
                        style,
                    )));
                }
                if filtered.is_empty() {
                    lines.push(Line::from(Span::styled("  no presets match", theme.dim())));
                }
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled(
                    " ↑↓ navigate · PgUp/PgDn jump · type to filter · Enter add and switch · Esc close ",
                    theme.dim(),
                )));
                ((" Add provider ").to_string(), lines)
            }
        };
        let scroll = match modal {
            Modal::Approval { scroll, .. }
            | Modal::Help { scroll }
            | Modal::Diff { scroll, .. } => *scroll,
            Modal::Models { .. }
            | Modal::Palette { .. }
            | Modal::Themes { .. }
            | Modal::Providers { .. }
            | Modal::ApiKey { .. }
            | Modal::AddProvider { .. } => 0,
        };
        let w = (area.width as u32 * 72 / 100) as u16;
        let max_h = (area.height as u32 * 72 / 100) as u16;
        let desired_h = (body_lines.len() + 2) as u16;
        let h = desired_h.min(max_h).max(6);
        let x = area.x + area.width.saturating_sub(w) / 2;
        let y = area.y + area.height.saturating_sub(h) / 2;
        let rect = Rect {
            x,
            y,
            width: w.max(20),
            height: h.max(6),
        };
        frame.render_widget(Clear, rect);
        let block = Block::default()
            .title(Span::styled(title, theme.bold(theme.accent)))
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(theme.fg(theme.accent))
            .style(Style::default().bg(theme.panel));
        let inner = block.inner(rect);
        let max_scroll = body_lines.len().saturating_sub(inner.height as usize);
        let skip = scroll.min(max_scroll);
        match &mut self.modal {
            Some(Modal::Approval { scroll: s, .. })
            | Some(Modal::Help { scroll: s })
            | Some(Modal::Diff { scroll: s, .. }) => *s = skip,
            _ => {}
        }
        let visible: Vec<Line> = body_lines
            .into_iter()
            .skip(skip)
            .take(inner.height as usize)
            .collect();
        frame.render_widget(Paragraph::new(visible).block(block), rect);
    }
}

fn short_path(p: &std::path::Path) -> String {
    let s = p.display().to_string();
    let parts: Vec<&str> = s.rsplit(['/', '\\']).collect();
    let mut out = String::new();
    for part in parts.iter().take(2).rev() {
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(part);
    }
    if out.is_empty() {
        s
    } else {
        out
    }
}

fn short_id(id: &str) -> String {
    id.rsplit('-')
        .next()
        .unwrap_or(id)
        .chars()
        .take(8)
        .collect()
}

fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    for raw_line in text.lines() {
        if raw_line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut cur = String::new();
        let mut cur_w = 0usize;
        for word in raw_line.split_inclusive(' ') {
            let ww: usize = word
                .chars()
                .map(|c| UnicodeWidthChar::width(c).unwrap_or(0))
                .sum();
            if cur_w + ww > width && !cur.is_empty() {
                out.push(cur.trim_end().to_string());
                cur = String::new();
                cur_w = 0;
            }
            if ww > width {
                let mut chunk = String::new();
                let mut cw = 0usize;
                for c in word.chars() {
                    let cwid = UnicodeWidthChar::width(c).unwrap_or(0);
                    if cw + cwid > width && !chunk.is_empty() {
                        out.push(chunk.clone());
                        chunk.clear();
                        cw = 0;
                    }
                    chunk.push(c);
                    cw += cwid;
                }
                cur = chunk;
                cur_w = cw;
            } else {
                cur.push_str(word);
                cur_w += ww;
            }
        }
        out.push(cur.trim_end().to_string());
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn cursor_visual_row(input: &str, cursor: usize, width: usize) -> usize {
    let width = width.max(3);
    let mut row = 0usize;
    let mut col = 0usize;
    for (i, c) in input.chars().enumerate() {
        if i >= cursor {
            break;
        }
        if c == '\n' {
            row += 1;
            col = 0;
            continue;
        }
        col += UnicodeWidthChar::width(c).unwrap_or(0);
        if col >= width - 2 {
            row += 1;
            col = 0;
        }
    }
    row
}

fn diff_span(line: &str, theme: &Theme) -> Span<'static> {
    if line.starts_with('+') && !line.starts_with("+++") {
        Span::styled(line.to_string(), theme.fg(theme.success))
    } else if line.starts_with('-') && !line.starts_with("---") {
        Span::styled(line.to_string(), theme.fg(theme.error))
    } else if line.starts_with("@@") || line.starts_with("diff ") {
        Span::styled(line.to_string(), theme.bold(theme.accent2))
    } else {
        Span::styled(line.to_string(), theme.fg(theme.text))
    }
}

fn parse_inline(line: &str, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut rest = line;
    let base = theme.fg(theme.text);
    while !rest.is_empty() {
        if let Some(stripped) = rest.strip_prefix("**") {
            if let Some(end) = stripped.find("**") {
                spans.push(Span::styled(
                    stripped[..end].to_string(),
                    base.add_modifier(Modifier::BOLD),
                ));
                rest = &stripped[end + 2..];
                continue;
            }
        }
        if let Some(stripped) = rest.strip_prefix('`') {
            if let Some(end) = stripped.find('`') {
                spans.push(Span::styled(
                    stripped[..end].to_string(),
                    theme.fg(theme.accent2),
                ));
                rest = &stripped[end + 1..];
                continue;
            }
        }
        let next_bold = rest[1..].find("**").map(|i| i + 1).unwrap_or(usize::MAX);
        let next_code = rest[1..].find('`').map(|i| i + 1).unwrap_or(usize::MAX);
        let cut = next_bold.min(next_code).min(rest.len());
        let cut = if cut == usize::MAX {
            rest.len()
        } else {
            cut.max(1)
        };
        spans.push(Span::styled(rest[..cut].to_string(), base));
        rest = &rest[cut..];
    }
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
}

fn code_line_spans(line: &str, theme: &Theme) -> Vec<Span<'static>> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with('#') && !trimmed.starts_with("#[") {
        return vec![Span::styled(line.to_string(), theme.dim())];
    }
    let keywords = [
        "fn", "let", "pub", "struct", "enum", "impl", "use", "mod", "return", "if", "else",
        "match", "for", "while", "const", "static", "type", "trait", "async", "await", "mut",
        "ref", "move", "where", "unsafe", "def", "class", "import", "from", "function", "const",
        "var", "new", "public", "private", "static", "void", "int", "bool",
    ];
    let mut spans = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        let next_space = rest
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '(' | ')' | '{' | '}' | ';' | ',' | ':')
            })
            .unwrap_or(rest.len());
        let word = &rest[..next_space.max(1)];
        let style = if keywords
            .contains(&word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
        {
            theme.bold(theme.accent)
        } else if word.starts_with('"') || word.starts_with('\'') {
            theme.fg(theme.success)
        } else if word
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
        {
            theme.fg(theme.warn)
        } else {
            theme.fg(theme.text)
        };
        spans.push(Span::styled(word.to_string(), style));
        rest = &rest[next_space.max(1)..];
    }
    if spans.is_empty() {
        spans.push(Span::styled(line.to_string(), theme.fg(theme.text)));
    }
    spans
}

fn md_lines(text: &str, theme: &Theme, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for raw in text.lines() {
        if raw.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            let mut spans = vec![Span::styled(" │ ", theme.fg(theme.accent2))];
            spans.extend(code_line_spans(raw, theme));
            out.push(Line::from(spans).style(Style::default().bg(theme.code_bg)));
            continue;
        }
        let trimmed = raw.trim_start();
        if let Some(h) = trimmed.strip_prefix("### ") {
            out.push(Line::from(Span::styled(
                format!(" ▸ {}", h),
                theme.bold(theme.accent2),
            )));
        } else if let Some(h) = trimmed.strip_prefix("## ") {
            out.push(Line::from(Span::styled(
                format!(" ▸ {}", h),
                theme.bold(theme.accent),
            )));
        } else if let Some(h) = trimmed.strip_prefix("# ") {
            out.push(Line::from(Span::styled(
                format!("◆ {}", h),
                theme.bold(theme.accent),
            )));
        } else if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            let body = &trimmed[2..];
            let mut spans = vec![Span::styled(" • ", theme.fg(theme.accent))];
            spans.extend(parse_inline(body, theme));
            out.push(Line::from(spans));
        } else if trimmed.is_empty() {
            out.push(Line::raw(""));
        } else {
            for w in wrap_text(raw, width.saturating_sub(2)) {
                let mut spans = vec![Span::styled("  ", theme.dim())];
                spans.extend(parse_inline(&w, theme));
                out.push(Line::from(spans));
            }
        }
    }
    if out.is_empty() {
        out.push(Line::raw(""));
    }
    out
}

fn compute_completion(
    input: &str,
    cursor: usize,
    workspace: &std::path::Path,
) -> Option<Completion> {
    let before = &input[..char_to_byte(input, cursor)];
    if before.starts_with('/') && !before.contains(' ') && !before.contains('\n') {
        let prefix = before.trim_start_matches('/');
        let items: Vec<String> = COMMANDS
            .iter()
            .map(|(n, _)| n.to_string())
            .filter(|n| n.starts_with(prefix))
            .collect();
        if !items.is_empty() && before.len() > 1 {
            return Some(Completion {
                kind: CompletionKind::Command,
                items,
                selected: 0,
            });
        }
        if before == "/" {
            return Some(Completion {
                kind: CompletionKind::Command,
                items: COMMANDS.iter().map(|(n, _)| n.to_string()).collect(),
                selected: 0,
            });
        }
        return None;
    }
    if let Some(at) = before.rfind('@') {
        let token = &before[at + 1..];
        if token.contains(' ') || token.is_empty() && before.ends_with("@ ") {
            return None;
        }
        let ws = workspace;
        let files = axiom_core::context::walk_files(ws, 3000);
        let mut items = Vec::new();
        for f in files {
            if let Ok(rel) = f.strip_prefix(ws) {
                let rel_s = rel.display().to_string().replace('\\', "/");
                if rel_s
                    .to_ascii_lowercase()
                    .contains(&token.to_ascii_lowercase())
                {
                    items.push(rel_s);
                }
            }
            if items.len() >= 8 {
                break;
            }
        }
        if !items.is_empty() {
            return Some(Completion {
                kind: CompletionKind::File,
                items,
                selected: 0,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backspace_at_end_deletes_last_char() {
        let mut input = "/provider".to_string();
        let mut cursor = input.chars().count();
        for _ in 0..20 {
            delete_before_cursor(&mut input, &mut cursor);
        }
        assert_eq!(input, "");
        assert_eq!(cursor, 0);
    }

    #[test]
    fn backspace_on_empty_is_noop() {
        let mut input = String::new();
        let mut cursor = 0;
        assert!(!delete_before_cursor(&mut input, &mut cursor));
        assert_eq!(cursor, 0);
    }

    #[test]
    fn backspace_handles_multibyte() {
        let mut input = "aé🚀b".to_string();
        let mut cursor = input.chars().count();
        assert!(delete_before_cursor(&mut input, &mut cursor));
        assert_eq!(input, "aé🚀");
        assert!(delete_before_cursor(&mut input, &mut cursor));
        assert_eq!(input, "aé");
        assert_eq!(cursor, 2);
    }

    #[test]
    fn delete_at_end_is_noop_not_panic() {
        let mut input = "abc".to_string();
        let mut cursor = 3;
        assert!(!delete_at_cursor(&mut input, &mut cursor));
        assert_eq!(input, "abc");
        cursor = 1;
        assert!(delete_at_cursor(&mut input, &mut cursor));
        assert_eq!(input, "ac");
    }

    #[test]
    fn nav_wraps_both_directions() {
        assert_eq!(nav_down(2, 3), 0);
        assert_eq!(nav_down(0, 3), 1);
        assert_eq!(nav_up(0, 3), 2);
        assert_eq!(nav_up(2, 3), 1);
        assert_eq!(nav_down(0, 0), 0);
        assert_eq!(nav_up(0, 0), 0);
    }

    #[test]
    fn window_start_stays_full_and_bounded() {
        assert_eq!(window_start(0, 30, 12), 0);
        assert_eq!(window_start(29, 30, 12), 18);
        assert_eq!(window_start(15, 30, 12), 9);
        assert_eq!(window_start(3, 5, 12), 0);
        assert_eq!(window_start(0, 0, 12), 0);
    }

    #[allow(clippy::field_reassign_with_default)]
    #[test]
    fn provider_choices_mark_active() {
        let mut cfg = axiom_core::config::Config::default();
        cfg.active_provider = "openrouter".into();
        cfg.providers.insert(
            "mock".into(),
            axiom_core::config::ProviderProfile {
                kind: axiom_core::config::ProviderKind::Mock,
                base_url: String::new(),
                api_key_env: None,
                model: "mock-1".into(),
                headers: Default::default(),
                enabled: true,
            },
        );
        cfg.providers.insert(
            "openrouter".into(),
            axiom_core::config::ProviderProfile {
                kind: axiom_core::config::ProviderKind::OpenAiCompat,
                base_url: "https://openrouter.ai/api/v1".into(),
                api_key_env: Some("OPENROUTER_API_KEY".into()),
                model: "openai/gpt-4o-mini".into(),
                headers: Default::default(),
                enabled: true,
            },
        );
        let choices = provider_choices(&cfg);
        assert_eq!(choices.len(), 2);
        assert!(
            choices
                .iter()
                .find(|c| c.id == "openrouter")
                .unwrap()
                .active
        );
        assert!(!choices.iter().find(|c| c.id == "mock").unwrap().active);
        let filtered = filtered_providers(&choices, "open");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "openrouter");
    }
}

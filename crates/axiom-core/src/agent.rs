use crate::config::{AgentConfig, PolicyConfig};
use crate::llm::Provider;
use crate::proof::ProofRecorder;
use crate::session::Session;
use crate::tools::{execute_tool, tool_specs, Approver, ToolContext, ToolOutput};
use crate::types::{now_iso, AgentEvent, Message, Mode, StreamEvent, TodoItem, ToolCall, Usage};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub type SaveHook = Arc<dyn Fn(&Session) + Send + Sync>;

pub struct TurnRequest {
    pub workspace: PathBuf,
    pub policy: PolicyConfig,
    pub agent_cfg: AgentConfig,
    pub skills_card: String,
    pub selected_skills: Vec<String>,
    pub mode: Mode,
    pub tools_enabled: bool,
    pub auto_approve: bool,
    pub approver: Option<Arc<dyn Approver>>,
    pub proof: Option<Arc<Mutex<ProofRecorder>>>,
    pub mcp: Option<Arc<crate::mcp::McpPool>>,
    pub event_tx: mpsc::Sender<AgentEvent>,
    pub cancel: Arc<AtomicBool>,
    pub on_save: Option<SaveHook>,
    pub depth: usize,
}

pub struct TurnOutcome {
    pub final_text: String,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub steps: usize,
    pub cancelled: bool,
}

fn emit(tx: &mpsc::Sender<AgentEvent>, ev: AgentEvent) {
    let _ = tx.try_send(ev);
}

pub fn compact_messages(messages: &[Message], max_tokens: u64) -> Vec<Message> {
    if Usage::estimate_messages(messages) <= max_tokens {
        return messages.to_vec();
    }
    let budget = (max_tokens as f64 * 0.55) as u64;
    let mut kept: Vec<Message> = Vec::new();
    let mut acc = 0u64;
    for m in messages.iter().rev() {
        let cost = Usage::estimate_text(&m.content);
        if acc + cost > budget && !kept.is_empty() {
            break;
        }
        acc += cost;
        kept.push(m.clone());
        if kept.len() >= 60 {
            break;
        }
    }
    kept.reverse();
    let dropped = messages.len().saturating_sub(kept.len());
    let mut out = vec![Message::user(format!("[Earlier conversation compacted: {} message(s) summarized away to fit the context window. Recent messages follow.]", dropped))];
    out.extend(kept);
    out
}

fn build_system(workspace: &std::path::Path, mode: Mode, skills_card: &str) -> String {
    let mut s = crate::context::system_context(workspace);
    if mode == Mode::Plan {
        s.push_str("\nYou are in PLAN mode. Inspect the workspace and produce a clear implementation plan. You cannot edit files or run shell commands in plan mode.\n");
    } else {
        s.push_str("\nYou are in BUILD mode. Implement changes with tools, then verify with tests when relevant.\n");
    }
    if !skills_card.is_empty() {
        s.push_str(skills_card);
    }
    s
}

fn spill_output(text: &str, limit: usize, proof: &Option<Arc<Mutex<ProofRecorder>>>) -> String {
    if text.chars().count() <= limit || limit == 0 {
        return text.to_string();
    }
    let id = crate::types::new_id("spill");
    let dir = crate::config::axiom_home().join("spills");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{}.txt", id));
    let _ = std::fs::write(&path, text);
    if let Some(p) = proof {
        if let Ok(mut g) = p.lock() {
            g.record("spill", json!({"id": id, "chars": text.chars().count()}));
        }
    }
    let preview: String = text.chars().take(limit).collect();
    format!(
        "{}\n...[truncated {} chars; full output saved as {} - use !show {}]",
        preview,
        text.chars().count().saturating_sub(limit),
        id,
        id
    )
}

pub async fn run_turn(
    provider: &dyn Provider,
    session: &mut Session,
    req: &TurnRequest,
) -> Result<TurnOutcome> {
    if req.depth == 0 {
        check_budgets(&req.agent_cfg, session)?;
    }
    if let Some(p) = &req.proof {
        if let Ok(mut g) = p.lock() {
            g.record("turn_start", json!({"provider": provider.provider_id(), "model": provider.model(), "mode": req.mode.label(), "skills": req.selected_skills, "turn": session.turn_count + 1}));
        }
    }
    session.mode = req.mode;
    let mut ctx = ToolContext::new(
        req.workspace.clone(),
        req.policy.clone(),
        session.id.clone(),
    );
    ctx.auto_approve = req.auto_approve;
    ctx.approver = req.approver.clone();
    ctx.proof = req.proof.clone();
    ctx.plan_mode = req.mode == Mode::Plan;
    ctx.shell_timeout_secs = req.agent_cfg.shell_timeout_secs;

    let specs = tool_specs(req.tools_enabled, req.mode == Mode::Plan);
    let mut all_specs = specs.clone();
    if let Some(pool) = &req.mcp {
        for mut s in pool.specs() {
            if req.mode == Mode::Plan {
                if let Some(obj) = s.as_object_mut() {
                    if obj.get("read_only").and_then(|v| v.as_bool()) != Some(true) {
                        continue;
                    }
                }
            }
            all_specs.push(s);
        }
    }

    let system = build_system(&req.workspace, req.mode, &req.skills_card);
    let mut turn_usage = Usage::default();
    let mut final_text = String::new();
    let mut cancelled = false;
    let max_steps = req.agent_cfg.max_steps.max(1);
    let mut step = 0usize;

    'steps: loop {
        step += 1;
        if step > max_steps {
            emit(
                &req.event_tx,
                AgentEvent::Notice(format!("stopped after {} steps", max_steps)),
            );
            final_text.push_str(&format!("\n[stopped: step limit {} reached]", max_steps));
            break;
        }
        if req.cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let mut wire = vec![Message::system(system.clone())];
        wire.extend(compact_messages(
            &session.messages,
            req.agent_cfg.max_context_tokens,
        ));
        let mut stream = match provider.stream_chat(&wire, &all_specs).await {
            Ok(s) => s,
            Err(e) => {
                if let Some(p) = &req.proof {
                    if let Ok(mut g) = p.lock() {
                        g.record("error", json!({"error": e.to_string()}));
                    }
                }
                return Err(e);
            }
        };
        let mut text_acc = String::new();
        let mut calls: BTreeMap<usize, (Option<String>, Option<String>, String)> = BTreeMap::new();
        let mut step_usage = Usage::default();
        while let Some(next) = futures_util::StreamExt::next(&mut stream).await {
            if req.cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break 'steps;
            }
            match next {
                Ok(StreamEvent::TextDelta(delta)) => {
                    text_acc.push_str(&delta);
                    emit(&req.event_tx, AgentEvent::TextDelta(delta));
                }
                Ok(StreamEvent::ToolCallDelta {
                    index,
                    id,
                    name,
                    arguments_delta,
                }) => {
                    let entry = calls
                        .entry(index)
                        .or_insert_with(|| (None, None, String::new()));
                    if id.is_some() {
                        entry.0 = id;
                    }
                    if name.is_some() {
                        entry.1 = name;
                    }
                    entry.2.push_str(&arguments_delta);
                }
                Ok(StreamEvent::Finished { usage, .. }) => {
                    if usage.total() > 0 {
                        step_usage = usage;
                    }
                }
                Err(e) => {
                    return Err(e);
                }
            }
        }
        turn_usage.add(step_usage);
        final_text.clone_from(&text_acc);

        let mut tool_calls: Vec<ToolCall> = Vec::new();
        let mut bad_args: Vec<(ToolCall, String)> = Vec::new();
        for (idx, (id, name, args_text)) in calls {
            let call_id = id.unwrap_or_else(|| format!("call-{}-{}", step, idx));
            let call_name = name.unwrap_or_default();
            match if args_text.trim().is_empty() {
                Ok(json!({}))
            } else {
                serde_json::from_str::<Value>(&args_text)
            } {
                Ok(v) => {
                    tool_calls.push(ToolCall {
                        id: call_id,
                        name: call_name,
                        arguments: v,
                    });
                }
                Err(e) => {
                    let tc = ToolCall {
                        id: call_id,
                        name: call_name,
                        arguments: json!({}),
                    };
                    bad_args.push((
                        tc.clone(),
                        format!(
                            "invalid JSON arguments: {} (raw: {})",
                            e,
                            crate::context::cap_chars(&args_text, 300)
                        ),
                    ));
                    tool_calls.push(tc);
                }
            }
        }
        if tool_calls.is_empty() {
            session.messages.push(Message::assistant(text_acc));
            break;
        }
        session
            .messages
            .push(Message::assistant_with_calls(text_acc, tool_calls.clone()));
        if let Some(save) = &req.on_save {
            save(session);
        }
        for call in &tool_calls {
            if req.cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break 'steps;
            }
            emit(
                &req.event_tx,
                AgentEvent::ToolStarted {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                },
            );
            let started = std::time::Instant::now();
            let output: ToolOutput =
                if let Some((_, msg)) = bad_args.iter().find(|(tc, _)| tc.id == call.id) {
                    ToolOutput {
                        text: msg.clone(),
                        is_error: true,
                    }
                } else if call.name == "todo_write" {
                    handle_todos(session, &call.arguments, &req.event_tx)
                } else if call.name == "task" {
                    handle_task(provider, session, req, &call.arguments).await
                } else if call.name.starts_with("mcp__") {
                    handle_mcp(req, &mut ctx, call).await
                } else {
                    execute_tool(&mut ctx, &call.name, &call.arguments).await
                };
            let preview = spill_output(&output.text, req.agent_cfg.tool_output_limit, &req.proof);
            emit(
                &req.event_tx,
                AgentEvent::ToolFinished {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    output: preview.clone(),
                    is_error: output.is_error,
                    duration_ms: started.elapsed().as_millis() as u64,
                },
            );
            session.messages.push(Message::tool_result(
                call.id.clone(),
                call.name.clone(),
                preview,
            ));
            if let Some(save) = &req.on_save {
                save(session);
            }
        }
    }

    if cancelled && final_text.is_empty() {
        final_text = "[cancelled]".into();
    }
    if session
        .messages
        .last()
        .map(|m| m.role != crate::types::Role::Assistant)
        .unwrap_or(false)
        || final_text.is_empty()
    {
        session
            .messages
            .push(Message::assistant(final_text.clone()));
    }
    session.turn_count += 1;
    session.updated_at = now_iso();
    session.usage.add(turn_usage);
    let cost = req.agent_cfg.estimate_cost(&turn_usage);
    if let Some(c) = cost {
        session.cost_usd += c;
    }
    crate::cost::record_usage(&turn_usage, cost.unwrap_or(0.0)).ok();
    if let Some(save) = &req.on_save {
        save(session);
    }
    if let Some(p) = &req.proof {
        if let Ok(mut g) = p.lock() {
            g.record("turn_end", json!({"outcome": if cancelled { "cancelled" } else { "ok" }, "steps": step, "input_tokens": turn_usage.input_tokens, "output_tokens": turn_usage.output_tokens, "cost_usd": cost}));
        }
    }
    emit(
        &req.event_tx,
        AgentEvent::UsageUpdated {
            turn: turn_usage,
            session: session.usage,
        },
    );
    Ok(TurnOutcome {
        final_text,
        usage: turn_usage,
        cost_usd: cost,
        steps: step,
        cancelled,
    })
}

fn check_budgets(cfg: &AgentConfig, session: &Session) -> Result<()> {
    if let Some(m) = cfg.monthly_budget_usd {
        let month = crate::cost::current_month();
        if cfg.has_pricing() && month.cost_usd >= m {
            anyhow::bail!(
                "monthly budget reached (${:.2} of ${:.2} used this month)",
                month.cost_usd,
                m
            );
        }
    }
    if let Some(s) = cfg.session_budget_usd {
        if cfg.has_pricing() && session.cost_usd >= s {
            anyhow::bail!(
                "session budget reached (${:.2} of ${:.2})",
                session.cost_usd,
                s
            );
        }
    }
    Ok(())
}

fn handle_todos(session: &mut Session, args: &Value, tx: &mpsc::Sender<AgentEvent>) -> ToolOutput {
    let items = args
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut todos = Vec::new();
    for it in &items {
        todos.push(TodoItem {
            text: it
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            done: it.get("done").and_then(|d| d.as_bool()).unwrap_or(false),
        });
    }
    session.todos = todos.clone();
    emit(tx, AgentEvent::TodosUpdated(todos));
    ToolOutput {
        text: format!("{} todo(s) recorded", items.len()),
        is_error: false,
    }
}

async fn handle_task(
    provider: &dyn Provider,
    _session: &Session,
    req: &TurnRequest,
    args: &Value,
) -> ToolOutput {
    if req.depth >= 2 {
        return ToolOutput {
            text: "subagents cannot spawn subagents".into(),
            is_error: true,
        };
    }
    let prompt = args
        .get("prompt")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if prompt.is_empty() {
        return ToolOutput {
            text: "task requires a prompt".into(),
            is_error: true,
        };
    }
    let mut sub = Session::new(&req.workspace, provider.provider_id(), provider.model());
    sub.messages.push(Message::user(prompt));
    let mut sub_req = TurnRequest {
        workspace: req.workspace.clone(),
        policy: req.policy.clone(),
        agent_cfg: AgentConfig {
            max_steps: 8,
            ..req.agent_cfg.clone()
        },
        skills_card: String::new(),
        selected_skills: Vec::new(),
        mode: Mode::Plan,
        tools_enabled: true,
        auto_approve: false,
        approver: req.approver.clone(),
        proof: None,
        mcp: None,
        event_tx: req.event_tx.clone(),
        cancel: req.cancel.clone(),
        on_save: None,
        depth: req.depth + 1,
    };
    sub_req.agent_cfg.max_steps = 8;
    match Box::pin(run_turn(provider, &mut sub, &sub_req)).await {
        Ok(out) => ToolOutput {
            text: out.final_text,
            is_error: false,
        },
        Err(e) => ToolOutput {
            text: format!("subagent failed: {}", e),
            is_error: true,
        },
    }
}

async fn handle_mcp(req: &TurnRequest, ctx: &mut ToolContext, call: &ToolCall) -> ToolOutput {
    let Some(pool) = &req.mcp else {
        return ToolOutput {
            text: "no MCP servers connected".into(),
            is_error: true,
        };
    };
    let effect = if pool.is_read_only(&call.name) {
        crate::policy::SideEffect::Read
    } else {
        crate::policy::SideEffect::Process
    };
    if let Err(e) = ctx
        .gate(
            &call.name,
            effect,
            &format!("MCP call {}", call.name),
            None,
            None,
        )
        .await
    {
        return ToolOutput {
            text: e,
            is_error: true,
        };
    }
    match pool.call(&call.name, &call.arguments).await {
        Ok(t) => t,
        Err(e) => ToolOutput {
            text: format!("MCP error: {}", e),
            is_error: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::presets;
    use crate::llm::mock::Mock;

    #[tokio::test]
    async fn mock_echo_turn() {
        let ws = std::env::temp_dir();
        let mut session = Session::new(&ws, "mock", "mock-1");
        session.messages.push(Message::user("echo:hello axiom"));
        let (tx, _rx) = mpsc::channel(64);
        let preset = presets().into_iter().find(|p| p.id == "mock").unwrap();
        let profile = crate::config::profile_from_preset(&preset);
        let provider = Mock::new("mock", &profile);
        let req = TurnRequest {
            workspace: ws,
            policy: PolicyConfig::default(),
            agent_cfg: AgentConfig::default(),
            skills_card: String::new(),
            selected_skills: Vec::new(),
            mode: Mode::Build,
            tools_enabled: true,
            auto_approve: true,
            approver: None,
            proof: None,
            mcp: None,
            event_tx: tx,
            cancel: Arc::new(AtomicBool::new(false)),
            on_save: None,
            depth: 0,
        };
        let out = run_turn(&provider, &mut session, &req).await.unwrap();
        assert_eq!(out.final_text, "hello axiom");
        assert_eq!(session.turn_count, 1);
    }

    #[tokio::test]
    async fn mock_tool_turn_terminates() {
        let ws = std::env::temp_dir().join(format!("axiom-agent-test-ws-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("README.md"), "# Demo\nhello tool world").unwrap();
        let mut session = Session::new(&ws, "mock", "mock-1");
        session
            .messages
            .push(Message::user("please run the tool demo"));
        let (tx, _rx) = mpsc::channel(64);
        let preset = presets().into_iter().find(|p| p.id == "mock").unwrap();
        let profile = crate::config::profile_from_preset(&preset);
        let provider = Mock::new("mock", &profile);
        let req = TurnRequest {
            workspace: ws.clone(),
            policy: PolicyConfig::default(),
            agent_cfg: AgentConfig {
                max_steps: 5,
                ..AgentConfig::default()
            },
            skills_card: String::new(),
            selected_skills: Vec::new(),
            mode: Mode::Build,
            tools_enabled: true,
            auto_approve: true,
            approver: None,
            proof: None,
            mcp: None,
            event_tx: tx,
            cancel: Arc::new(AtomicBool::new(false)),
            on_save: None,
            depth: 0,
        };
        let out = run_turn(&provider, &mut session, &req).await.unwrap();
        assert!(
            out.steps <= 3,
            "tool turn should terminate quickly, took {} steps",
            out.steps
        );
        assert!(
            out.final_text.contains("Tool result"),
            "final: {}",
            out.final_text
        );
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn compaction_keeps_recent() {
        let msgs: Vec<Message> = (0..50)
            .map(|i| Message::user(format!("message number {} with some body text", i)))
            .collect();
        let out = compact_messages(&msgs, 200);
        assert!(Usage::estimate_messages(&out) < 2000);
        assert!(out.last().unwrap().content.contains("49"));
    }
}

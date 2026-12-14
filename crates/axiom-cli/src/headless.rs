use crate::runtime::ChatRuntime;
use anyhow::Result;
use axiom_core::agent::TurnOutcome;
use axiom_core::tools::Approver;
use axiom_core::types::{AgentEvent, Mode};
use serde_json::json;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutFormat {
    Text,
    Json,
    StreamJson,
}

pub async fn drive_turn(
    runtime: &mut ChatRuntime,
    prompt: &str,
    mode: Mode,
    tools_enabled: bool,
    auto_approve: bool,
    approver: Option<Arc<dyn Approver>>,
    fmt: OutFormat,
) -> Result<TurnOutcome> {
    let (tx, mut rx) = mpsc::channel::<AgentEvent>(4096);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_listener = cancel.clone();
    let signal_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            cancel_listener.store(true, Ordering::Relaxed);
        }
    });
    let turn_fut = runtime.execute_turn(
        prompt,
        mode,
        tools_enabled,
        auto_approve,
        approver,
        tx,
        cancel.clone(),
    );
    let consume = async {
        let mut stdout = std::io::stdout();
        while let Some(ev) = rx.recv().await {
            match fmt {
                OutFormat::Text => match &ev {
                    AgentEvent::TextDelta(t) => {
                        print!("{}", t);
                        let _ = std::io::stdout().flush();
                    }
                    AgentEvent::ToolStarted {
                        name, arguments, ..
                    } => {
                        eprintln!("\n[tool] {} {}", name, crate::compact_json(arguments));
                    }
                    AgentEvent::ToolFinished {
                        name,
                        output,
                        is_error,
                        duration_ms,
                        ..
                    } => {
                        eprintln!(
                            "[tool] {} {} ({}ms)",
                            name,
                            if *is_error { "failed" } else { "done" },
                            duration_ms
                        );
                        if *is_error {
                            eprintln!("{}", crate::preview_lines(output, 12));
                        }
                    }
                    AgentEvent::Notice(n) => eprintln!("[axiom] {}", n),
                    AgentEvent::ProofRecorded(p) => eprintln!("[proof] {}", p),
                    _ => {}
                },
                OutFormat::StreamJson => {
                    let line = event_to_json(&ev);
                    println!("{}", line);
                    let _ = stdout.flush();
                }
                OutFormat::Json => {}
            }
        }
    };
    let (outcome, _) = tokio::join!(turn_fut, consume);
    signal_task.abort();
    let outcome = outcome?;
    match fmt {
        OutFormat::Text => {
            println!();
        }
        OutFormat::Json => {
            let usage = &outcome.usage;
            println!(
                "{}",
                json!({
                    "response": outcome.final_text,
                    "model": runtime.model(),
                    "provider": runtime.provider_id,
                    "session_id": runtime.session.id,
                    "steps": outcome.steps,
                    "cancelled": outcome.cancelled,
                    "usage": {"input_tokens": usage.input_tokens, "output_tokens": usage.output_tokens},
                    "cost_usd": outcome.cost_usd,
                })
            );
        }
        OutFormat::StreamJson => {
            println!(
                "{}",
                json!({
                    "type": "result",
                    "response": outcome.final_text,
                    "session_id": runtime.session.id,
                    "steps": outcome.steps,
                    "cancelled": outcome.cancelled,
                    "usage": {"input_tokens": outcome.usage.input_tokens, "output_tokens": outcome.usage.output_tokens},
                    "cost_usd": outcome.cost_usd,
                })
            );
        }
    }
    Ok(outcome)
}

fn event_to_json(ev: &AgentEvent) -> serde_json::Value {
    match ev {
        AgentEvent::TextDelta(t) => json!({"type": "text_delta", "text": t}),
        AgentEvent::ToolStarted {
            id,
            name,
            arguments,
        } => json!({"type": "tool_start", "id": id, "name": name, "arguments": arguments}),
        AgentEvent::ToolFinished {
            id,
            name,
            output,
            is_error,
            duration_ms,
        } => {
            json!({"type": "tool_finish", "id": id, "name": name, "output": output, "is_error": is_error, "duration_ms": duration_ms})
        }
        AgentEvent::UsageUpdated { turn, session } => {
            json!({"type": "usage", "turn": {"input": turn.input_tokens, "output": turn.output_tokens}, "session": {"input": session.input_tokens, "output": session.output_tokens}})
        }
        AgentEvent::TodosUpdated(todos) => {
            json!({"type": "todos", "todos": todos.iter().map(|t| json!({"text": t.text, "done": t.done})).collect::<Vec<_>>()})
        }
        AgentEvent::Notice(n) => json!({"type": "notice", "message": n}),
        AgentEvent::ProofRecorded(p) => json!({"type": "proof", "path": p}),
    }
}

pub async fn run_headless(
    runtime: &mut ChatRuntime,
    prompt: &str,
    mode: Mode,
    tools_enabled: bool,
    auto_approve: bool,
    no_proof: bool,
    fmt: OutFormat,
) -> Result<i32> {
    if no_proof {
        runtime.session.proof_enabled = false;
    }
    let approver: Option<Arc<dyn Approver>> = if auto_approve {
        Some(crate::runtime::auto_approver())
    } else {
        Some(crate::runtime::inline_approver(false))
    };
    match drive_turn(
        runtime,
        prompt,
        mode,
        tools_enabled,
        auto_approve,
        approver,
        fmt,
    )
    .await
    {
        Ok(out) => {
            if out.cancelled {
                Ok(130)
            } else {
                Ok(0)
            }
        }
        Err(e) => {
            eprintln!("error: {}", e);
            Ok(1)
        }
    }
}

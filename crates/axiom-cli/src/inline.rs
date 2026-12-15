use crate::chatcmd::{handle_slash, is_bang_shell, parse_slash, SlashResult};
use crate::runtime::{inline_approver, ChatRuntime};
use anyhow::Result;
use axiom_core::types::Mode;
use rustyline::error::ReadlineError;
use rustyline::DefaultEditor;
use std::sync::Arc;

pub async fn run_inline(runtime: &mut ChatRuntime, auto_approve: bool) -> Result<i32> {
    let theme_name = runtime.cfg.ui.theme.clone();
    let history_path = axiom_core::config::axiom_home().join("history.txt");
    if let Some(parent) = history_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let mut rl = DefaultEditor::new()?;
    rl.load_history(&history_path).ok();
    let branch = axiom_core::context::git_branch(&runtime.workspace).unwrap_or_default();
    eprintln!(
        "{} {} [{}/{}] session {}",
        crate::themes::ansi(&theme_name, "1;38;5;209", "◆ AXIOM"),
        if branch.is_empty() {
            String::new()
        } else {
            format!("({})", branch)
        },
        runtime.provider_id,
        runtime.model(),
        runtime.session.id
    );
    eprintln!(
        "Type /help for commands, !<shell> to run a command, @file to attach files. Ctrl+C exits."
    );
    let approver = inline_approver(auto_approve);
    let mut exit_code = 0;
    loop {
        let prompt = format!("{} {} › ", runtime.session.mode.label(), runtime.model());
        let line = match rl.readline(&prompt) {
            Ok(l) => l,
            Err(ReadlineError::Interrupted) => break,
            Err(ReadlineError::Eof) => break,
            Err(e) => {
                eprintln!("input error: {}", e);
                break;
            }
        };
        let trimmed = line.trim().to_string();
        if trimmed.is_empty() {
            continue;
        }
        rl.add_history_entry(trimmed.clone()).ok();
        rl.save_history(&history_path).ok();
        if trimmed == "!multi" || trimmed == "/multi" {
            let mut block = String::new();
            eprintln!("multiline: finish with !send, discard with !cancel");
            while let Ok(l) = rl.readline("... ") {
                let t = l.trim().to_string();
                if t == "!send" {
                    break;
                }
                if t == "!cancel" {
                    block.clear();
                    break;
                }
                if !block.is_empty() {
                    block.push('\n');
                }
                block.push_str(&l);
            }
            if block.trim().is_empty() {
                continue;
            }
            let block_mode = runtime.session.mode;
            let code = submit(runtime, &block, block_mode, auto_approve, approver.clone()).await?;
            if code == -1 {
                break;
            }
            continue;
        }
        if let Some(cmd) = is_bang_shell(&trimmed) {
            match runtime.run_bang_shell(&cmd, Some(approver.clone())).await {
                Ok(out) => println!("{}", out),
                Err(e) => eprintln!("shell error: {}", e),
            }
            continue;
        }
        if let Some((cmd, args)) = parse_slash(&trimmed) {
            if cmd == "key" {
                let target = args
                    .split_whitespace()
                    .next()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| runtime.provider_id.clone());
                if !runtime.cfg.providers.contains_key(&target) {
                    eprintln!("unknown provider {} — see: axiom provider list", target);
                    continue;
                }
                let prompt_target = target.clone();
                let entered = tokio::task::spawn_blocking(move || {
                    rpassword::prompt_password(format!(
                        "API key for {} (hidden, Enter cancels): ",
                        prompt_target
                    ))
                })
                .await;
                match entered {
                    Ok(Ok(secret)) if !secret.trim().is_empty() => {
                        if axiom_core::creds::store_key(&target, secret.trim()) {
                            println!("API key saved to keychain for {}", target);
                            if runtime.provider_id == target {
                                let _ = runtime.refresh_provider_key();
                            }
                        } else {
                            eprintln!(
                                "keychain unavailable — set the provider env var instead (see: axiom auth status)"
                            );
                        }
                    }
                    _ => eprintln!("cancelled — no key stored"),
                }
                continue;
            }
            match handle_slash(runtime, &cmd, &args, &crate::themes::theme_names()).await {
                Ok(SlashResult::Exit) => break,
                Ok(SlashResult::Clear) => {
                    println!("\x1b[2J\x1b[H");
                    continue;
                }
                Ok(SlashResult::Message(m)) => {
                    println!("{}", m);
                    continue;
                }
                Ok(SlashResult::PickModel) => {
                    match pick_model_inline(runtime).await {
                        Ok(Some(model)) => {
                            if let Err(e) = runtime.set_model(&model) {
                                eprintln!("error: {}", e);
                            } else {
                                println!("model set to {}", model);
                            }
                        }
                        Ok(None) => {}
                        Err(e) => eprintln!("error: {}", e),
                    }
                    continue;
                }
                Ok(SlashResult::ViewDiff(text)) => {
                    println!("{}", crate::preview_lines(&text, 400));
                    continue;
                }
                Ok(SlashResult::ThemeChanged) => {
                    println!("theme set to {}", runtime.cfg.ui.theme);
                    continue;
                }
                Ok(SlashResult::Turn { prompt, mode }) => {
                    let code =
                        submit(runtime, &prompt, mode, auto_approve, approver.clone()).await?;
                    if code == -1 {
                        break;
                    }
                    continue;
                }
                Ok(SlashResult::DraftCommit) => {
                    match crate::commands::draft_commit(runtime, approver.clone()).await {
                        Ok(msg) => println!("{}", msg),
                        Err(e) => eprintln!("commit error: {}", e),
                    }
                    continue;
                }
                Ok(SlashResult::ConfirmUpdate(info)) => {
                    let file_label = if info.file_name.is_empty() {
                        info.download_url.clone()
                    } else {
                        info.file_name.clone()
                    };
                    let decision = approver
                        .approve(axiom_core::tools::ApprovalRequest {
                            tool: "self_update".into(),
                            summary: format!(
                                "install axiom-agent {} ({}) — restart Axiom afterwards",
                                info.latest_version, file_label
                            ),
                            effect: "write",
                            diff: None,
                            path: None,
                        })
                        .await;
                    if decision == axiom_core::tools::ApprovalDecision::Deny {
                        println!("update cancelled");
                        continue;
                    }
                    eprintln!("downloading axiom-agent {} …", info.latest_version);
                    match axiom_core::update::download_and_install(&info).await {
                        Ok(message) => println!("{}", message),
                        Err(e) => eprintln!("update failed: {}", e),
                    }
                    continue;
                }
                Ok(SlashResult::Multi) => continue,
                Err(e) => {
                    eprintln!("error: {}", e);
                    continue;
                }
            }
        }
        let session_mode = runtime.session.mode;
        let code = submit(
            runtime,
            &trimmed,
            session_mode,
            auto_approve,
            approver.clone(),
        )
        .await?;
        if code == -1 {
            break;
        }
        exit_code = if code == 130 { 130 } else { exit_code };
    }
    rl.save_history(&history_path).ok();
    Ok(exit_code)
}

async fn submit(
    runtime: &mut ChatRuntime,
    prompt: &str,
    mode: Mode,
    auto_approve: bool,
    approver: Arc<dyn axiom_core::tools::Approver>,
) -> Result<i32> {
    let outcome = crate::headless::drive_turn(
        runtime,
        prompt,
        mode,
        true,
        auto_approve,
        Some(approver),
        crate::headless::OutFormat::Text,
    )
    .await?;
    Ok(if outcome.cancelled { 130 } else { 0 })
}

async fn pick_model_inline(runtime: &mut ChatRuntime) -> Result<Option<String>> {
    let Some(profile) = runtime.profile() else {
        anyhow::bail!("no active provider profile");
    };
    let key = axiom_core::creds::resolve_key(&runtime.provider_id, &profile);
    let models = axiom_core::llm::fetch_models(&runtime.provider_id, &profile, key).await?;
    if models.is_empty() {
        println!(
            "no models returned by provider; current: {}",
            runtime.model()
        );
        return Ok(None);
    }
    println!("Models for {}:", runtime.provider_id);
    for (i, m) in models.iter().take(60).enumerate() {
        println!("  {:>2}. {}", i + 1, m.id);
    }
    let mut rl = DefaultEditor::new()?;
    let answer = rl
        .readline("Model number or id (Enter to cancel): ")
        .unwrap_or_default();
    let answer = answer.trim().to_string();
    if answer.is_empty() {
        return Ok(None);
    }
    if let Ok(n) = answer.parse::<usize>() {
        if n >= 1 && n <= models.len() {
            return Ok(Some(models[n - 1].id.clone()));
        }
    }
    Ok(Some(answer))
}

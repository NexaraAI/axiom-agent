use crate::config::PolicyConfig;
use crate::context::{load_ignore_patterns, walk_files, SKIP_DIRS};
use crate::policy::{decision_for, evaluate_path, is_secret_path, Decision, SideEffect};
use crate::proof::ProofRecorder;
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub tool: String,
    pub summary: String,
    pub effect: &'static str,
    pub diff: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    AllowOnce,
    AllowAlways,
    Deny,
}

#[async_trait]
pub trait Approver: Send + Sync {
    async fn approve(&self, request: ApprovalRequest) -> ApprovalDecision;
}

pub struct ToolContext {
    pub workspace: PathBuf,
    pub policy: PolicyConfig,
    pub auto_approve: bool,
    pub session_id: String,
    pub plan_mode: bool,
    pub shell_timeout_secs: u64,
    pub approver: Option<Arc<dyn Approver>>,
    pub proof: Option<Arc<Mutex<ProofRecorder>>>,
    pub checkpoints: Vec<String>,
    pub session_always_allow: Vec<String>,
}

impl ToolContext {
    pub fn new(workspace: PathBuf, policy: PolicyConfig, session_id: String) -> Self {
        Self {
            workspace,
            policy,
            auto_approve: false,
            session_id,
            plan_mode: false,
            shell_timeout_secs: 120,
            approver: None,
            proof: None,
            checkpoints: Vec::new(),
            session_always_allow: Vec::new(),
        }
    }

    pub async fn gate(
        &mut self,
        tool: &str,
        effect: SideEffect,
        summary: &str,
        diff: Option<String>,
        path: Option<String>,
    ) -> Result<(), String> {
        let decision = decision_for(&self.policy, effect);
        if self.session_always_allow.iter().any(|t| t == tool) {
            return Ok(());
        }
        match decision {
            Decision::Allow => Ok(()),
            Decision::Deny => Err(format!(
                "denied by policy for {} ({})",
                effect.label(),
                tool
            )),
            Decision::Ask => {
                if self.auto_approve {
                    return Ok(());
                }
                let Some(approver) = self.approver.clone() else {
                    return Err(format!(
                        "approval required for {} but no approver available (policy {}): {}",
                        effect.label(),
                        tool,
                        summary
                    ));
                };
                let req = ApprovalRequest {
                    tool: tool.into(),
                    summary: summary.into(),
                    effect: effect.label(),
                    diff,
                    path,
                };
                self.record(
                    "approval_request",
                    json!({"tool": tool, "effect": effect.label(), "summary": summary}),
                );
                match approver.approve(req).await {
                    ApprovalDecision::AllowOnce => Ok(()),
                    ApprovalDecision::AllowAlways => {
                        self.session_always_allow.push(tool.into());
                        Ok(())
                    }
                    ApprovalDecision::Deny => {
                        self.record("approval_denied", json!({"tool": tool}));
                        Err(format!("user denied {}: {}", tool, summary))
                    }
                }
            }
        }
    }

    pub fn record(&self, kind: &str, data: Value) {
        if let Some(p) = &self.proof {
            if let Ok(mut g) = p.lock() {
                g.record(kind, data);
            }
        }
    }

    fn checkpoint(&mut self, files: &[PathBuf]) -> Result<(), String> {
        if files.is_empty() {
            return Ok(());
        }
        match crate::checkpoint::create_checkpoint(&self.session_id, &self.workspace, files) {
            Ok(cp) => {
                self.checkpoints.push(cp.id.clone());
                self.record("checkpoint", json!({"id": cp.id, "files": files.len()}));
                Ok(())
            }
            Err(e) => Err(format!("checkpoint failed: {}", e)),
        }
    }
}

pub struct ToolOutput {
    pub text: String,
    pub is_error: bool,
}

fn ok(text: impl Into<String>) -> ToolOutput {
    ToolOutput {
        text: text.into(),
        is_error: false,
    }
}

fn err(text: impl Into<String>) -> ToolOutput {
    ToolOutput {
        text: text.into(),
        is_error: true,
    }
}

pub fn read_only_tools() -> &'static [&'static str] {
    &[
        "read_file",
        "list_project",
        "glob_files",
        "grep_files",
        "git_status",
        "git_diff",
        "todo_write",
        "fetch_web",
        "task",
    ]
}

pub fn tool_specs(tools_enabled: bool, plan_mode: bool) -> Vec<Value> {
    if !tools_enabled {
        return Vec::new();
    }
    let mut specs = vec![
        json!({"name": "read_file", "description": "Read a text file inside the workspace, optionally by line range.", "parameters": {"type": "object", "properties": {"path": {"type": "string"}, "offset": {"type": "integer"}, "limit": {"type": "integer"}}, "required": ["path"]}}),
        json!({"name": "list_project", "description": "List workspace files (respects ignore rules).", "parameters": {"type": "object", "properties": {"max_files": {"type": "integer"}}}}),
        json!({"name": "glob_files", "description": "Find files by glob pattern such as src/**/*.rs.", "parameters": {"type": "object", "properties": {"pattern": {"type": "string"}}, "required": ["pattern"]}}),
        json!({"name": "grep_files", "description": "Search file contents. Set regex=true for a regular expression.", "parameters": {"type": "object", "properties": {"query": {"type": "string"}, "regex": {"type": "boolean"}, "path": {"type": "string"}}, "required": ["query"]}}),
        json!({"name": "git_status", "description": "Show git branch and short status.", "parameters": {"type": "object", "properties": {}}}),
        json!({"name": "git_diff", "description": "Show git diff, optionally staged only.", "parameters": {"type": "object", "properties": {"staged": {"type": "boolean"}}}}),
        json!({"name": "fetch_web", "description": "Fetch a public HTTPS URL and return its text.", "parameters": {"type": "object", "properties": {"url": {"type": "string"}}, "required": ["url"]}}),
        json!({"name": "todo_write", "description": "Replace the current todo list.", "parameters": {"type": "object", "properties": {"items": {"type": "array", "items": {"type": "object", "properties": {"text": {"type": "string"}, "done": {"type": "boolean"}}, "required": ["text"]}}}, "required": ["items"]}}),
        json!({"name": "task", "description": "Delegate a focused subtask to a read-only subagent and return its summary.", "parameters": {"type": "object", "properties": {"prompt": {"type": "string"}}, "required": ["prompt"]}}),
    ];
    if !plan_mode {
        specs.push(json!({"name": "write_file", "description": "Create or overwrite a file inside the workspace.", "parameters": {"type": "object", "properties": {"path": {"type": "string"}, "content": {"type": "string"}}, "required": ["path", "content"]}}));
        specs.push(json!({"name": "edit_file", "description": "Replace exact unique old_text with new_text in a file.", "parameters": {"type": "object", "properties": {"path": {"type": "string"}, "old_text": {"type": "string"}, "new_text": {"type": "string"}}, "required": ["path", "old_text", "new_text"]}}));
        specs.push(json!({"name": "run_shell", "description": "Run a shell command in the workspace and return combined output.", "parameters": {"type": "object", "properties": {"command": {"type": "string"}}, "required": ["command"]}}));
    }
    specs
}

pub async fn execute_tool(ctx: &mut ToolContext, name: &str, args: &Value) -> ToolOutput {
    let start = std::time::Instant::now();
    let out = execute_inner(ctx, name, args).await;
    ctx.record("tool_call", json!({"tool": name, "args": args, "is_error": out.is_error, "chars": out.text.chars().count(), "ms": start.elapsed().as_millis() as u64}));
    out
}

async fn execute_inner(ctx: &mut ToolContext, name: &str, args: &Value) -> ToolOutput {
    if ctx.plan_mode && !read_only_tools().contains(&name) {
        return err(format!("tool {} is unavailable in plan mode", name));
    }
    match name {
        "read_file" => read_file(ctx, args).await,
        "write_file" => write_file(ctx, args).await,
        "edit_file" => edit_file(ctx, args).await,
        "list_project" => list_project(ctx, args),
        "glob_files" => glob_files(ctx, args),
        "grep_files" => grep_files(ctx, args),
        "run_shell" => run_shell(ctx, args).await,
        "fetch_web" => fetch_web(ctx, args).await,
        "git_status" => git_status(ctx),
        "git_diff" => git_diff(ctx, args),
        _ => err(format!("unknown tool {}", name)),
    }
}

fn arg_str<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

async fn read_file(ctx: &mut ToolContext, args: &Value) -> ToolOutput {
    let path_str = arg_str(args, "path");
    if path_str.is_empty() {
        return err("read_file requires path");
    }
    let target = match evaluate_path(&ctx.policy, &ctx.workspace, Path::new(path_str), false) {
        Ok(p) => p,
        Err(h) => return err(h.reason),
    };
    if ctx
        .gate(
            "read_file",
            SideEffect::Read,
            &format!("read {}", target.display()),
            None,
            Some(path_str.into()),
        )
        .await
        .is_err()
    {
        let d = decision_for(&ctx.policy, SideEffect::Read);
        if d == Decision::Deny {
            return err("read denied by policy");
        }
    }
    match std::fs::read(&target) {
        Ok(bytes) => {
            if bytes.contains(&0) {
                return err("file appears to be binary");
            }
            let text = String::from_utf8_lossy(&bytes).to_string();
            let offset = args
                .get("offset")
                .and_then(|v| v.as_u64())
                .unwrap_or(1)
                .max(1) as usize;
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(2000) as usize;
            let total_lines = text.lines().count();
            let show_end = (offset + limit - 1).min(total_lines);
            let mut numbered = format!(
                "{} · {} lines total, showing lines {}-{}\n",
                path_str, total_lines, offset, show_end
            );
            if offset > total_lines {
                numbered.push_str("(offset is past the end of the file)\n");
            }
            for (i, line) in text.lines().enumerate() {
                if i + 1 >= offset && i + 1 < offset + limit {
                    numbered.push_str(&format!("{:>5} | {}\n", i + 1, line));
                }
            }
            ok(crate::context::cap_chars(&numbered, 100_000))
        }
        Err(e) => err(format!("cannot read {}: {}", target.display(), e)),
    }
}

async fn write_file(ctx: &mut ToolContext, args: &Value) -> ToolOutput {
    let path_str = arg_str(args, "path");
    let content = arg_str(args, "content");
    if path_str.is_empty() {
        return err("write_file requires path");
    }
    let target = match evaluate_path(&ctx.policy, &ctx.workspace, Path::new(path_str), true) {
        Ok(p) => p,
        Err(h) => return err(h.reason),
    };
    let old = std::fs::read_to_string(&target).unwrap_or_default();
    let existed = target.exists();
    let diff = if existed {
        Some(crate::diff::unified(&old, content, path_str))
    } else {
        Some(format!(
            "new file {} ({} lines)\n",
            path_str,
            content.lines().count()
        ))
    };
    if let Err(e) = ctx
        .gate(
            "write_file",
            SideEffect::Write,
            &format!("write {} ({} chars)", path_str, content.len()),
            diff,
            Some(path_str.into()),
        )
        .await
    {
        return err(e);
    }
    if existed {
        if let Err(e) = ctx.checkpoint(std::slice::from_ref(&target)) {
            return err(e);
        }
    }
    if let Some(parent) = target.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return err(format!("cannot create directory: {}", e));
        }
    }
    match crate::atomic::write_atomic(&target, content.as_bytes()) {
        Ok(()) => {
            let (add, del) = crate::diff::changed_lines(&old, content);
            ok(format!(
                "wrote {} ({} lines, +{} -{})",
                path_str,
                content.lines().count(),
                add,
                del
            ))
        }
        Err(e) => err(format!("write failed: {}", e)),
    }
}

async fn edit_file(ctx: &mut ToolContext, args: &Value) -> ToolOutput {
    let path_str = arg_str(args, "path");
    let old_text = arg_str(args, "old_text");
    let new_text = arg_str(args, "new_text");
    if path_str.is_empty() || old_text.is_empty() {
        return err("edit_file requires path and old_text");
    }
    let target = match evaluate_path(&ctx.policy, &ctx.workspace, Path::new(path_str), true) {
        Ok(p) => p,
        Err(h) => return err(h.reason),
    };
    let old = match std::fs::read_to_string(&target) {
        Ok(t) => t,
        Err(e) => return err(format!("cannot read {}: {}", path_str, e)),
    };
    let count = old.matches(old_text).count();
    if count == 0 {
        return err(format!("old_text not found in {}", path_str));
    }
    if count > 1 {
        return err(format!(
            "old_text appears {} times in {}; include more context to make it unique",
            count, path_str
        ));
    }
    let updated = old.replacen(old_text, new_text, 1);
    let diff = Some(crate::diff::unified(&old, &updated, path_str));
    if let Err(e) = ctx
        .gate(
            "edit_file",
            SideEffect::Write,
            &format!("edit {}", path_str),
            diff,
            Some(path_str.into()),
        )
        .await
    {
        return err(e);
    }
    if let Err(e) = ctx.checkpoint(std::slice::from_ref(&target)) {
        return err(e);
    }
    match crate::atomic::write_atomic(&target, updated.as_bytes()) {
        Ok(()) => ok(format!("edited {}", path_str)),
        Err(e) => err(format!("edit failed: {}", e)),
    }
}

fn list_project(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let max = args
        .get("max_files")
        .and_then(|v| v.as_u64())
        .unwrap_or(400) as usize;
    let tree = crate::context::project_tree(&ctx.workspace, max.min(5000));
    let mut s = format!("Workspace {}\n\n", ctx.workspace.display());
    if let Some(cmd) = crate::context::detect_test_command(&ctx.workspace) {
        s.push_str(&format!("Test command: {}\n\n", cmd));
    }
    s.push_str(&tree);
    ok(s)
}

fn glob_files(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let pattern = arg_str(args, "pattern");
    if pattern.is_empty() {
        return err("glob_files requires pattern");
    }
    let files = walk_files(&ctx.workspace, 20_000);
    let mut hits = Vec::new();
    for f in &files {
        if let Ok(rel) = f.strip_prefix(&ctx.workspace) {
            let rel_s = rel.display().to_string().replace('\\', "/");
            if crate::context::glob_match(pattern, &rel_s)
                || crate::context::glob_match(
                    pattern,
                    rel.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                )
            {
                hits.push(rel_s);
            }
        }
    }
    hits.sort();
    hits.truncate(300);
    ok(format!(
        "{} match(es) for {}\n{}",
        hits.len(),
        pattern,
        hits.join("\n")
    ))
}

fn grep_files(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let query = arg_str(args, "query");
    if query.is_empty() {
        return err("grep_files requires query");
    }
    let use_regex = args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false);
    let re = if use_regex {
        match regex::Regex::new(query) {
            Ok(r) => Some(r),
            Err(e) => return err(format!("invalid regex: {}", e)),
        }
    } else {
        None
    };
    let base = match args.get("path").and_then(|v| v.as_str()) {
        Some(p) if !p.is_empty() => ctx.workspace.join(p),
        _ => ctx.workspace.clone(),
    };
    let patterns = load_ignore_patterns(&ctx.workspace);
    let mut files = Vec::new();
    collect_grep_files(&base, &ctx.workspace, &patterns, &mut files);
    let mut hits = Vec::new();
    for f in &files {
        if hits.len() >= 250 {
            break;
        }
        let bytes = match std::fs::read(f) {
            Ok(b) => b,
            Err(_) => continue,
        };
        if bytes.contains(&0) || bytes.len() > 2_000_000 {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        for (i, line) in text.lines().enumerate() {
            let matched = match &re {
                Some(r) => r.is_match(line),
                None => line.contains(query),
            };
            if matched {
                let rel = f
                    .strip_prefix(&ctx.workspace)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| f.display().to_string());
                hits.push(format!(
                    "{}:{}: {}",
                    rel,
                    i + 1,
                    crate::context::cap_chars(line.trim(), 220)
                ));
                if hits.len() >= 250 {
                    break;
                }
            }
        }
    }
    if hits.is_empty() {
        ok(format!("no matches for {}", query))
    } else {
        ok(format!("{} match(es)\n{}", hits.len(), hits.join("\n")))
    }
}

fn collect_grep_files(dir: &Path, root: &Path, patterns: &[String], out: &mut Vec<PathBuf>) {
    if dir.is_file() {
        out.push(dir.to_path_buf());
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
    paths.sort();
    for p in paths {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if SKIP_DIRS.contains(&name) {
            continue;
        }
        if let Ok(rel) = p.strip_prefix(root) {
            if crate::context::is_ignored(rel, patterns) {
                continue;
            }
        }
        if p.is_dir() {
            collect_grep_files(&p, root, patterns, out);
        } else {
            out.push(p);
        }
        if out.len() > 20_000 {
            return;
        }
    }
}

async fn run_shell(ctx: &mut ToolContext, args: &Value) -> ToolOutput {
    let command = arg_str(args, "command");
    if command.is_empty() {
        return err("run_shell requires command");
    }
    let lower = command.to_ascii_lowercase();
    for danger in [
        "rm -rf",
        "remove-item -recurse",
        "del /",
        "format ",
        "mkfs",
        "dd if=",
    ] {
        if lower.contains(danger) {
            return err(format!(
                "command blocked as destructive: {}",
                crate::context::cap_chars(command, 120)
            ));
        }
    }
    if let Err(e) = ctx
        .gate("run_shell", SideEffect::Process, command, None, None)
        .await
    {
        return err(e);
    }
    let (prog, prefix) = crate::context::shell_program();
    let timeout = std::time::Duration::from_secs(ctx.shell_timeout_secs.max(1));
    let fut = tokio::process::Command::new(&prog)
        .args(&prefix)
        .arg(command)
        .current_dir(&ctx.workspace)
        .output();
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(out)) => {
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            if !stderr.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str("[stderr]\n");
                text.push_str(&stderr);
            }
            let status = out
                .status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "signal".into());
            let header = format!("exit code {}\n", status);
            ok(format!(
                "{}{}",
                header,
                crate::context::cap_chars(&text, 30_000)
            ))
        }
        Ok(Err(e)) => err(format!("failed to run command: {}", e)),
        Err(_) => err("command timed out"),
    }
}

async fn fetch_web(ctx: &mut ToolContext, args: &Value) -> ToolOutput {
    let url = arg_str(args, "url");
    if url.is_empty() {
        return err("fetch_web requires url");
    }
    if let Err(e) = validate_public_url(url) {
        return err(e);
    }
    if let Err(e) = ctx
        .gate(
            "fetch_web",
            SideEffect::Network,
            &format!("fetch {}", url),
            None,
            None,
        )
        .await
    {
        return err(e);
    }
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            attempt.stop()
        } else if should_follow_redirect(attempt.url().as_str()) {
            attempt.follow()
        } else {
            attempt.error("redirect to a blocked or non-https URL")
        }
    });
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .connect_timeout(std::time::Duration::from_secs(10))
        .redirect(policy)
        .build();
    let client = match client {
        Ok(c) => c,
        Err(e) => return err(format!("http client: {}", e)),
    };
    match client
        .get(url)
        .headers(crate::llm::user_agent())
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status();
            let final_url = resp.url().to_string();
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string()
                .to_ascii_lowercase();
            use futures_util::StreamExt as _;
            let mut stream = resp.bytes_stream();
            let mut bytes = Vec::new();
            let mut read_error: Option<String> = None;
            while let Some(chunk) = stream.next().await {
                match chunk {
                    Ok(part) => {
                        bytes.extend_from_slice(&part);
                        if bytes.len() >= 1_000_000 {
                            bytes.truncate(1_000_000);
                            break;
                        }
                    }
                    Err(e) => {
                        read_error = Some(format!("read body: {}", e));
                        break;
                    }
                }
            }
            if let Some(e) = read_error {
                return err(e);
            }
            let raw = String::from_utf8_lossy(&bytes).to_string();
            let mut out = format!("status {} · {}\n", status, final_url);
            if content_type.contains("text/plain") || content_type.contains("json") {
                out.push_str(&raw);
            } else {
                let (title, body) = html_to_text(&raw, &final_url);
                if let Some(title) = title {
                    out.push_str(&format!("Title: {}\n\n", title));
                }
                out.push_str(&body);
            }
            ok(crate::context::cap_chars(&out, 40_000))
        }
        Err(e) => err(format!("fetch failed: {}", e)),
    }
}

pub fn should_follow_redirect(url: &str) -> bool {
    validate_public_url(url).is_ok()
}

pub fn validate_public_url(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("invalid url: {}", e))?;
    if parsed.scheme() != "https" {
        return Err("only https URLs are allowed".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URLs with embedded credentials are blocked".into());
    }
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let bare_host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty()
        || bare_host == "localhost"
        || bare_host.ends_with(".local")
        || bare_host.ends_with(".internal")
    {
        return Err("local/internal hosts are blocked".into());
    }
    if let Ok(ip) = bare_host.parse::<std::net::IpAddr>() {
        if is_blocked_ip(ip) {
            return Err("private/loopback/reserved IP hosts are blocked".into());
        }
    }
    Ok(())
}

fn is_blocked_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
        }
        std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || v6.is_multicast(),
    }
}

pub fn html_to_text(raw: &str, base_url: &str) -> (Option<String>, String) {
    let title = extract_title(raw);
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    let mut skip_tag: Option<String> = None;
    let mut skip_depth = 0usize;
    let mut in_pre = false;
    let mut pre_buf = String::new();
    let mut pending_link: Option<String> = None;
    while i < chars.len() {
        if chars[i] == '<' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '>' {
                j += 1;
            }
            if j >= chars.len() {
                break;
            }
            let tag_raw: String = chars[i + 1..j].iter().collect();
            let trimmed = tag_raw.trim_start();
            let closing = trimmed.starts_with('/');
            let tag = trimmed
                .trim_start_matches('/')
                .trim_start()
                .to_ascii_lowercase();
            let self_closing = !closing && tag.trim_end().ends_with('/');
            let name: String = tag
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            i = j + 1;
            if in_pre {
                if closing && name == "pre" {
                    out.push_str("\n```\n");
                    out.push_str(pre_buf.trim_end_matches('\n'));
                    out.push_str("\n```\n");
                    pre_buf.clear();
                    in_pre = false;
                }
                continue;
            }
            if let Some(skip) = &skip_tag {
                if !closing && !self_closing && &name == skip {
                    skip_depth += 1;
                } else if closing && &name == skip {
                    if skip_depth <= 1 {
                        skip_tag = None;
                        skip_depth = 0;
                    } else {
                        skip_depth -= 1;
                    }
                }
                continue;
            }
            if !closing
                && !self_closing
                && matches!(
                    name.as_str(),
                    "script"
                        | "style"
                        | "nav"
                        | "footer"
                        | "header"
                        | "aside"
                        | "svg"
                        | "form"
                        | "noscript"
                        | "iframe"
                        | "button"
                        | "select"
                        | "textarea"
                )
            {
                skip_tag = Some(name);
                skip_depth = 1;
                continue;
            }
            match name.as_str() {
                "pre" if !closing => {
                    in_pre = true;
                    pre_buf.clear();
                }
                "br" => out.push('\n'),
                "li" if !closing => out.push_str("\n• "),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level: usize = name[1..].parse().unwrap_or(2);
                    if closing {
                        out.push_str("\n\n");
                    } else {
                        out.push_str(&format!("\n\n{} ", "#".repeat(level)));
                    }
                }
                "p" | "blockquote" => {
                    if closing {
                        out.push_str("\n\n");
                    } else {
                        out.push('\n');
                    }
                }
                "div" | "section" | "article" | "ul" | "ol" | "tr" | "table" if closing => {
                    out.push('\n')
                }
                "a" => {
                    if closing {
                        if let Some(href) = pending_link.take() {
                            if !href.is_empty() {
                                out.push_str(&format!(" ({})", href));
                            }
                        }
                    } else if !self_closing {
                        pending_link =
                            attr_value(&tag_raw, "href").map(|h| resolve_url(base_url, &h));
                    }
                }
                "img" => {
                    if let Some(alt) = attr_value(&tag_raw, "alt") {
                        let alt = alt.trim();
                        if !alt.is_empty() {
                            out.push_str(&format!(" [image: {}]", alt));
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if skip_tag.is_some() {
            i += 1;
            continue;
        }
        if in_pre {
            pre_buf.push(chars[i]);
        } else {
            out.push(chars[i]);
        }
        i += 1;
    }
    if in_pre && !pre_buf.is_empty() {
        out.push_str("\n```\n");
        out.push_str(pre_buf.trim_end_matches('\n'));
        out.push_str("\n```\n");
    }
    let decoded = decode_entities(&out);
    (title, tidy_whitespace(&decoded))
}

fn extract_title(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let gt = lower[start..].find('>')? + start + 1;
    let end = lower[gt..].find("</title")? + gt;
    let text = decode_entities(&raw[gt..end]);
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn attr_value(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{}=", attr);
    let pos = lower.find(&needle)? + needle.len();
    let rest = &tag[pos..];
    let first = rest.chars().next()?;
    if first == '"' || first == '\'' {
        let end = rest[1..].find(first)? + 1;
        Some(rest[1..end].to_string())
    } else {
        let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        Some(rest[..end].trim_end_matches('/').to_string())
    }
}

fn resolve_url(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.is_empty() {
        return String::new();
    }
    match reqwest::Url::parse(base) {
        Ok(parsed) => parsed
            .join(href)
            .map(|u| u.to_string())
            .unwrap_or_else(|_| href.to_string()),
        Err(_) => href.to_string(),
    }
}

pub fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '&' {
            let mut j = i + 1;
            while j < chars.len() && j - i <= 10 && chars[j] != ';' {
                j += 1;
            }
            if j < chars.len() && chars[j] == ';' && j > i + 1 {
                let entity: String = chars[i + 1..j].iter().collect();
                let decoded = match entity.as_str() {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ => decode_numeric_entity(&entity),
                };
                if let Some(c) = decoded {
                    out.push(c);
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn decode_numeric_entity(entity: &str) -> Option<char> {
    let digits = entity.strip_prefix('#')?;
    let code = if let Some(hex) = digits
        .strip_prefix('x')
        .or_else(|| digits.strip_prefix('X'))
    {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        digits.parse::<u32>().ok()?
    };
    let c = char::from_u32(code)?;
    if c.is_control() && c != '\n' && c != '\t' {
        None
    } else {
        Some(c)
    }
}

fn tidy_whitespace(input: &str) -> String {
    let mut out_lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut blank_run = 0usize;
    for line in input.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            out_lines.push(line.to_string());
            blank_run = 0;
            continue;
        }
        if in_fence {
            out_lines.push(line.to_string());
            continue;
        }
        let collapsed: String = {
            let mut s = String::with_capacity(line.len());
            let mut last_space = true;
            for c in line.chars() {
                if c.is_whitespace() {
                    if !last_space {
                        s.push(' ');
                        last_space = true;
                    }
                } else {
                    s.push(c);
                    last_space = false;
                }
            }
            s.trim().to_string()
        };
        if collapsed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                out_lines.push(String::new());
            }
            continue;
        }
        blank_run = 0;
        out_lines.push(collapsed);
    }
    while matches!(out_lines.first(), Some(l) if l.is_empty()) {
        out_lines.remove(0);
    }
    while matches!(out_lines.last(), Some(l) if l.is_empty()) {
        out_lines.pop();
    }
    out_lines.join("\n")
}

fn git_status(ctx: &ToolContext) -> ToolOutput {
    let branch = crate::context::git_branch(&ctx.workspace).unwrap_or_else(|| "(detached)".into());
    match crate::context::git_status_short(&ctx.workspace) {
        Some(s) => ok(format!("branch: {}\nstatus:\n{}", branch, s)),
        None => err("not a git repository or git unavailable"),
    }
}

fn git_diff(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let staged = args
        .get("staged")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut git_args = vec!["diff"];
    if staged {
        git_args.push("--staged");
    }
    git_args.push("--stat");
    let stat = crate::context::run_git(&ctx.workspace, &git_args).unwrap_or_default();
    git_args = vec!["diff"];
    if staged {
        git_args.push("--staged");
    }
    let body = crate::context::run_git(&ctx.workspace, &git_args).unwrap_or_default();
    if stat.is_empty() && body.is_empty() {
        return ok("no diff");
    }
    ok(crate::context::cap_chars(
        &format!("{}\n{}", stat, body),
        60_000,
    ))
}

pub fn guard_path(workspace: &Path, raw: &str) -> Result<PathBuf, String> {
    if is_secret_path(Path::new(raw)) {
        return Err(format!("secret path blocked: {}", raw));
    }
    crate::policy::containment(workspace, Path::new(raw))
}

pub fn infer_approval_effect(tool: &str) -> SideEffect {
    match tool {
        "write_file" | "edit_file" => SideEffect::Write,
        "run_shell" => SideEffect::Process,
        "fetch_web" => SideEffect::Network,
        "git_commit" => SideEffect::GitWrite,
        _ => SideEffect::Read,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_urls() {
        assert!(validate_public_url("http://example.com").is_err());
        assert!(validate_public_url("https://localhost/x").is_err());
        assert!(validate_public_url("https://127.0.0.1/x").is_err());
        assert!(validate_public_url("https://user:pass@example.com").is_err());
        assert!(validate_public_url("https://example.com/page").is_ok());
    }

    #[test]
    fn html_extraction_is_readable() {
        let (title, text) = html_to_text(
            "<html><head><title>Demo &amp; Test</title><style>x{}</style></head><body><nav>menu junk</nav><h1>Hello</h1><p>Fish &amp; Chips &lt;3 <a href=\"/docs\">the docs</a></p><script>alert(1)</script><ul><li>One</li><li>Two</li></ul><pre>line1\n  indented</pre></body></html>",
            "https://example.com/page",
        );
        assert_eq!(title.as_deref(), Some("Demo & Test"));
        assert!(text.contains("# Hello"), "{}", text);
        assert!(text.contains("Fish & Chips <3"), "{}", text);
        assert!(text.contains("(https://example.com/docs)"), "{}", text);
        assert!(text.contains("• One"), "{}", text);
        assert!(text.contains("```"), "{}", text);
        assert!(text.contains("indented"), "{}", text);
        assert!(!text.contains("menu junk"), "{}", text);
        assert!(!text.contains("alert"), "{}", text);
    }

    #[test]
    fn redirect_validation() {
        assert!(should_follow_redirect("https://example.com/next"));
        assert!(!should_follow_redirect("http://example.com/next"));
        assert!(!should_follow_redirect("https://localhost/admin"));
        assert!(!should_follow_redirect("https://127.0.0.1/admin"));
        assert!(!should_follow_redirect("https://[::1]/admin"));
    }
}

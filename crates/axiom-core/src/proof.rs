use crate::config::axiom_home;
use crate::types::now_iso;
use anyhow::Result;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct ProofRecorder {
    session_id: String,
    provider: String,
    model: String,
    workspace: String,
    events: Vec<Value>,
    enabled: bool,
}

impl ProofRecorder {
    pub fn new(
        session_id: &str,
        provider: &str,
        model: &str,
        workspace: &str,
        enabled: bool,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            provider: provider.into(),
            model: model.into(),
            workspace: workspace.into(),
            events: Vec::new(),
            enabled,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }

    pub fn record(&mut self, kind: &str, data: Value) {
        if !self.enabled {
            return;
        }
        self.events.push(json!({
            "ts": now_iso(),
            "kind": kind,
            "data": redact_value(data),
        }));
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    pub fn finish(
        &self,
        user_request: &str,
        final_response: &str,
        outcome: &str,
    ) -> Result<Option<PathBuf>> {
        if !self.enabled {
            return Ok(None);
        }
        let dir = axiom_home().join("proofs");
        std::fs::create_dir_all(&dir)?;
        let stamp = now_iso().replace(':', "-");
        let base = dir.join(format!("{}-{}", stamp, short_id(&self.session_id)));
        let trace = json!({
            "session_id": self.session_id,
            "provider": self.provider,
            "model": self.model,
            "workspace": self.workspace,
            "outcome": outcome,
            "user_request": redact(user_request),
            "final_response": redact(final_response),
            "events": self.events,
        });
        let json_path = base.with_extension("json");
        crate::atomic::write_atomic(&json_path, serde_json::to_string_pretty(&trace)?.as_bytes())?;
        let md_path = base.with_extension("md");
        crate::atomic::write_atomic(
            &md_path,
            self.render_markdown(user_request, final_response, outcome)
                .as_bytes(),
        )?;
        Ok(Some(json_path))
    }

    fn render_markdown(&self, user_request: &str, final_response: &str, outcome: &str) -> String {
        let mut s = String::new();
        s.push_str("# Proof report\n\n");
        s.push_str(&format!("- Session: `{}`\n- Provider: `{}`  Model: `{}`\n- Workspace: `{}`\n- Outcome: **{}**\n- Recorded: {}\n\n", self.session_id, self.provider, self.model, self.workspace, outcome, now_iso()));
        s.push_str("## Request\n\n");
        s.push_str(&redact(user_request));
        s.push_str("\n\n## Events\n\n");
        for e in &self.events {
            let kind = e.get("kind").and_then(|v| v.as_str()).unwrap_or("?");
            let data = e.get("data").map(|v| v.to_string()).unwrap_or_default();
            let short: String = data.chars().take(400).collect();
            s.push_str(&format!("- `{}` {}\n", kind, short));
        }
        s.push_str("\n## Final response\n\n");
        s.push_str(&redact(final_response));
        s.push('\n');
        s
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

pub fn proofs_dir() -> PathBuf {
    axiom_home().join("proofs")
}

pub fn list_proofs() -> Result<Vec<PathBuf>> {
    let dir = proofs_dir();
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("json"))
        .collect();
    out.sort_by(|a, b| b.cmp(a));
    Ok(out)
}

pub fn proof_body(path: &std::path::Path) -> Result<String> {
    Ok(std::fs::read_to_string(path)?)
}

pub fn clean_old_proofs(older_than_days: u64) -> Result<usize> {
    let dir = proofs_dir();
    if !dir.exists() {
        return Ok(0);
    }
    let cutoff = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .saturating_sub(older_than_days * 86_400);
    let mut removed = 0;
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if let Ok(d) = modified.duration_since(std::time::UNIX_EPOCH) {
                    if d.as_secs() < cutoff {
                        let _ = std::fs::remove_file(&path);
                        removed += 1;
                    }
                }
            }
        }
    }
    Ok(removed)
}

pub fn redact(input: &str) -> String {
    let mut out = input.to_string();
    for pat in [
        "sk-",
        "xai-",
        "gsk_",
        "AIza",
        "ghp_",
        "github_pat_",
        "nvapi-",
        "Bearer ",
        "cf-aig-authorization: ",
    ] {
        out = redact_after(&out, pat);
    }
    out
}

fn redact_after(input: &str, marker: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(marker) {
        out.push_str(&rest[..idx + marker.len()]);
        rest = &rest[idx + marker.len()..];
        let keep = if marker == "sk-" { 3 } else { 0 };
        let mut token_len = 0;
        for (i, c) in rest.char_indices() {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                token_len = i + c.len_utf8();
            } else {
                break;
            }
        }
        if token_len > keep {
            out.push_str(&rest[..keep]);
            out.push_str("[REDACTED]");
            rest = &rest[token_len..];
        }
    }
    out.push_str(rest);
    out
}

pub fn redact_value(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(redact(&s)),
        Value::Array(a) => Value::Array(a.into_iter().map(redact_value).collect()),
        Value::Object(m) => {
            let mut out = serde_json::Map::new();
            for (k, val) in m {
                let lk = k.to_ascii_lowercase();
                if lk.contains("key")
                    || lk.contains("token")
                    || lk.contains("secret")
                    || lk.contains("authorization")
                {
                    out.insert(k, Value::String("[REDACTED]".into()));
                } else {
                    out.insert(k, redact_value(val));
                }
            }
            Value::Object(out)
        }
        other => other,
    }
}

#[derive(Debug, Serialize)]
pub struct Dummy {
    pub note: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_openai_keys() {
        let r = redact("key is sk-abcdefghijklmnopqrst");
        assert!(!r.contains("abcdefghijklmnopqrst"), "{}", r);
        assert!(r.contains("[REDACTED]"));
    }

    #[test]
    fn redacts_object_secrets() {
        let v = serde_json::json!({"api_key": "abc", "nested": {"token": "xyz"}, "ok": "hi"});
        let out = redact_value(v);
        assert_eq!(out["api_key"], "[REDACTED]");
        assert_eq!(out["nested"]["token"], "[REDACTED]");
        assert_eq!(out["ok"], "hi");
    }
}

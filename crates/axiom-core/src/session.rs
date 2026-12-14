use crate::config::axiom_home;
use crate::types::{new_id, now_iso, Message, Mode, TodoItem, Usage};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub workspace: String,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default)]
    pub todos: Vec<TodoItem>,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default = "d_true")]
    pub lens_enabled: bool,
    #[serde(default = "d_true")]
    pub proof_enabled: bool,
    #[serde(default)]
    pub turn_count: u64,
}

fn d_true() -> bool {
    true
}

impl Session {
    pub fn new(workspace: &Path, provider: &str, model: &str) -> Self {
        let now = now_iso();
        Self {
            id: new_id("session"),
            title: "New session".into(),
            created_at: now.clone(),
            updated_at: now,
            workspace: workspace.display().to_string(),
            provider: provider.into(),
            model: model.into(),
            mode: Mode::Build,
            messages: Vec::new(),
            todos: Vec::new(),
            usage: Usage::default(),
            cost_usd: 0.0,
            lens_enabled: true,
            proof_enabled: true,
            turn_count: 0,
        }
    }

    pub fn touch_title(&mut self, user_text: &str) {
        if self.turn_count <= 1 {
            let t: String = user_text
                .chars()
                .take(56)
                .collect::<String>()
                .replace('\n', " ");
            if !t.trim().is_empty() {
                self.title = t.trim().to_string();
            }
        }
    }

    pub fn fork(&self) -> Self {
        let mut s = self.clone();
        s.id = new_id("session");
        let now = now_iso();
        s.created_at = now.clone();
        s.updated_at = now;
        s.title = format!("{} (fork)", self.title);
        s
    }
}

pub fn sessions_dir() -> PathBuf {
    axiom_home().join("sessions")
}

pub fn session_path(id: &str) -> PathBuf {
    sessions_dir().join(format!("{}.json", sanitize_id(id)))
}

fn sanitize_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn save_session(s: &Session) -> Result<()> {
    let mut copy = s.clone();
    copy.updated_at = now_iso();
    let text = serde_json::to_string_pretty(&copy)?;
    crate::atomic::write_atomic(&session_path(&s.id), text.as_bytes())?;
    Ok(())
}

pub fn load_session(id: &str) -> Result<Session> {
    let direct = session_path(id);
    let path = if direct.exists() {
        direct
    } else {
        list_sessions()?
            .into_iter()
            .find(|s| s.id.starts_with(id))
            .map(|s| session_path(&s.id))
            .with_context(|| format!("session {} not found", id))?
    };
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    Ok(serde_json::from_str(&text)?)
}

pub fn delete_session(id: &str) -> Result<bool> {
    let s = load_session(id)?;
    let p = session_path(&s.id);
    if p.exists() {
        std::fs::remove_file(p)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

#[derive(Debug, Clone)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub updated_at: String,
    pub provider: String,
    pub model: String,
    pub turns: u64,
    pub messages: usize,
}

pub fn list_sessions() -> Result<Vec<SessionSummary>> {
    let dir = sessions_dir();
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(s) = serde_json::from_str::<Session>(&text) {
                out.push(SessionSummary {
                    id: s.id.clone(),
                    title: s.title.clone(),
                    updated_at: s.updated_at.clone(),
                    provider: s.provider.clone(),
                    model: s.model.clone(),
                    turns: s.turn_count,
                    messages: s.messages.len(),
                });
            }
        }
    }
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_truncates() {
        let mut s = Session::new(Path::new("/tmp"), "mock", "m");
        s.touch_title(&"x".repeat(200));
        assert!(s.title.chars().count() <= 56);
    }

    #[test]
    fn fork_gets_new_id() {
        let s = Session::new(Path::new("/tmp"), "mock", "m");
        let f = s.fork();
        assert_ne!(s.id, f.id);
        assert!(f.title.contains("fork"));
    }
}

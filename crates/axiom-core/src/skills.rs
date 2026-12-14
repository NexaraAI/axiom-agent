use crate::config::axiom_home;
use anyhow::{Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct Skill {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "d_kind")]
    pub kind: String,
    #[serde(default)]
    pub card: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub checksum: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub builtin: bool,
}

fn d_kind() -> String {
    "prompt".into()
}

impl Skill {
    fn score(&self, message_lower: &str) -> i32 {
        let mut s = 0;
        for kw in &self.keywords {
            if kw.is_empty() {
                continue;
            }
            if message_lower.contains(&kw.to_ascii_lowercase()) {
                s += 2;
            }
        }
        for word in self.id.split('.') {
            if message_lower.contains(word) {
                s += 1;
            }
        }
        if !self.name.is_empty() && message_lower.contains(&self.name.to_ascii_lowercase()) {
            s += 1;
        }
        s
    }
}

#[derive(Debug, Deserialize)]
struct SkillFile {
    skill: SkillInner,
    llm_card: Option<LlmCard>,
}

#[derive(Debug, Deserialize)]
struct SkillInner {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default = "d_kind")]
    kind: String,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    version: String,
    #[serde(default)]
    checksum: String,
    #[serde(default = "d_true2")]
    enabled: bool,
}

fn d_true2() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct LlmCard {
    #[serde(default)]
    body: String,
    #[serde(default)]
    text: String,
}

pub fn builtin_skills() -> Vec<Skill> {
    let raw: &[(&str, &str, &str, &[&str], &str)] = &[
        ("file.read", "Read files", "Read source files safely inside the workspace.", &["read", "open", "show file", "look at", "contents"], "When reading files, prefer targeted ranges for large files. Note line numbers when citing code."),
        ("file.write", "Write files", "Create or overwrite files after reading them first.", &["write", "create file", "overwrite", "save"], "Always read a file before overwriting it. Keep writes minimal and complete."),
        ("file.edit", "Edit files", "Precise string-replacement edits.", &["edit", "fix", "change", "patch", "modify", "refactor"], "Use exact unique old_text for edits. Make the smallest correct change."),
        ("project.scan", "Scan project", "Map the workspace structure and key files.", &["scan", "structure", "project layout", "this repo", "codebase"], "Start by scanning the project tree before proposing structural changes."),
        ("shell.run", "Run shell", "Run shell commands for builds, tests and diagnostics.", &["run", "command", "build", "test", "execute", "shell"], "Run one command at a time. Report failures with the exact error output."),
        ("git.status", "Git status", "Inspect branch and working tree state.", &["git status", "branch", "uncommitted"], "Check git status before and after code changes."),
        ("git.diff", "Git diff", "Review pending changes as a diff.", &["diff", "changes", "review my"], "Use the diff to verify changes match the request before finishing."),
        ("web.fetch", "Fetch web", "Fetch public HTTPS pages for reference.", &["fetch", "http", "url", "docs page", "website"], "Fetch only public HTTPS URLs. Summarize rather than dumping entire pages."),
        ("python.help", "Python guidance", "Idiomatic Python editing and execution guidance.", &["python", ".py"], "Follow PEP 8, type hints where helpful, and run the file after editing."),
        ("rust.help", "Rust guidance", "Rust editing, cargo and clippy guidance.", &["rust", "cargo", ".rs", "crate"], "Run cargo fmt and clippy after Rust changes; keep code comment-free and idiomatic."),
        ("test.run", "Run tests", "Detect and run the project test suite.", &["tests", "test suite", "verify", "check tests"], "After code changes, run the detected test command and report results honestly."),
        ("review.help", "Code review", "Review a diff for bugs, risks and style.", &["review", "audit", "critique", "look over"], "Review for correctness first, then safety, then style. Cite file and line."),
    ];
    raw.iter()
        .map(|(id, name, desc, kws, card)| Skill {
            id: (*id).into(),
            name: (*name).into(),
            description: (*desc).into(),
            kind: "prompt".into(),
            card: (*card).into(),
            keywords: kws.iter().map(|s| (*s).to_string()).collect(),
            version: "built-in".into(),
            checksum: String::new(),
            enabled: true,
            builtin: true,
        })
        .collect()
}

pub fn skills_dir() -> PathBuf {
    axiom_home().join("skills")
}

pub fn load_local_skills() -> Vec<Skill> {
    let dir = skills_dir();
    if !dir.exists() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(parsed) = toml::from_str::<SkillFile>(&text) {
                let card = parsed
                    .llm_card
                    .as_ref()
                    .map(|c| {
                        if !c.body.is_empty() {
                            c.body.clone()
                        } else {
                            c.text.clone()
                        }
                    })
                    .unwrap_or_default();
                out.push(Skill {
                    id: parsed.skill.id,
                    name: parsed.skill.name,
                    description: parsed.skill.description,
                    kind: parsed.skill.kind,
                    card,
                    keywords: parsed.skill.keywords,
                    version: parsed.skill.version,
                    checksum: parsed.skill.checksum,
                    enabled: parsed.skill.enabled,
                    builtin: false,
                });
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn all_skills(disabled: &[String]) -> Vec<Skill> {
    let mut all = builtin_skills();
    for s in load_local_skills() {
        if let Some(existing) = all.iter_mut().find(|b| b.id == s.id) {
            *existing = s;
        } else {
            all.push(s);
        }
    }
    for s in &mut all {
        if disabled.iter().any(|d| d == &s.id) {
            s.enabled = false;
        }
    }
    all
}

pub fn select_skills<'a>(
    skills: &'a [Skill],
    message: &str,
    max_cards: usize,
    budget_chars: usize,
) -> Vec<&'a Skill> {
    let lower = message.to_ascii_lowercase();
    let mut scored: Vec<(i32, &Skill)> = skills
        .iter()
        .filter(|s| s.enabled)
        .map(|s| (s.score(&lower), s))
        .filter(|(sc, _)| *sc > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let mut out = Vec::new();
    let mut used = 0usize;
    for (_, s) in scored {
        if out.len() >= max_cards {
            break;
        }
        let cost = s.card.len() + s.description.len() + 32;
        if used + cost > budget_chars && !out.is_empty() {
            continue;
        }
        used += cost;
        out.push(s);
    }
    out
}

pub fn render_cards(selected: &[&Skill]) -> String {
    if selected.is_empty() {
        return String::new();
    }
    let mut s = String::from("\n\n## Relevant skills\n");
    for sk in selected {
        s.push_str(&format!("### {} — {}\n", sk.id, sk.description));
        if !sk.card.trim().is_empty() {
            s.push_str(sk.card.trim());
            s.push('\n');
        }
    }
    s
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct RegistryEntry {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub manifest_url: String,
    #[serde(default)]
    pub checksum: String,
}

#[derive(Debug, Deserialize)]
struct RegistryDoc {
    #[serde(default)]
    skills: Vec<RegistryEntry>,
}

pub async fn fetch_registry(url: &str) -> Result<Vec<RegistryEntry>> {
    if url.is_empty() {
        anyhow::bail!("no skill registry URL configured");
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let text = client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let doc: RegistryDoc = serde_json::from_str(&text).context("parsing skill registry")?;
    Ok(doc.skills)
}

pub async fn install_skill(url: &str, skill_id: &str) -> Result<String> {
    let entries = fetch_registry(url).await?;
    let entry = entries
        .into_iter()
        .find(|e| e.id == skill_id)
        .context("skill not found in registry")?;
    if entry.manifest_url.is_empty() {
        anyhow::bail!("registry entry has no manifest_url");
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let bytes = client
        .get(&entry.manifest_url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    if !entry.checksum.is_empty() {
        let digest = Sha256::digest(&bytes);
        let got = hex::encode(digest);
        if got != entry.checksum.to_ascii_lowercase() {
            anyhow::bail!("checksum mismatch for {}", skill_id);
        }
    }
    std::fs::create_dir_all(skills_dir())?;
    let path = skills_dir().join(format!("{}.toml", skill_id.replace('/', "_")));
    crate::atomic::write_atomic(&path, &bytes)?;
    Ok(entry.id)
}

pub fn set_skill_enabled(id: &str, enabled: bool) -> Result<bool> {
    let path = skills_dir().join(format!("{}.toml", id.replace('/', "_")));
    if !path.exists() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(&path)?;
    let needle = if enabled {
        "enabled = false"
    } else {
        "enabled = true"
    };
    let repl = if enabled {
        "enabled = true"
    } else {
        "enabled = false"
    };
    let next = if text.contains(needle) {
        text.replace(needle, repl)
    } else if text.contains("enabled") {
        text
    } else {
        format!("{}\nenabled = {}\n", text.trim_end(), enabled)
    };
    crate::atomic::write_atomic(&path, next.as_bytes())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_picks_python() {
        let skills = builtin_skills();
        let sel = select_skills(&skills, "write a python script to parse csv", 4, 4000);
        assert!(
            sel.iter().any(|s| s.id == "python.help"),
            "{:?}",
            sel.iter().map(|s| s.id.clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn lens_picks_git() {
        let skills = builtin_skills();
        let sel = select_skills(&skills, "show git status and the diff", 4, 4000);
        assert!(sel.iter().any(|s| s.id == "git.status"));
    }

    #[test]
    fn disabled_never_selected() {
        let mut skills = builtin_skills();
        for s in &mut skills {
            s.enabled = false;
        }
        assert!(select_skills(&skills, "python rust git", 4, 4000).is_empty());
    }
}

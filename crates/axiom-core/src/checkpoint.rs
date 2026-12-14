use crate::config::axiom_home;
use crate::types::new_id;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    pub id: String,
    pub session_id: String,
    pub created_at: String,
    pub files: Vec<CheckpointFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointFile {
    pub relative: String,
    pub existed: bool,
    pub blob: String,
}

pub fn checkpoints_root() -> PathBuf {
    axiom_home().join("checkpoints")
}

fn checkpoint_dir(id: &str) -> PathBuf {
    checkpoints_root().join(sanitize(id))
}

fn sanitize(id: &str) -> String {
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

pub fn create_checkpoint(
    session_id: &str,
    workspace: &Path,
    files: &[PathBuf],
) -> Result<Checkpoint> {
    let id = new_id("ckpt");
    let dir = checkpoint_dir(&id);
    std::fs::create_dir_all(&dir)?;
    let mut records = Vec::new();
    for f in files {
        let rel = f
            .strip_prefix(workspace)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| f.display().to_string());
        if f.exists() {
            let blob = format!("blob{}", records.len());
            let bytes = std::fs::read(f).unwrap_or_default();
            std::fs::write(dir.join(&blob), &bytes)?;
            records.push(CheckpointFile {
                relative: rel,
                existed: true,
                blob,
            });
        } else {
            records.push(CheckpointFile {
                relative: rel,
                existed: false,
                blob: String::new(),
            });
        }
    }
    let cp = Checkpoint {
        id: id.clone(),
        session_id: session_id.into(),
        created_at: crate::types::now_iso(),
        files: records,
    };
    let text = serde_json::to_string_pretty(&cp)?;
    crate::atomic::write_atomic(&dir.join("manifest.json"), text.as_bytes())?;
    Ok(cp)
}

pub fn restore_checkpoint(id: &str, workspace: &Path) -> Result<usize> {
    let dir = checkpoint_dir(id);
    let text = std::fs::read_to_string(dir.join("manifest.json"))
        .with_context(|| format!("checkpoint {} not found", id))?;
    let cp: Checkpoint = serde_json::from_str(&text)?;
    let mut restored = 0;
    for f in &cp.files {
        let target = workspace.join(&f.relative);
        if f.existed {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let bytes = std::fs::read(dir.join(&f.blob))?;
            crate::atomic::write_atomic(&target, &bytes)?;
        } else if target.exists() {
            std::fs::remove_file(&target)?;
        }
        restored += 1;
    }
    Ok(restored)
}

pub fn list_checkpoints() -> Result<Vec<Checkpoint>> {
    let root = checkpoints_root();
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&root)? {
        let entry = entry?;
        let manifest = entry.path().join("manifest.json");
        if manifest.exists() {
            if let Ok(text) = std::fs::read_to_string(&manifest) {
                if let Ok(cp) = serde_json::from_str::<Checkpoint>(&text) {
                    out.push(cp);
                }
            }
        }
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_roundtrip() {
        let base = std::env::temp_dir().join(format!("axiom-ckpt-test-{}", std::process::id()));
        let ws = base.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let file = ws.join("a.txt");
        std::fs::write(&file, "v1").unwrap();
        crate::config::ensure_dirs().ok();
        let session = format!("test-{}", std::process::id());
        let cp = create_checkpoint(&session, &ws, std::slice::from_ref(&file)).unwrap();
        std::fs::write(&file, "v2").unwrap();
        let n = restore_checkpoint(&cp.id, &ws).unwrap();
        assert_eq!(n, 1);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v1");
        let _ = std::fs::remove_dir_all(&base);
    }
}

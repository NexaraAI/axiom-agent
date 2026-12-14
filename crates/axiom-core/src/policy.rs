use crate::config::PolicyConfig;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideEffect {
    Read,
    Write,
    Process,
    Network,
    GitWrite,
    Delete,
    Mcp,
}

impl SideEffect {
    pub fn label(&self) -> &'static str {
        match self {
            SideEffect::Read => "read",
            SideEffect::Write => "write",
            SideEffect::Process => "process",
            SideEffect::Network => "network",
            SideEffect::GitWrite => "git_write",
            SideEffect::Delete => "delete",
            SideEffect::Mcp => "mcp",
        }
    }
}

pub fn decision_for(policy: &PolicyConfig, effect: SideEffect) -> Decision {
    let raw = match effect {
        SideEffect::Read => &policy.filesystem_read,
        SideEffect::Write => &policy.filesystem_write,
        SideEffect::Process => &policy.process,
        SideEffect::Network => &policy.network,
        SideEffect::GitWrite => &policy.git_write,
        SideEffect::Delete => &policy.delete,
        SideEffect::Mcp => &policy.process,
    };
    parse_decision(raw)
}

pub fn parse_decision(raw: &str) -> Decision {
    match raw.to_ascii_lowercase().as_str() {
        "allow" => Decision::Allow,
        "deny" => Decision::Deny,
        _ => Decision::Ask,
    }
}

pub fn is_secret_path(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name == ".env" || name.starts_with(".env.") {
        return true;
    }
    if matches!(
        name.as_str(),
        "credentials.json" | "id_rsa" | "id_ed25519" | ".npmrc" | ".pypirc"
    ) {
        return true;
    }
    for ext in [".pem", ".key", ".p12", ".pfx", ".kdbx"] {
        if name.ends_with(ext) {
            return true;
        }
    }
    let joined = path.to_string_lossy().to_ascii_lowercase();
    for seg in ["/.ssh/", "/.aws/", "/.gnupg/", "\\.ssh\\", "\\.aws\\"] {
        if joined.contains(seg) {
            return true;
        }
    }
    false
}

pub fn containment(workspace: &Path, target: &Path) -> Result<PathBuf, String> {
    let ws = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    let abs = if target.is_absolute() {
        target.to_path_buf()
    } else {
        ws.join(target)
    };
    let normalized = normalize_lexical(&abs);
    if !normalized.starts_with(&ws) {
        return Err(format!(
            "path {} escapes workspace {}",
            normalized.display(),
            ws.display()
        ));
    }
    Ok(crate::config::strip_verbatim_prefix(&normalized))
}

pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct PolicyHit {
    pub effect: SideEffect,
    pub decision: Decision,
    pub reason: String,
}

pub fn evaluate_path(
    policy: &PolicyConfig,
    workspace: &Path,
    target: &Path,
    write: bool,
) -> Result<PathBuf, PolicyHit> {
    let effect = if write {
        SideEffect::Write
    } else {
        SideEffect::Read
    };
    let _decision = decision_for(policy, effect);
    if is_secret_path(target) {
        return Err(PolicyHit {
            effect,
            decision: Decision::Deny,
            reason: format!("secret path blocked: {}", target.display()),
        });
    }
    match containment(workspace, target) {
        Ok(p) => Ok(p),
        Err(e) => Err(PolicyHit {
            effect,
            decision: Decision::Deny,
            reason: e,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_paths_blocked() {
        assert!(is_secret_path(Path::new("x/.env")));
        assert!(is_secret_path(Path::new("certs/server.pem")));
        assert!(!is_secret_path(Path::new("src/main.rs")));
    }

    #[test]
    fn escape_blocked() {
        let ws = Path::new("/tmp/ws");
        assert!(containment(ws, Path::new("../outside.txt")).is_err());
        assert!(containment(ws, Path::new("src/a.rs")).is_ok());
    }

    #[test]
    fn defaults_ask_before_writes() {
        let p = PolicyConfig::default();
        assert_eq!(decision_for(&p, SideEffect::Read), Decision::Allow);
        assert_eq!(decision_for(&p, SideEffect::Write), Decision::Ask);
        assert_eq!(decision_for(&p, SideEffect::Delete), Decision::Deny);
    }
}

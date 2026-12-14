use anyhow::Result;
use std::path::{Path, PathBuf};

pub const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    "out",
    ".venv",
    "venv",
    "__pycache__",
    ".gradle",
    ".dart_tool",
    ".wrangler",
    ".idea",
    ".vscode",
    "vendor",
    ".next",
    ".cache",
];

pub fn load_ignore_patterns(root: &Path) -> Vec<String> {
    let mut pats = Vec::new();
    for name in [".gitignore", ".axiomignore"] {
        let p = root.join(name);
        if let Ok(text) = std::fs::read_to_string(&p) {
            for line in text.lines() {
                let t = line.trim();
                if !t.is_empty() && !t.starts_with('#') {
                    pats.push(t.trim_end_matches('/').to_string());
                }
            }
        }
    }
    pats
}

pub fn is_ignored(rel: &Path, patterns: &[String]) -> bool {
    let s = rel.to_string_lossy().replace('\\', "/");
    for p in patterns {
        let pat = p.trim_start_matches('/');
        if pat.is_empty() {
            continue;
        }
        if let Some(base) = pat.strip_suffix("/**") {
            if s == base || s.starts_with(&format!("{}/", base)) {
                return true;
            }
            continue;
        }
        if let Some(stripped) = pat.strip_suffix("/*") {
            if s.starts_with(&format!("{}/", stripped)) && !s[stripped.len() + 1..].contains('/') {
                return true;
            }
            continue;
        }
        if s == pat || s.starts_with(&format!("{}/", pat)) {
            return true;
        }
        let fname = s.rsplit('/').next().unwrap_or(&s);
        if glob_match(pat, fname) || glob_match(pat, &s) {
            return true;
        }
    }
    false
}

pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_rec(&p, 0, &t, 0)
}

fn glob_rec(p: &[char], mut pi: usize, t: &[char], mut ti: usize) -> bool {
    while pi < p.len() {
        match p[pi] {
            '*' => {
                while pi < p.len() && p[pi] == '*' {
                    pi += 1;
                }
                if pi == p.len() {
                    return true;
                }
                for k in ti..=t.len() {
                    if glob_rec(p, pi, t, k) {
                        return true;
                    }
                }
                return false;
            }
            '?' => {
                if ti >= t.len() {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
            c => {
                if ti >= t.len() || t[ti] != c {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
        }
    }
    ti == t.len()
}

pub fn walk_files(root: &Path, max_files: usize) -> Vec<PathBuf> {
    let patterns = load_ignore_patterns(root);
    let mut out = Vec::new();
    walk_rec(root, root, &patterns, &mut out, max_files);
    out.sort();
    out
}

fn walk_rec(root: &Path, dir: &Path, patterns: &[String], out: &mut Vec<PathBuf>, max: usize) {
    if out.len() >= max {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
    paths.sort();
    for path in paths {
        if out.len() >= max {
            return;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if SKIP_DIRS.contains(&name) {
            continue;
        }
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        if is_ignored(&rel, patterns) {
            continue;
        }
        if path.is_dir() {
            walk_rec(root, &path, patterns, out, max);
        } else {
            out.push(path);
        }
    }
}

pub fn project_tree(root: &Path, max_files: usize) -> String {
    let files = walk_files(root, max_files);
    let mut s = String::new();
    for f in &files {
        if let Ok(rel) = f.strip_prefix(root) {
            s.push_str(&rel.display().to_string());
            s.push('\n');
        }
    }
    if files.len() >= max_files {
        s.push_str("... (truncated)\n");
    }
    s
}

pub fn find_instruction_files(workspace: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let mut dir = Some(workspace);
    for _ in 0..6 {
        let Some(d) = dir else { break };
        for name in ["AXIOM.md", "AGENTS.md", "CLAUDE.md"] {
            let p = d.join(name);
            if p.exists() {
                if let Ok(text) = std::fs::read_to_string(&p) {
                    found.push((p, cap_chars(&text, 6000)));
                }
            }
        }
        dir = d.parent();
    }
    found
}

pub fn cap_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push_str("\n...[truncated]");
    out
}

pub fn git_branch(workspace: &Path) -> Option<String> {
    let out = run_git(workspace, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let t = out.trim();
    if t.is_empty() || t == "HEAD" {
        None
    } else {
        Some(t.to_string())
    }
}

pub fn git_status_short(workspace: &Path) -> Option<String> {
    let out = run_git(workspace, &["status", "--short"])?;
    if out.trim().is_empty() {
        Some("clean".into())
    } else {
        Some(cap_chars(&out, 2000))
    }
}

pub fn run_git(workspace: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(workspace)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        None
    }
}

pub fn detect_test_command(workspace: &Path) -> Option<String> {
    let has = |name: &str| workspace.join(name).exists();
    if has("Cargo.toml") {
        return Some("cargo test".into());
    }
    if has("package.json") {
        if let Ok(text) = std::fs::read_to_string(workspace.join("package.json")) {
            if text.contains("\"test\"") {
                return Some("npm test".into());
            }
        }
        return Some("npm test".into());
    }
    if has("pyproject.toml") || has("pytest.ini") || has("setup.py") {
        return Some("python -m pytest -q".into());
    }
    if has("go.mod") {
        return Some("go test ./...".into());
    }
    if has("pom.xml") {
        return Some("mvn test".into());
    }
    if has("build.gradle") || has("build.gradle.kts") {
        return Some("gradle test".into());
    }
    None
}

pub fn system_context(workspace: &Path) -> String {
    let mut s = String::new();
    s.push_str(
        "You are Axiom, a terminal coding agent. Be concise, accurate and action-oriented.\n",
    );
    s.push_str("Use tools to inspect and change the workspace. Prefer editing existing files over creating new ones. ");
    s.push_str("Read before you edit. Never invent file contents you have not read. ");
    s.push_str(
        "When a tool result is truncated, work with what you have or narrow the request.\n\n",
    );
    s.push_str(&format!("Workspace: {}\n", workspace.display()));
    s.push_str(&format!("Date (UTC): {}\n", crate::types::now_iso()));
    #[cfg(target_os = "windows")]
    s.push_str(
        "Shell: PowerShell on Windows. Commands run through powershell -NoProfile -Command.\n",
    );
    #[cfg(not(target_os = "windows"))]
    s.push_str("Shell: POSIX sh. Commands run through sh -c.\n");
    if let Some(b) = git_branch(workspace) {
        s.push_str(&format!("Git branch: {}\n", b));
    }
    if let Some(st) = git_status_short(workspace) {
        s.push_str(&format!("Git status:\n{}\n", st));
    }
    let instructions = find_instruction_files(workspace);
    for (path, text) in &instructions {
        s.push_str(&format!(
            "\n## Instructions from {}\n{}\n",
            path.display(),
            text
        ));
    }
    s
}

pub fn project_snapshot(workspace: &Path) -> String {
    let mut s = String::new();
    s.push_str(&format!("Workspace {}\n", workspace.display()));
    if let Some(cmd) = detect_test_command(workspace) {
        s.push_str(&format!("Detected test command: {}\n", cmd));
    }
    s.push_str("\nFiles:\n");
    s.push_str(&project_tree(workspace, 300));
    s
}

pub async fn run_test_command(
    workspace: &Path,
    command: &str,
    timeout_secs: u64,
) -> Result<(bool, String)> {
    let (prog, args) = shell_program();
    let full = format!("{} {} 2>&1", command, "");
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs.max(1)),
        tokio::process::Command::new(&prog)
            .args(&args)
            .arg(full.trim())
            .current_dir(workspace)
            .output(),
    )
    .await;
    match out {
        Ok(Ok(o)) => {
            let mut text = String::from_utf8_lossy(&o.stdout).to_string();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            Ok((o.status.success(), cap_chars(&text, 8000)))
        }
        Ok(Err(e)) => Ok((false, format!("failed to run tests: {}", e))),
        Err(_) => Ok((false, "test command timed out".into())),
    }
}

pub fn shell_program() -> (String, Vec<String>) {
    #[cfg(target_os = "windows")]
    {
        (
            "powershell".to_string(),
            vec!["-NoProfile".to_string(), "-Command".to_string()],
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        ("sh".to_string(), vec!["-c".to_string()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_star_matches() {
        assert!(glob_match("*.rs", "main.rs"));
        assert!(glob_match("src/*.rs", "src/main.rs"));
        assert!(!glob_match("*.rs", "main.py"));
    }

    #[test]
    fn ignore_patterns_match() {
        let pats = vec![
            "target".to_string(),
            "*.log".to_string(),
            "dist/**".to_string(),
        ];
        assert!(is_ignored(Path::new("dist/app.js"), &pats));
        assert!(is_ignored(Path::new("a/b.log"), &pats));
        assert!(!is_ignored(Path::new("src/main.rs"), &pats));
    }
}

use std::path::PathBuf;
use std::process::Command;

struct Fixture {
    home: PathBuf,
    ws: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "axiom-cli-smoke-{}-{}-{:x}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let home = base.join("home");
        let ws = base.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("README.md"), "# Demo\nhello smoke world\n").unwrap();
        Fixture { home, ws }
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .args(args)
            .current_dir(&self.ws)
            .env("AXIOM_HOME", &self.home)
            .output()
            .expect("running axiom binary");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    fn onboard_mock(&self) {
        let (ok, _, err) = self.run(&[
            "onboarding",
            "--non-interactive",
            "--provider",
            "mock",
            "--workspace",
            self.ws.to_str().unwrap(),
        ]);
        assert!(ok, "onboarding failed: {}", err);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.home.parent().unwrap_or(&self.home));
    }
}

#[test]
fn onboarding_and_echo_run() {
    let fx = Fixture::new("echo");
    fx.onboard_mock();
    let (ok, stdout, err) = fx.run(&[
        "--provider",
        "mock",
        "run",
        "echo:hello integration",
        "--workspace",
        fx.ws.to_str().unwrap(),
    ]);
    assert!(ok, "run failed: {} {}", stdout, err);
    assert!(stdout.contains("hello integration"), "stdout: {}", stdout);
}

#[test]
fn tool_demo_terminates_with_result() {
    let fx = Fixture::new("tool");
    fx.onboard_mock();
    let (ok, stdout, err) = fx.run(&[
        "--provider",
        "mock",
        "run",
        "please run the tool demo",
        "--yes",
        "--workspace",
        fx.ws.to_str().unwrap(),
    ]);
    assert!(ok, "run failed: {} {}", stdout, err);
    assert!(
        stdout.contains("Tool result received"),
        "stdout: {}",
        stdout
    );
    assert!(stdout.contains("hello smoke world"), "stdout: {}", stdout);
}

#[test]
fn json_and_stream_json_modes() {
    let fx = Fixture::new("json");
    fx.onboard_mock();
    let (ok, stdout, _) = fx.run(&[
        "--provider",
        "mock",
        "run",
        "echo:json-one",
        "--json",
        "--no-proof",
        "--workspace",
        fx.ws.to_str().unwrap(),
    ]);
    assert!(ok);
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json output parses");
    assert_eq!(v["response"], "json-one");
    assert_eq!(v["provider"], "mock");

    let (ok, stdout, _) = fx.run(&[
        "--provider",
        "mock",
        "run",
        "echo:json-two",
        "--stream-json",
        "--no-proof",
        "--workspace",
        fx.ws.to_str().unwrap(),
    ]);
    assert!(ok);
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(lines.len() >= 2, "stream-json lines: {:?}", lines);
    let last: serde_json::Value =
        serde_json::from_str(lines[lines.len() - 1]).expect("last stream line parses");
    assert_eq!(last["type"], "result");
}

#[test]
fn sessions_doctor_and_config_roundtrip() {
    let fx = Fixture::new("misc");
    fx.onboard_mock();
    let (ok, stdout, _) = fx.run(&[
        "--provider",
        "mock",
        "run",
        "echo:session-check",
        "--no-proof",
        "--workspace",
        fx.ws.to_str().unwrap(),
    ]);
    assert!(ok, "{}", stdout);

    let (ok, stdout, _) = fx.run(&["sessions", "list"]);
    assert!(ok);
    assert!(stdout.contains("session-"), "sessions: {}", stdout);

    let (ok, stdout, _) = fx.run(&["doctor", "--json"]);
    assert!(ok);
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("doctor json parses");
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert!(v["checks"].as_array().is_some());

    let (ok, stdout, _) = fx.run(&["config", "set", "ui.theme", "ash"]);
    assert!(ok, "{}", stdout);
    let (ok, stdout, _) = fx.run(&["config", "get", "ui.theme"]);
    assert!(ok);
    assert_eq!(stdout.trim(), "ash");
}

#[test]
fn legacy_v1_config_migrates_with_backup() {
    let fx = Fixture::new("legacy");
    std::fs::create_dir_all(&fx.home).unwrap();
    std::fs::write(
        fx.home.join("config.toml"),
        "config_version = 3\n\n[llm]\nactive_provider = \"nvidia\"\nactive_model = \"meta/llama-3.3-70b-instruct\"\n\n[providers.nvidia]\ntype = \"openai_compatible\"\nbase_url = \"https://integrate.api.nvidia.com/v1\"\napi_key_env = \"NVIDIA_API_KEY\"\n\n[ui]\ntheme = \"blood_red\"\n",
    )
    .unwrap();
    let (ok, stdout, err) = fx.run(&[
        "--provider",
        "mock",
        "run",
        "echo:migrated-ok",
        "--no-proof",
        "--workspace",
        fx.ws.to_str().unwrap(),
    ]);
    assert!(ok, "run with legacy config failed: {} {}", stdout, err);
    assert!(stdout.contains("migrated-ok"), "stdout: {}", stdout);
    let backup_exists = std::fs::read_dir(&fx.home)
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.file_name().to_string_lossy().contains("v1-backup"))
        })
        .unwrap_or(false);
    assert!(
        backup_exists,
        "expected a v1 backup file in {}",
        fx.home.display()
    );
    let migrated = std::fs::read_to_string(fx.home.join("config.toml")).unwrap();
    assert!(
        migrated.contains("kind"),
        "migrated config lacks kind:\n{}",
        migrated
    );
    assert!(
        migrated.contains("ember"),
        "migrated config lacks mapped theme:\n{}",
        migrated
    );
}

#[test]
fn cwd_wins_over_stale_config_workspace() {
    let fx = Fixture::new("cwdws");
    let bogus = fx.home.join("missing-workspace-dir");
    let (ok, _, err) = fx.run(&[
        "onboarding",
        "--non-interactive",
        "--provider",
        "mock",
        "--workspace",
        bogus.to_str().unwrap(),
    ]);
    assert!(ok, "onboarding failed: {}", err);
    let (ok, stdout, err) = fx.run(&[
        "--provider",
        "mock",
        "run",
        "please run the tool demo",
        "--yes",
    ]);
    assert!(ok, "run failed: {} {}", stdout, err);
    assert!(
        stdout.contains("hello smoke world"),
        "expected README read from cwd workspace, got: {}",
        stdout
    );
    assert!(
        !stdout.contains(r"\\?\"),
        "verbatim prefix leaked into output: {}",
        stdout
    );
}

#[test]
fn corrupt_config_falls_back_instead_of_bricking() {
    let fx = Fixture::new("corrupt");
    std::fs::create_dir_all(&fx.home).unwrap();
    std::fs::write(fx.home.join("config.toml"), "this is [not valid toml\n").unwrap();
    let (ok, stdout, err) = fx.run(&[
        "--provider",
        "mock",
        "run",
        "echo:still-alive",
        "--no-proof",
        "--workspace",
        fx.ws.to_str().unwrap(),
    ]);
    assert!(ok, "run with corrupt config failed: {} {}", stdout, err);
    assert!(stdout.contains("still-alive"), "stdout: {}", stdout);
    let backup_exists = std::fs::read_dir(&fx.home)
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.file_name().to_string_lossy().contains("broken-"))
        })
        .unwrap_or(false);
    assert!(
        backup_exists,
        "expected a broken-config backup in {}",
        fx.home.display()
    );
}

#[test]
fn missing_key_gives_guidance() {
    let fx = Fixture::new("keyless");
    fx.onboard_mock();
    let (ok, _, err) = fx.run(&["provider", "add", "nvidia"]);
    assert!(ok, "provider add failed: {}", err);
    let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .args([
            "--provider",
            "nvidia",
            "run",
            "echo:hi",
            "--workspace",
            fx.ws.to_str().unwrap(),
        ])
        .current_dir(&fx.ws)
        .env("AXIOM_HOME", &fx.home)
        .env_remove("NVIDIA_API_KEY")
        .env_remove("AXIOM_NVIDIA_API_KEY")
        .output()
        .expect("running axiom binary");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !out.status.success(),
        "expected failure without a key: {}",
        combined
    );
    assert!(
        combined.contains("NVIDIA_API_KEY"),
        "expected env var guidance: {}",
        combined
    );
    assert!(
        combined.contains("auth login"),
        "expected auth login guidance: {}",
        combined
    );
}

#[test]
fn code_scan_lists_files() {
    let fx = Fixture::new("scan");
    let (ok, stdout, err) = fx.run(&["code", "--scan", "--workspace", fx.ws.to_str().unwrap()]);
    assert!(ok, "{}", err);
    assert!(stdout.contains("README.md"), "scan: {}", stdout);
}

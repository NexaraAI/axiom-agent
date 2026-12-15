use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

pub const SLUG: &str = "axiom-agent";
pub const API_BASE: &str = "https://demonz.org/api";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateState {
    #[serde(default)]
    pub last_checked: String,
    #[serde(default)]
    pub last_seen_version: String,
    #[serde(default)]
    pub backup_path: String,
}

pub fn state_path() -> PathBuf {
    crate::config::axiom_home()
        .join("updates")
        .join("state.json")
}

pub fn load_state() -> UpdateState {
    let p = state_path();
    if !p.exists() {
        return UpdateState::default();
    }
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_state(s: &UpdateState) -> Result<()> {
    let text = serde_json::to_string_pretty(s)?;
    crate::atomic::write_atomic(&state_path(), text.as_bytes())?;
    Ok(())
}

pub fn platform_label() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

pub fn arch_label() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    }
}

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub latest_version: String,
    pub download_url: String,
    pub file_name: String,
    pub checksum: String,
    pub file_size: Option<u64>,
    pub notes: String,
    pub update_available: bool,
}

pub fn demonz_download_url() -> String {
    format!(
        "{}/projects/download/{}?platform={}&arch={}",
        API_BASE,
        SLUG,
        platform_label(),
        arch_label()
    )
}

pub fn valid_payload_name(url: &str, file_name: &str) -> bool {
    let good = |candidate: &str| {
        let base = candidate
            .split('?')
            .next()
            .unwrap_or(candidate)
            .rsplit('/')
            .next()
            .unwrap_or(candidate);
        base == expected_binary_name() || base == "axiom-update.exe"
    };
    good(file_name) || good(url)
}

pub fn is_archive_payload(url: &str, file_name: &str) -> bool {
    let check = |candidate: &str| {
        let base = candidate
            .split('?')
            .next()
            .unwrap_or(candidate)
            .rsplit('/')
            .next()
            .unwrap_or(candidate);
        base.ends_with(".tar.gz")
            || base.ends_with(".zip")
            || base.ends_with(".dmg")
            || base.contains("-Setup-")
    };
    check(file_name) || check(url)
}

pub fn parse_sums(sums: &str, asset: &str) -> Option<String> {
    for line in sums.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next().unwrap_or("").trim_start_matches('*');
        if name == asset || name.ends_with(&format!("/{}", asset)) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn is_newer(current: &str, latest: &str) -> bool {
    let strip = |s: &str| {
        s.trim()
            .trim_start_matches('v')
            .split('+')
            .next()
            .unwrap_or(s)
            .to_string()
    };
    match (
        semver::Version::parse(&strip(current)),
        semver::Version::parse(&strip(latest)),
    ) {
        (Ok(c), Ok(l)) => l > c,
        _ => strip(current) != strip(latest),
    }
}

pub fn parse_update_payload(v: &Value, current: &str) -> UpdateInfo {
    let pick = |keys: &[&str]| -> String {
        for k in keys {
            if let Some(s) = v.pointer(&format!("/{}", k)).and_then(|x| x.as_str()) {
                return s.to_string();
            }
            if let Some(s) = v
                .pointer(&format!("/download/{}", k))
                .and_then(|x| x.as_str())
            {
                return s.to_string();
            }
            if let Some(s) = v
                .pointer(&format!("/latest/{}", k))
                .and_then(|x| x.as_str())
            {
                return s.to_string();
            }
        }
        String::new()
    };
    let latest = {
        let s = pick(&["latest_version", "version", "tag_name"]);
        if s.is_empty() {
            current.to_string()
        } else {
            s
        }
    };
    let mut url = pick(&["direct_url", "download_url", "url", "browser_download_url"]);
    let file_name = pick(&["file_name", "filename"]);
    if url.is_empty() && !file_name.is_empty() {
        url = demonz_download_url();
    }
    let checksum = pick(&["checksum", "sha256", "sha256sum"]);
    let file_size = v
        .pointer("/download/file_size")
        .and_then(|x| x.as_u64())
        .or_else(|| v.get("file_size").and_then(|x| x.as_u64()));
    let notes = pick(&["notes", "changelog", "release_notes"]);
    let has_update_flag = v.get("has_update").and_then(|x| x.as_bool());
    let available = is_newer(current, &latest) && has_update_flag != Some(false) && !url.is_empty();
    UpdateInfo {
        latest_version: latest,
        download_url: url,
        file_name,
        checksum,
        file_size,
        notes,
        update_available: available,
    }
}

pub async fn check_for_update(current: &str, channel: &str) -> Result<UpdateInfo> {
    let url = format!(
        "{}/projects/{}/updates?current_version={}&platform={}&arch={}&channel={}",
        API_BASE,
        SLUG,
        current,
        platform_label(),
        arch_label(),
        channel
    );
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let resp = client
        .get(&url)
        .send()
        .await
        .context("checking for updates")?;
    if !resp.status().is_success() {
        anyhow::bail!("update endpoint returned {}", resp.status());
    }
    let v: Value = resp.json().await.context("parsing update response")?;
    let info = parse_update_payload(&v, current);
    let mut state = load_state();
    state.last_checked = crate::types::now_iso();
    state.last_seen_version = info.latest_version.clone();
    save_state(&state).ok();
    Ok(info)
}

pub async fn download_and_install(info: &UpdateInfo) -> Result<String> {
    if info.download_url.is_empty() {
        anyhow::bail!("no download URL in update info");
    }
    if !info.download_url.starts_with("https://") {
        anyhow::bail!("download URL must use HTTPS");
    }
    if is_archive_payload(&info.download_url, &info.file_name) {
        anyhow::bail!(
            "this update payload ({}) is an installer archive, not a raw binary; install it manually from the release page instead of auto-updating",
            if info.file_name.is_empty() {
                info.download_url.as_str()
            } else {
                info.file_name.as_str()
            }
        );
    }
    if !valid_payload_name(&info.download_url, &info.file_name) {
        anyhow::bail!(
            "download does not point at the expected {} asset",
            expected_binary_name()
        );
    }
    let exe = std::env::current_exe().context("locating current executable")?;
    if exe.to_string_lossy().contains("target")
        && exe.extension().map(|e| e == "d").unwrap_or(false)
    {
        anyhow::bail!("cannot self-update a cargo build output");
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()?;
    let resp = client
        .get(&info.download_url)
        .send()
        .await?
        .error_for_status()?;
    use futures_util::StreamExt as _;
    let mut stream = resp.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        bytes.extend_from_slice(&chunk?);
    }
    if let Some(sz) = info.file_size {
        if sz > 0 && bytes.len() as u64 != sz {
            anyhow::bail!(
                "download size mismatch: expected {} got {}",
                sz,
                bytes.len()
            );
        }
    }
    let expected_checksum = resolve_checksum(&client, info).await?;
    let digest = Sha256::digest(&bytes);
    let got = hex::encode(digest);
    if got
        != expected_checksum
            .trim()
            .trim_start_matches("sha256:")
            .to_ascii_lowercase()
    {
        anyhow::bail!("checksum mismatch; refusing to install");
    }
    let staged = install_staged(&exe, &bytes, info)?;
    Ok(staged)
}

async fn resolve_checksum(client: &reqwest::Client, info: &UpdateInfo) -> Result<String> {
    if !info.checksum.trim().is_empty() {
        return Ok(info.checksum.clone());
    }
    let asset = if info.file_name.is_empty() {
        expected_binary_name()
    } else {
        info.file_name
            .rsplit('/')
            .next()
            .unwrap_or(&info.file_name)
            .to_string()
    };
    let sums_url = format!(
        "https://github.com/NexaraAI/axiom-agent/releases/download/v{}/SHA256SUMS",
        info.latest_version.trim_start_matches('v')
    );
    match client.get(&sums_url).send().await {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(text) = resp.text().await {
                if let Some(hash) = parse_sums(&text, &asset) {
                    return Ok(hash);
                }
            }
            anyhow::bail!(
                "no checksum available for {} in the release SHA256SUMS; refusing to install",
                asset
            )
        }
        _ => anyhow::bail!(
            "no checksum provided by the update server and SHA256SUMS could not be fetched; refusing to install"
        ),
    }
}

fn install_staged(exe: &std::path::Path, bytes: &[u8], info: &UpdateInfo) -> Result<String> {
    let backup = exe.with_extension("bak");
    let tmp = exe.with_extension("new");
    std::fs::write(&tmp, bytes).map_err(|e| {
        let hint = if info.download_url.is_empty() {
            String::new()
        } else {
            format!(
                " (packaged install? download manually: {})",
                info.download_url
            )
        };
        anyhow::anyhow!(
            "writing staged binary next to {} failed: {}{}",
            exe.display(),
            e,
            hint
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    if backup.exists() {
        std::fs::remove_file(&backup).ok();
    }
    std::fs::rename(exe, &backup).context("backing up current binary")?;
    if let Err(e) = std::fs::rename(&tmp, exe) {
        let _ = std::fs::rename(&backup, exe);
        return Err(e).context("installing new binary");
    }
    let mut state = load_state();
    state.backup_path = backup.display().to_string();
    save_state(&state).ok();
    Ok(format!(
        "installed new binary (backup: {})",
        backup.display()
    ))
}

pub fn rollback() -> Result<String> {
    let state = load_state();
    if state.backup_path.is_empty() {
        anyhow::bail!("no backup available for rollback");
    }
    let backup = PathBuf::from(&state.backup_path);
    if !backup.exists() {
        anyhow::bail!("backup not found: {}", backup.display());
    }
    let exe = std::env::current_exe()?;
    let tmp = exe.with_extension("old");
    std::fs::rename(&exe, &tmp).ok();
    std::fs::rename(&backup, &exe).context("restoring backup binary")?;
    Ok("rolled back to previous binary".into())
}

pub fn expected_binary_name() -> String {
    #[cfg(target_os = "windows")]
    {
        format!("axiom-{}-{}.exe", platform_label(), arch_label())
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("axiom-{}-{}", platform_label(), arch_label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_detection() {
        assert!(is_newer("1.0.0", "1.1.0"));
        assert!(is_newer("v1.0.0", "2.0.0"));
        assert!(!is_newer("2.0.0", "2.0.0"));
        assert!(!is_newer("2.0.0", "1.9.9"));
    }

    #[test]
    fn payload_parse_flexible() {
        let v = serde_json::json!({"latest_version": "2.1.0", "download": {"url": "https://example.com/axiom-windows-x86_64.exe", "checksum": "abc", "file_size": 42}});
        let info = parse_update_payload(&v, "2.0.0");
        assert!(info.update_available);
        assert_eq!(info.checksum, "abc");
        assert_eq!(info.file_size, Some(42));
    }

    #[test]
    fn demonz_payload_with_only_file_name_is_usable() {
        let v = serde_json::json!({
            "has_update": true,
            "latest_version": "2.1.0",
            "download": {"file_name": "axiom-update.exe", "checksum": "abc123", "file_size": 42, "hash_algorithm": "SHA-256"}
        });
        let info = parse_update_payload(&v, "2.0.0");
        assert!(info.update_available);
        assert_eq!(info.file_name, "axiom-update.exe");
        assert!(!info.download_url.is_empty());
        assert!(info.download_url.contains("/projects/download/axiom-agent"));
    }

    #[test]
    fn demonz_live_payload_shape() {
        let v = serde_json::json!({
            "latest_version": "2.0.0",
            "has_update": true,
            "download": {
                "url": "https://demonz.org/api/projects/download/axiom-agent?platform=windows&arch=x64",
                "direct_url": "https://github.com/NexaraAI/axiom-agent/releases/download/v2.0.0/axiom-update.exe",
                "file_name": "axiom-update.exe",
                "file_size": null,
                "checksum": null,
                "sha256": null,
                "hash_algorithm": null
            }
        });
        let info = parse_update_payload(&v, "1.0.29");
        assert!(info.update_available);
        assert_eq!(
            info.download_url,
            "https://github.com/NexaraAI/axiom-agent/releases/download/v2.0.0/axiom-update.exe"
        );
        assert!(valid_payload_name(&info.download_url, &info.file_name));
    }

    #[test]
    fn has_update_false_blocks() {
        let v = serde_json::json!({"has_update": false, "latest_version": "9.9.9", "download": {"url": "https://example.com/axiom-update.exe"}});
        assert!(!parse_update_payload(&v, "2.0.0").update_available);
    }

    #[test]
    fn payload_name_validation() {
        assert!(valid_payload_name(
            "https://cdn.example.com/axiom-update.exe",
            ""
        ));
        assert!(valid_payload_name("", "axiom-update.exe"));
        assert!(valid_payload_name(&expected_binary_name(), ""));
        assert!(valid_payload_name(
            "https://demonz.org/api/projects/download/axiom-agent?platform=windows",
            &expected_binary_name()
        ));
        assert!(!valid_payload_name("https://example.com/evil.exe", ""));
        assert!(!valid_payload_name("", "random.zip.exe"));
        assert!(!valid_payload_name(
            "https://example.com/axiom-linux-x86_64.tar.gz",
            ""
        ));
        assert!(!valid_payload_name(
            "https://example.com/Axiom-Setup-2.0.0-x86_64.exe",
            ""
        ));
        assert!(is_archive_payload(
            "https://example.com/axiom-linux-x86_64.tar.gz",
            ""
        ));
        assert!(is_archive_payload("", "Axiom-Setup-2.0.0-x86_64.exe"));
        assert!(!is_archive_payload(
            "https://example.com/axiom-update.exe",
            ""
        ));
    }

    #[test]
    fn parse_sums_finds_asset() {
        let sums = "abc123  axiom-linux-x86_64\ndef456  axiom-windows-x86_64.exe\n";
        assert_eq!(
            parse_sums(sums, "axiom-windows-x86_64.exe").as_deref(),
            Some("def456")
        );
        assert_eq!(parse_sums(sums, "axiom-mac-arm64"), None);
    }

    #[test]
    fn platform_labels() {
        assert!(matches!(platform_label(), "windows" | "mac" | "linux"));
        assert!(matches!(arch_label(), "x86_64" | "arm64"));
    }
}

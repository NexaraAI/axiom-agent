use crate::config::{ProviderKind, ProviderProfile};
use anyhow::Result;

pub fn key_required(profile: &ProviderProfile) -> bool {
    match profile.kind {
        ProviderKind::Mock | ProviderKind::Ollama => false,
        ProviderKind::Anthropic | ProviderKind::Gemini => true,
        ProviderKind::OpenAiCompat => {
            let lower = profile.base_url.to_ascii_lowercase();
            !(lower.contains("localhost") || lower.contains("127.0.0.1") || lower.contains("[::1]"))
        }
    }
}

pub fn ensure_key(
    provider_id: &str,
    profile: &ProviderProfile,
    key: &Option<String>,
) -> Result<()> {
    if key_required(profile) && key.as_ref().map(|k| k.trim().is_empty()).unwrap_or(true) {
        let env_name = profile.api_key_env.clone().unwrap_or_else(|| {
            format!(
                "AXIOM_{}_API_KEY",
                provider_id.to_ascii_uppercase().replace('-', "_")
            )
        });
        anyhow::bail!(
            "no API key found for provider '{}'. Set ${} in your environment or store one with `axiom auth login {}` (saved in your OS keychain), then retry. See `axiom auth status` for where keys are loaded from.",
            provider_id,
            env_name,
            provider_id
        );
    }
    Ok(())
}

pub fn resolve_key(provider_id: &str, profile: &ProviderProfile) -> Option<String> {
    if let Some(env_name) = &profile.api_key_env {
        if let Ok(v) = std::env::var(env_name) {
            if !v.trim().is_empty() {
                return Some(v);
            }
        }
    }
    let conventional = format!(
        "AXIOM_{}_API_KEY",
        provider_id.to_ascii_uppercase().replace('-', "_")
    );
    if let Ok(v) = std::env::var(&conventional) {
        if !v.trim().is_empty() {
            return Some(v);
        }
    }
    keyring_get(provider_id)
}

pub fn store_key(provider_id: &str, secret: &str) -> bool {
    keyring_set(provider_id, secret)
}

pub fn delete_key(provider_id: &str) {
    let _ = keyring_delete(provider_id);
}

pub fn has_key(provider_id: &str, profile: &ProviderProfile) -> bool {
    resolve_key(provider_id, profile).is_some()
}

pub fn key_source(provider_id: &str, profile: &ProviderProfile) -> String {
    if let Some(env_name) = &profile.api_key_env {
        if std::env::var(env_name)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
        {
            return format!("env {}", env_name);
        }
    }
    let conventional = format!(
        "AXIOM_{}_API_KEY",
        provider_id.to_ascii_uppercase().replace('-', "_")
    );
    if std::env::var(&conventional)
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        return format!("env {}", conventional);
    }
    if keyring_get(provider_id).is_some() {
        return "keychain".into();
    }
    if matches!(profile.kind, ProviderKind::Mock | ProviderKind::Ollama)
        || profile.api_key_env.is_none()
    {
        return "none needed".into();
    }
    "missing".into()
}

fn keyring_get(provider_id: &str) -> Option<String> {
    let entry = keyring::Entry::new("axiom-agent", provider_id).ok()?;
    entry.get_password().ok()
}

fn keyring_set(provider_id: &str, secret: &str) -> bool {
    match keyring::Entry::new("axiom-agent", provider_id) {
        Ok(entry) => entry.set_password(secret).is_ok(),
        Err(_) => false,
    }
}

fn keyring_delete(provider_id: &str) -> Result<(), Box<dyn std::error::Error>> {
    let entry = keyring::Entry::new("axiom-agent", provider_id)?;
    entry.delete_credential()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::presets;

    #[test]
    fn mock_needs_no_key() {
        let p = presets().into_iter().find(|x| x.id == "mock").unwrap();
        let profile = crate::config::profile_from_preset(&p);
        assert_eq!(key_source("mock", &profile), "none needed");
    }

    #[test]
    fn key_required_matrix() {
        let by_id = |id: &str| {
            let p = presets().into_iter().find(|x| x.id == id).unwrap();
            crate::config::profile_from_preset(&p)
        };
        assert!(!key_required(&by_id("mock")));
        assert!(!key_required(&by_id("ollama")));
        assert!(!key_required(&by_id("lmstudio")));
        assert!(key_required(&by_id("anthropic")));
        assert!(key_required(&by_id("gemini")));
        assert!(key_required(&by_id("nvidia")));
        assert!(key_required(&by_id("openrouter")));
    }

    #[test]
    fn ensure_key_names_env_and_login() {
        let p = presets().into_iter().find(|x| x.id == "nvidia").unwrap();
        let profile = crate::config::profile_from_preset(&p);
        let err = ensure_key("nvidia", &profile, &None).unwrap_err();
        let msg = format!("{:#}", err);
        assert!(msg.contains("NVIDIA_API_KEY"), "{}", msg);
        assert!(msg.contains("axiom auth login nvidia"), "{}", msg);
    }

    #[test]
    fn env_key_wins() {
        let p = presets().into_iter().find(|x| x.id == "openai").unwrap();
        let profile = crate::config::profile_from_preset(&p);
        std::env::set_var("OPENAI_API_KEY", "sk-test-value");
        assert_eq!(
            resolve_key("openai", &profile).as_deref(),
            Some("sk-test-value")
        );
        std::env::remove_var("OPENAI_API_KEY");
    }
}

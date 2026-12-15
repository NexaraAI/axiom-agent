pub mod anthropic;
pub mod gemini;
pub mod mock;
pub mod ollama;
pub mod openai;

use crate::config::{ProviderKind, ProviderProfile};
use crate::types::{Message, StreamEvent};
use anyhow::Result;
use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde_json::Value;

pub type EventStream = BoxStream<'static, Result<StreamEvent>>;

#[async_trait]
pub trait Provider: Send + Sync {
    async fn stream_chat(&self, messages: &[Message], tools: &[Value]) -> Result<EventStream>;
    fn model(&self) -> &str;
    fn provider_id(&self) -> &str;
}

pub fn user_agent() -> reqwest::header::HeaderMap {
    let mut h = reqwest::header::HeaderMap::new();
    h.insert(
        reqwest::header::USER_AGENT,
        reqwest::header::HeaderValue::from_static(concat!(
            "axiom-agent/",
            env!("CARGO_PKG_VERSION")
        )),
    );
    h
}

pub fn trim_base(base: &str) -> String {
    base.trim_end_matches('/').to_string()
}

pub fn auth_hint(provider_id: &str, key_env: &Option<String>, status: u16) -> String {
    if status == 401 || status == 403 {
        let env_name = key_env.clone().unwrap_or_else(|| {
            format!(
                "AXIOM_{}_API_KEY",
                provider_id.to_ascii_uppercase().replace('-', "_")
            )
        });
        format!(
            " (this looks like a key problem: check ${} or run `axiom auth login {}`)",
            env_name, provider_id
        )
    } else {
        String::new()
    }
}

pub fn create_provider(
    id: &str,
    profile: &ProviderProfile,
    api_key: Option<String>,
) -> Result<Box<dyn Provider>> {
    crate::creds::ensure_key(id, profile, &api_key)?;
    match profile.kind {
        ProviderKind::OpenAiCompat => Ok(Box::new(openai::OpenAiCompat::new(id, profile, api_key))),
        ProviderKind::Anthropic => Ok(Box::new(anthropic::Anthropic::new(id, profile, api_key))),
        ProviderKind::Gemini => Ok(Box::new(gemini::Gemini::new(id, profile, api_key))),
        ProviderKind::Ollama => Ok(Box::new(ollama::Ollama::new(id, profile, api_key))),
        ProviderKind::Mock => Ok(Box::new(mock::Mock::new(id, profile))),
    }
}

#[derive(Debug, Clone)]
pub struct ModelInfo {
    pub id: String,
    pub owned_by: String,
}

pub async fn fetch_models(
    id: &str,
    profile: &ProviderProfile,
    api_key: Option<String>,
) -> Result<Vec<ModelInfo>> {
    crate::creds::ensure_key(id, profile, &api_key)?;
    match profile.kind {
        ProviderKind::Mock => Ok(vec![
            ModelInfo {
                id: "mock-1".into(),
                owned_by: "axiom".into(),
            },
            ModelInfo {
                id: "mock-fast".into(),
                owned_by: "axiom".into(),
            },
        ]),
        ProviderKind::Ollama => ollama::list_models(profile).await,
        ProviderKind::Anthropic => anthropic::list_models(profile, api_key).await,
        ProviderKind::Gemini => gemini::list_models(profile, api_key).await,
        ProviderKind::OpenAiCompat => openai::list_models(id, profile, api_key).await,
    }
}

pub fn producer_stream<F, Fut>(make: F) -> EventStream
where
    F: FnOnce(tokio::sync::mpsc::Sender<Result<StreamEvent>>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<StreamEvent>>(256);
    tokio::spawn(async move {
        make(tx).await;
    });
    Box::pin(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }))
}

pub fn http_client(timeout_secs: u64) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

pub fn apply_headers(
    req: reqwest::RequestBuilder,
    profile: &ProviderProfile,
    api_key: &Option<String>,
) -> reqwest::RequestBuilder {
    let mut req = req.headers(user_agent());
    for (k, v) in &profile.headers {
        let resolved = match v.strip_prefix('$') {
            Some(env_name) => std::env::var(env_name).unwrap_or_default(),
            None => v.clone(),
        };
        req = req.header(k.as_str(), resolved);
    }
    let _ = api_key;
    req
}

pub async fn retryable_error(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

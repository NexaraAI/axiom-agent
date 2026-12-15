use super::{http_client, trim_base, EventStream, ModelInfo, Provider};
use crate::config::ProviderProfile;
use crate::types::{Message, Role, StreamEvent, Usage};
use anyhow::{Context, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};

pub struct Gemini {
    id: String,
    base_url: String,
    model: String,
    api_key: Option<String>,
    key_env: Option<String>,
}

impl Gemini {
    pub fn new(id: &str, profile: &ProviderProfile, api_key: Option<String>) -> Self {
        Self {
            id: id.into(),
            base_url: trim_base(&profile.base_url),
            model: profile.model.clone(),
            api_key,
            key_env: profile.api_key_env.clone(),
        }
    }
}

#[async_trait]
impl Provider for Gemini {
    fn model(&self) -> &str {
        &self.model
    }
    fn provider_id(&self) -> &str {
        &self.id
    }
    async fn stream_chat(&self, messages: &[Message], tools: &[Value]) -> Result<EventStream> {
        let (system, contents) = to_wire(messages);
        let mut body = json!({
            "contents": contents,
            "generationConfig": {"maxOutputTokens": 8192},
        });
        if !system.is_empty() {
            body["systemInstruction"] = json!({"parts": [{"text": system}]});
        }
        if !tools.is_empty() {
            body["tools"] = json!([{
                "functionDeclarations": tools.iter().map(|t| json!({
                    "name": t.get("name").cloned().unwrap_or_default(),
                    "description": t.get("description").cloned().unwrap_or_default(),
                    "parameters": strip_schema(t.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}}))),
                })).collect::<Vec<_>>()
            }]);
        }
        let url = format!(
            "{}/models/{}:streamGenerateContent?alt=sse",
            self.base_url, self.model
        );
        let client = http_client(300)?;
        let mut last_err = String::new();
        for attempt in 0..3 {
            let mut req = client.post(&url).json(&body);
            if let Some(key) = &self.api_key {
                req = req.header("x-goog-api-key", key);
            }
            match req.send().await {
                Ok(resp) if resp.status().is_success() => return Ok(parse_sse(resp)),
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    last_err = format!(
                        "gemini returned {}: {}{}",
                        status,
                        crate::context::cap_chars(&text, 600),
                        super::auth_hint(&self.id, &self.key_env, status.as_u16())
                    );
                    if !(status == reqwest::StatusCode::TOO_MANY_REQUESTS
                        || status.is_server_error())
                        || attempt == 2
                    {
                        anyhow::bail!("{}", last_err);
                    }
                }
                Err(e) => {
                    last_err = format!("request failed: {}", e);
                    if attempt == 2 {
                        return Err(anyhow::anyhow!("{}", last_err));
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(400 * (attempt as u64 + 1))).await;
        }
        anyhow::bail!("{}", last_err)
    }
}

fn strip_schema(v: Value) -> Value {
    match v {
        Value::Object(mut m) => {
            m.remove("$schema");
            Value::Object(
                m.into_iter()
                    .map(|(k, val)| (k, strip_schema(val)))
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.into_iter().map(strip_schema).collect()),
        other => other,
    }
}

fn to_wire(messages: &[Message]) -> (String, Vec<Value>) {
    let mut system = Vec::new();
    let mut contents = Vec::new();
    for m in messages {
        match m.role {
            Role::System => system.push(m.content.clone()),
            Role::User => contents.push(json!({"role": "user", "parts": [{"text": m.content}]})),
            Role::Assistant => {
                let mut parts: Vec<Value> = Vec::new();
                if !m.content.is_empty() {
                    parts.push(json!({"text": m.content}));
                }
                for tc in &m.tool_calls {
                    parts.push(json!({"functionCall": {"name": tc.name, "args": tc.arguments}}));
                }
                if parts.is_empty() {
                    parts.push(json!({"text": ""}));
                }
                contents.push(json!({"role": "model", "parts": parts}));
            }
            Role::Tool => {
                contents.push(json!({"role": "user", "parts": [{"functionResponse": {"name": m.name.clone().unwrap_or_default(), "response": {"result": m.content}}}]}));
            }
        }
    }
    (system.join("\n\n"), contents)
}

fn parse_sse(resp: reqwest::Response) -> EventStream {
    super::producer_stream(move |tx| async move {
        let mut stream = resp.bytes_stream();
        let mut buffer = String::new();
        let mut call_counter = 0usize;
        while let Some(chunk) = stream.next().await {
            let bytes = match chunk {
                Ok(b) => b,
                Err(e) => {
                    let _ = tx.send(Err(anyhow::anyhow!("stream error: {}", e))).await;
                    return;
                }
            };
            buffer.push_str(&String::from_utf8_lossy(&bytes));
            while let Some(idx) = buffer.find('\n') {
                let line: String = buffer.drain(..=idx).collect();
                let line = line.trim();
                if let Some(data) = line.strip_prefix("data:") {
                    let data = data.trim();
                    if let Ok(v) = serde_json::from_str::<Value>(data) {
                        for ev in events_from_chunk(&v, &mut call_counter) {
                            if tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        }
        let _ = tx
            .send(Ok(StreamEvent::Finished {
                usage: Usage::default(),
                stop_reason: "stop".into(),
            }))
            .await;
    })
}

fn events_from_chunk(v: &Value, call_counter: &mut usize) -> Vec<Result<StreamEvent>> {
    let mut out = Vec::new();
    if let Some(parts) = v
        .pointer("/candidates/0/content/parts")
        .and_then(|p| p.as_array())
    {
        for part in parts {
            if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                if !text.is_empty() {
                    out.push(Ok(StreamEvent::TextDelta(text.to_string())));
                }
            }
            if let Some(fc) = part.get("functionCall") {
                let idx = *call_counter;
                *call_counter += 1;
                out.push(Ok(StreamEvent::ToolCallDelta {
                    index: idx,
                    id: Some(format!("gemini-call-{}", idx)),
                    name: fc
                        .get("name")
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_string()),
                    arguments_delta: fc
                        .get("args")
                        .map(|a| a.to_string())
                        .unwrap_or_else(|| "{}".into()),
                }));
            }
        }
    }
    if let Some(u) = v.get("usageMetadata") {
        let usage = Usage {
            input_tokens: u
                .get("promptTokenCount")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            output_tokens: u
                .get("candidatesTokenCount")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            cached_input_tokens: u
                .get("cachedContentTokenCount")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
        };
        if usage.total() > 0 {
            out.push(Ok(StreamEvent::Finished {
                usage,
                stop_reason: "stop".into(),
            }));
        }
    }
    out
}

pub async fn list_models(
    profile: &ProviderProfile,
    api_key: Option<String>,
) -> Result<Vec<ModelInfo>> {
    let client = http_client(30)?;
    let url = format!("{}/models?pageSize=200", trim_base(&profile.base_url));
    let mut req = client.get(&url);
    if let Some(key) = &api_key {
        req = req.header("x-goog-api-key", key);
    }
    let resp = req
        .send()
        .await
        .context("listing gemini models")?
        .error_for_status()?;
    let v: Value = resp.json().await?;
    let mut out = Vec::new();
    if let Some(arr) = v.get("models").and_then(|m| m.as_array()) {
        for m in arr {
            let methods = m
                .get("supportedGenerationMethods")
                .and_then(|x| x.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>())
                .unwrap_or_default();
            if !methods.is_empty() && !methods.contains(&"generateContent") {
                continue;
            }
            if let Some(name) = m.get("name").and_then(|x| x.as_str()) {
                let id = name.strip_prefix("models/").unwrap_or(name).to_string();
                out.push(ModelInfo {
                    id,
                    owned_by: "google".into(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_function_call() {
        let v = json!({"candidates":[{"content":{"parts":[{"functionCall":{"name":"read_file","args":{"path":"a.rs"}}}]}}]});
        let mut n = 0;
        let evs = events_from_chunk(&v, &mut n);
        assert_eq!(evs.len(), 1);
        assert_eq!(n, 1);
    }
}

use super::{apply_headers, http_client, trim_base, EventStream, ModelInfo, Provider};
use crate::config::ProviderProfile;
use crate::types::{Message, Role, StreamEvent, Usage};
use anyhow::{Context, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};

pub struct OpenAiCompat {
    id: String,
    base_url: String,
    model: String,
    api_key: Option<String>,
    headers: std::collections::BTreeMap<String, String>,
    key_env: Option<String>,
}

impl OpenAiCompat {
    pub fn new(id: &str, profile: &ProviderProfile, api_key: Option<String>) -> Self {
        Self {
            id: id.into(),
            base_url: trim_base(&profile.base_url),
            model: profile.model.clone(),
            api_key,
            headers: profile.headers.clone(),
            key_env: profile.api_key_env.clone(),
        }
    }

    fn profile_view(&self) -> ProviderProfile {
        ProviderProfile {
            kind: crate::config::ProviderKind::OpenAiCompat,
            base_url: self.base_url.clone(),
            api_key_env: self.key_env.clone(),
            model: self.model.clone(),
            headers: self.headers.clone(),
            enabled: true,
        }
    }
}

#[async_trait]
impl Provider for OpenAiCompat {
    fn model(&self) -> &str {
        &self.model
    }
    fn provider_id(&self) -> &str {
        &self.id
    }
    async fn stream_chat(&self, messages: &[Message], tools: &[Value]) -> Result<EventStream> {
        let url = format!("{}/chat/completions", self.base_url);
        let mut body = json!({
            "model": self.model,
            "messages": messages.iter().map(to_wire).collect::<Vec<_>>(),
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        if !tools.is_empty() {
            body["tools"] = json!(tools.iter().map(|t| json!({
                "type": "function",
                "function": {
                    "name": t.get("name").cloned().unwrap_or_default(),
                    "description": t.get("description").cloned().unwrap_or_default(),
                    "parameters": t.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                }
            })).collect::<Vec<_>>());
        }
        let client = http_client(300)?;
        let mut last_err = String::new();
        for attempt in 0..3 {
            let mut req = client.post(&url).json(&body);
            req = apply_headers(req, &self.profile_view(), &self.api_key);
            if let Some(key) = &self.api_key {
                if !key.is_empty() {
                    req = req.bearer_auth(key);
                }
            }
            match req.send().await {
                Ok(resp) if resp.status().is_success() => {
                    return Ok(parse_sse(resp));
                }
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    last_err = format!(
                        "provider returned {}: {}{}",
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

fn to_wire(m: &Message) -> Value {
    let mut v = json!({
        "role": match m.role {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        },
        "content": m.content,
    });
    if !m.tool_calls.is_empty() {
        v["tool_calls"] = json!(m
            .tool_calls
            .iter()
            .map(|tc| json!({
                "id": tc.id,
                "type": "function",
                "function": {"name": tc.name, "arguments": tc.arguments.to_string()},
            }))
            .collect::<Vec<_>>());
    }
    if let Some(id) = &m.tool_call_id {
        v["tool_call_id"] = json!(id);
    }
    if let Some(name) = &m.name {
        if m.role == Role::Tool {
            v["name"] = json!(name);
        }
    }
    v
}

fn parse_sse(resp: reqwest::Response) -> EventStream {
    super::producer_stream(move |tx| async move {
        let mut stream = resp.bytes_stream();
        let mut buffer = String::new();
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
                    if data == "[DONE]" {
                        continue;
                    }
                    if let Ok(v) = serde_json::from_str::<Value>(data) {
                        for ev in events_from_chunk(&v) {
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

fn events_from_chunk(v: &Value) -> Vec<Result<StreamEvent>> {
    let mut out = Vec::new();
    let usage = v.get("usage").map(|u| Usage {
        input_tokens: u.get("prompt_tokens").and_then(|x| x.as_u64()).unwrap_or(0),
        output_tokens: u
            .get("completion_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0),
        cached_input_tokens: u
            .pointer("/prompt_tokens_details/cached_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0),
    });
    if let Some(choices) = v.get("choices").and_then(|c| c.as_array()) {
        for choice in choices {
            let delta = choice.get("delta").cloned().unwrap_or(Value::Null);
            if let Some(text) = delta.get("content").and_then(|c| c.as_str()) {
                if !text.is_empty() {
                    out.push(Ok(StreamEvent::TextDelta(text.to_string())));
                }
            }
            if let Some(calls) = delta.get("tool_calls").and_then(|c| c.as_array()) {
                for call in calls {
                    let index = call.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                    out.push(Ok(StreamEvent::ToolCallDelta {
                        index,
                        id: call
                            .get("id")
                            .and_then(|i| i.as_str())
                            .map(|s| s.to_string()),
                        name: call
                            .pointer("/function/name")
                            .and_then(|n| n.as_str())
                            .map(|s| s.to_string()),
                        arguments_delta: call
                            .pointer("/function/arguments")
                            .and_then(|a| a.as_str())
                            .unwrap_or("")
                            .to_string(),
                    }));
                }
            }
        }
    }
    if let Some(u) = usage {
        if u.total() > 0 {
            out.push(Ok(StreamEvent::Finished {
                usage: u,
                stop_reason: "stop".into(),
            }));
        }
    }
    out
}

pub async fn list_models(
    id: &str,
    profile: &ProviderProfile,
    api_key: Option<String>,
) -> Result<Vec<ModelInfo>> {
    let url = format!("{}/models", trim_base(&profile.base_url));
    let client = http_client(30)?;
    let mut req = client.get(&url);
    req = apply_headers(req, profile, &api_key);
    if let Some(key) = &api_key {
        if !key.is_empty() {
            req = req.bearer_auth(key);
        }
    }
    let resp = req
        .send()
        .await
        .context("listing models")?
        .error_for_status()?;
    let v: Value = resp.json().await?;
    let mut out = Vec::new();
    if let Some(arr) = v.get("data").and_then(|d| d.as_array()) {
        for m in arr {
            if let Some(mid) = m.get("id").and_then(|x| x.as_str()) {
                let _ = id;
                out.push(ModelInfo {
                    id: mid.to_string(),
                    owned_by: m
                        .get("owned_by")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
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
    fn parses_tool_delta() {
        let v = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"read_file","arguments":"{\"path\":"}}]}}]});
        let evs = events_from_chunk(&v);
        assert_eq!(evs.len(), 1);
        match &evs[0] {
            Ok(StreamEvent::ToolCallDelta {
                index,
                id,
                name,
                arguments_delta,
            }) => {
                assert_eq!(*index, 0);
                assert_eq!(id.as_deref(), Some("c1"));
                assert_eq!(name.as_deref(), Some("read_file"));
                assert_eq!(arguments_delta, "{\"path\":");
            }
            other => panic!("unexpected {:?}", other),
        }
    }

    #[test]
    fn parses_usage_only_chunk() {
        let v = json!({"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5}});
        let evs = events_from_chunk(&v);
        assert_eq!(evs.len(), 1);
        match &evs[0] {
            Ok(StreamEvent::Finished { usage, .. }) => {
                assert_eq!((usage.input_tokens, usage.output_tokens), (10, 5))
            }
            other => panic!("unexpected {:?}", other),
        }
    }
}

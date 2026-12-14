use super::{http_client, trim_base, EventStream, ModelInfo, Provider};
use crate::config::ProviderProfile;
use crate::types::{Message, Role, StreamEvent, Usage};
use anyhow::{Context, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};

pub struct Ollama {
    id: String,
    base_url: String,
    model: String,
}

impl Ollama {
    pub fn new(id: &str, profile: &ProviderProfile, _api_key: Option<String>) -> Self {
        Self {
            id: id.into(),
            base_url: trim_base(&profile.base_url),
            model: profile.model.clone(),
        }
    }
}

#[async_trait]
impl Provider for Ollama {
    fn model(&self) -> &str {
        &self.model
    }
    fn provider_id(&self) -> &str {
        &self.id
    }
    async fn stream_chat(&self, messages: &[Message], tools: &[Value]) -> Result<EventStream> {
        let url = format!("{}/api/chat", self.base_url);
        let mut body = json!({
            "model": self.model,
            "messages": messages.iter().map(to_wire).collect::<Vec<_>>(),
            "stream": true,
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
        let client = http_client(600)?;
        let resp = client
            .post(&url)
            .json(&body)
            .send()
            .await
            .context("ollama chat")?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!(
                "ollama returned {}: {}",
                status,
                crate::context::cap_chars(&text, 600)
            );
        }
        Ok(parse_ndjson(resp))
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
        "content": m.content.clone(),
    });
    if !m.tool_calls.is_empty() {
        v["tool_calls"] = json!(m
            .tool_calls
            .iter()
            .map(|tc| json!({
                "function": {"name": tc.name, "arguments": tc.arguments}
            }))
            .collect::<Vec<_>>());
    }
    if m.role == Role::Tool {
        if let Some(name) = &m.name {
            v["tool_name"] = json!(name);
        }
    }
    v
}

fn parse_ndjson(resp: reqwest::Response) -> EventStream {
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
                if line.is_empty() {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(line) {
                    for ev in events_from_line(&v, &mut call_counter) {
                        if tx.send(ev).await.is_err() {
                            return;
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

fn events_from_line(v: &Value, call_counter: &mut usize) -> Vec<Result<StreamEvent>> {
    let mut out = Vec::new();
    if let Some(text) = v.pointer("/message/content").and_then(|c| c.as_str()) {
        if !text.is_empty() {
            out.push(Ok(StreamEvent::TextDelta(text.to_string())));
        }
    }
    if let Some(calls) = v.pointer("/message/tool_calls").and_then(|c| c.as_array()) {
        for call in calls {
            let idx = *call_counter;
            *call_counter += 1;
            out.push(Ok(StreamEvent::ToolCallDelta {
                index: idx,
                id: Some(format!("ollama-call-{}", idx)),
                name: call
                    .pointer("/function/name")
                    .and_then(|n| n.as_str())
                    .map(|s| s.to_string()),
                arguments_delta: call
                    .pointer("/function/arguments")
                    .map(|a| a.to_string())
                    .unwrap_or_else(|| "{}".into()),
            }));
        }
    }
    if v.get("done").and_then(|d| d.as_bool()) == Some(true) {
        out.push(Ok(StreamEvent::Finished {
            usage: Usage {
                input_tokens: v
                    .get("prompt_eval_count")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0),
                output_tokens: v.get("eval_count").and_then(|x| x.as_u64()).unwrap_or(0),
                cached_input_tokens: 0,
            },
            stop_reason: "stop".into(),
        }));
    }
    out
}

pub async fn list_custom_models(profile: &ProviderProfile) -> Result<Vec<ModelInfo>> {
    list_models(profile).await
}

pub async fn list_models(profile: &ProviderProfile) -> Result<Vec<ModelInfo>> {
    let client = http_client(30)?;
    let url = format!("{}/api/tags", trim_base(&profile.base_url));
    let resp = client
        .get(&url)
        .send()
        .await
        .context("listing ollama models")?
        .error_for_status()?;
    let v: Value = resp.json().await?;
    let mut out = Vec::new();
    if let Some(arr) = v.get("models").and_then(|m| m.as_array()) {
        for m in arr {
            if let Some(name) = m.get("name").and_then(|x| x.as_str()) {
                out.push(ModelInfo {
                    id: name.into(),
                    owned_by: "ollama".into(),
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_done_usage() {
        let v = json!({"done":true,"prompt_eval_count":12,"eval_count":7,"message":{"content":""}});
        let mut n = 0;
        let evs = events_from_line(&v, &mut n);
        assert!(matches!(evs[0], Ok(StreamEvent::Finished { .. })));
    }
}

use super::{apply_headers, http_client, trim_base, EventStream, ModelInfo, Provider};
use crate::config::ProviderProfile;
use crate::types::{Message, Role, StreamEvent, Usage};
use anyhow::{Context, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};

pub struct Anthropic {
    id: String,
    base_url: String,
    model: String,
    api_key: Option<String>,
    headers: std::collections::BTreeMap<String, String>,
    key_env: Option<String>,
}

impl Anthropic {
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
            kind: crate::config::ProviderKind::Anthropic,
            base_url: self.base_url.clone(),
            api_key_env: self.key_env.clone(),
            model: self.model.clone(),
            headers: self.headers.clone(),
            enabled: true,
        }
    }
}

#[async_trait]
impl Provider for Anthropic {
    fn model(&self) -> &str {
        &self.model
    }
    fn provider_id(&self) -> &str {
        &self.id
    }
    async fn stream_chat(&self, messages: &[Message], tools: &[Value]) -> Result<EventStream> {
        let (system, wire) = to_wire(messages);
        let mut body = json!({
            "model": self.model,
            "max_tokens": 8192,
            "stream": true,
            "messages": wire,
            "system": system,
        });
        if !tools.is_empty() {
            body["tools"] = json!(tools.iter().map(|t| json!({
                "name": t.get("name").cloned().unwrap_or_default(),
                "description": t.get("description").cloned().unwrap_or_default(),
                "input_schema": t.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
            })).collect::<Vec<_>>());
        }
        let client = http_client(300)?;
        let url = format!("{}/v1/messages", self.base_url);
        let mut last_err = String::new();
        for attempt in 0..3 {
            let mut req = client.post(&url).json(&body);
            req = apply_headers(req, &self.profile_view(), &self.api_key);
            req = req.header("anthropic-version", "2023-06-01");
            if let Some(key) = &self.api_key {
                req = req.header("x-api-key", key);
            }
            match req.send().await {
                Ok(resp) if resp.status().is_success() => return Ok(parse_sse(resp)),
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    last_err = format!(
                        "anthropic returned {}: {}{}",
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

fn to_wire(messages: &[Message]) -> (String, Vec<Value>) {
    let mut system_parts = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    let mut i = 0;
    while i < messages.len() {
        let m = &messages[i];
        match m.role {
            Role::System => {
                if !m.content.is_empty() {
                    system_parts.push(m.content.clone());
                }
                i += 1;
            }
            Role::User => {
                out.push(json!({"role": "user", "content": m.content}));
                i += 1;
            }
            Role::Assistant => {
                let mut content: Vec<Value> = Vec::new();
                if !m.content.is_empty() {
                    content.push(json!({"type": "text", "text": m.content}));
                }
                for tc in &m.tool_calls {
                    content.push(json!({"type": "tool_use", "id": tc.id, "name": tc.name, "input": tc.arguments}));
                }
                if content.is_empty() {
                    content.push(json!({"type": "text", "text": ""}));
                }
                out.push(json!({"role": "assistant", "content": content}));
                i += 1;
            }
            Role::Tool => {
                let mut blocks = Vec::new();
                while i < messages.len() && messages[i].role == Role::Tool {
                    let tm = &messages[i];
                    blocks.push(json!({
                        "type": "tool_result",
                        "tool_use_id": tm.tool_call_id.clone().unwrap_or_default(),
                        "content": tm.content,
                    }));
                    i += 1;
                }
                out.push(json!({"role": "user", "content": blocks}));
            }
        }
    }
    (system_parts.join("\n\n"), out)
}

fn parse_sse(resp: reqwest::Response) -> EventStream {
    super::producer_stream(move |tx| async move {
        let mut stream = resp.bytes_stream();
        let mut buffer = String::new();
        let mut input_tokens = 0u64;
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
                        if let Some(n) = v
                            .pointer("/message/usage/input_tokens")
                            .and_then(|x| x.as_u64())
                        {
                            input_tokens = n;
                        }
                        if let Some(n) = v.pointer("/usage/input_tokens").and_then(|x| x.as_u64()) {
                            input_tokens = n;
                        }
                        for ev in events_from_event(&v, input_tokens) {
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
                stop_reason: "end_turn".into(),
            }))
            .await;
    })
}

fn events_from_event(v: &Value, input_tokens: u64) -> Vec<Result<StreamEvent>> {
    let mut out = Vec::new();
    let kind = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let index = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
    match kind {
        "content_block_start" => {
            if let Some(block) = v.get("content_block") {
                if block.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                    out.push(Ok(StreamEvent::ToolCallDelta {
                        index,
                        id: block
                            .get("id")
                            .and_then(|i| i.as_str())
                            .map(|s| s.to_string()),
                        name: block
                            .get("name")
                            .and_then(|n| n.as_str())
                            .map(|s| s.to_string()),
                        arguments_delta: String::new(),
                    }));
                }
            }
        }
        "content_block_delta" => {
            if let Some(delta) = v.get("delta") {
                match delta.get("type").and_then(|t| t.as_str()) {
                    Some("text_delta") => {
                        if let Some(text) = delta.get("text").and_then(|t| t.as_str()) {
                            if !text.is_empty() {
                                out.push(Ok(StreamEvent::TextDelta(text.to_string())));
                            }
                        }
                    }
                    Some("input_json_delta") => {
                        out.push(Ok(StreamEvent::ToolCallDelta {
                            index,
                            id: None,
                            name: None,
                            arguments_delta: delta
                                .get("partial_json")
                                .and_then(|p| p.as_str())
                                .unwrap_or("")
                                .to_string(),
                        }));
                    }
                    _ => {}
                }
            }
        }
        "message_delta" => {
            let output = v
                .pointer("/usage/output_tokens")
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            out.push(Ok(StreamEvent::Finished {
                usage: Usage {
                    input_tokens,
                    output_tokens: output,
                    cached_input_tokens: 0,
                },
                stop_reason: v
                    .pointer("/delta/stop_reason")
                    .and_then(|x| x.as_str())
                    .unwrap_or("end_turn")
                    .to_string(),
            }));
        }
        _ => {}
    }
    out
}

pub async fn list_models(
    profile: &ProviderProfile,
    api_key: Option<String>,
) -> Result<Vec<ModelInfo>> {
    let client = http_client(30)?;
    let url = format!("{}/v1/models", trim_base(&profile.base_url));
    let mut req = client.get(&url).header("anthropic-version", "2023-06-01");
    if let Some(key) = &api_key {
        req = req.header("x-api-key", key);
    }
    let resp = req
        .send()
        .await
        .context("listing anthropic models")?
        .error_for_status()?;
    let v: Value = resp.json().await?;
    let mut out = Vec::new();
    if let Some(arr) = v.get("data").and_then(|d| d.as_array()) {
        for m in arr {
            if let Some(mid) = m.get("id").and_then(|x| x.as_str()) {
                out.push(ModelInfo {
                    id: mid.into(),
                    owned_by: "anthropic".into(),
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
    fn groups_tool_results() {
        let msgs = vec![
            Message::system("sys"),
            Message::user("hi"),
            Message::assistant_with_calls(
                "",
                vec![crate::types::ToolCall {
                    id: "a".into(),
                    name: "read_file".into(),
                    arguments: json!({"path": "x"}),
                }],
            ),
            Message::tool_result("a", "read_file", "body"),
        ];
        let (system, wire) = to_wire(&msgs);
        assert_eq!(system, "sys");
        assert_eq!(wire.len(), 3);
        assert_eq!(wire[2]["role"], "user");
        assert_eq!(wire[2]["content"][0]["type"], "tool_result");
    }

    #[test]
    fn parses_text_delta() {
        let v = json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hello"}});
        let evs = events_from_event(&v, 0);
        assert!(matches!(evs[0], Ok(StreamEvent::TextDelta(_))));
    }
}

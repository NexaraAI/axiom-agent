use super::{EventStream, Provider};
use crate::config::ProviderProfile;
use crate::types::{Message, Role, StreamEvent, Usage};
use anyhow::Result;
use async_trait::async_trait;
use futures_util::stream;
use serde_json::Value;

pub struct Mock {
    id: String,
    model: String,
}

impl Mock {
    pub fn new(id: &str, profile: &ProviderProfile) -> Self {
        Self {
            id: id.into(),
            model: profile.model.clone(),
        }
    }
}

#[async_trait]
impl Provider for Mock {
    fn model(&self) -> &str {
        &self.model
    }
    fn provider_id(&self) -> &str {
        &self.id
    }
    async fn stream_chat(&self, messages: &[Message], tools: &[Value]) -> Result<EventStream> {
        let events = script(messages, tools);
        let usage = Usage {
            input_tokens: messages
                .iter()
                .map(|m| (m.content.len() as u64) / 4 + 8)
                .sum(),
            output_tokens: 24,
            cached_input_tokens: 0,
        };
        let mut events = events;
        events.push(StreamEvent::Finished {
            usage,
            stop_reason: "stop".into(),
        });
        Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
    }
}

fn last_user(messages: &[Message]) -> String {
    messages
        .iter()
        .rev()
        .find(|m| m.role == Role::User)
        .map(|m| m.content.clone())
        .unwrap_or_default()
}

fn script(messages: &[Message], tools: &[Value]) -> Vec<StreamEvent> {
    let has_tools = !tools.is_empty();
    if let Some(last) = messages.last() {
        if last.role == Role::Tool {
            let snippet: String = last.content.chars().take(240).collect();
            return vec![StreamEvent::TextDelta(format!(
                "Tool result received. Summary of the output:\n{}",
                snippet
            ))];
        }
    }
    let prompt = last_user(messages);
    let lower = prompt.to_ascii_lowercase();
    if has_tools && lower.contains("tool demo") {
        return vec![StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("mock-call-1".into()),
            name: Some("read_file".into()),
            arguments_delta: "{\"path\":\"README.md\"}".into(),
        }];
    }
    if has_tools && lower.contains("write demo") {
        return vec![StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("mock-call-2".into()),
            name: Some("write_file".into()),
            arguments_delta:
                "{\"path\":\"mock-note.txt\",\"content\":\"hello from axiom mock\\n\"}".into(),
        }];
    }
    if has_tools && lower.contains("shell demo") {
        return vec![StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("mock-call-3".into()),
            name: Some("run_shell".into()),
            arguments_delta: "{\"command\":\"echo axiom-shell-ok\"}".into(),
        }];
    }
    if let Some(rest) = prompt.strip_prefix("echo:") {
        return vec![StreamEvent::TextDelta(rest.trim().to_string())];
    }
    let trimmed: String = prompt.chars().take(160).collect();
    vec![StreamEvent::TextDelta(format!(
        "Mock response (provider=mock, model={}). You said: {}\nOffline demo provider: use 'tool demo' to exercise read_file, 'write demo' for write_file, or prefix your message with 'echo:' for an exact echo.",
        self_model_hint(messages),
        trimmed
    ))]
}

fn self_model_hint(_messages: &[Message]) -> &'static str {
    "mock-1"
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn echo_script() {
        let msgs = vec![Message::user("echo:hello there")];
        let evs = script(&msgs, &[]);
        assert!(matches!(evs[0], StreamEvent::TextDelta(ref t) if t == "hello there"));
    }

    #[tokio::test]
    async fn later_turn_after_tool_result_emits_new_call() {
        let msgs = vec![
            Message::user("please run the tool demo"),
            Message::assistant(""),
            Message::tool_result("mock-call-1", "read_file", "file body"),
            Message::assistant("Tool result received. Summary of the output:\nfile body"),
            Message::user("write demo please"),
        ];
        let evs = script(&msgs, &[json!({"name": "write_file"})]);
        assert!(
            matches!(evs[0], StreamEvent::ToolCallDelta { ref name, .. } if name.as_deref() == Some("write_file")),
            "expected write_file call on later turn, got {:?}",
            evs
        );
    }

    #[tokio::test]
    async fn tool_demo_emits_call() {
        let msgs = vec![Message::user("please run the tool demo")];
        let evs = script(&msgs, &[json!({"name": "read_file"})]);
        assert!(matches!(evs[0], StreamEvent::ToolCallDelta { .. }));
    }
}

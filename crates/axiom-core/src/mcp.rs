use crate::config::{Config, McpServerConfig};
use crate::tools::{tool_specs, ToolContext, ToolOutput};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

const PROTOCOL: &str = "2024-11-05";

struct McpClient {
    name: String,
    _child: Child,
    writer: Arc<Mutex<tokio::process::ChildStdin>>,
    reader: Arc<Mutex<BufReader<tokio::process::ChildStdout>>>,
    next_id: Mutex<i64>,
    tools: Vec<Value>,
}

impl McpClient {
    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = {
            let mut n = self.next_id.lock().await;
            *n += 1;
            *n
        };
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let line = format!("{}\n", msg);
        {
            let mut w = self.writer.lock().await;
            w.write_all(line.as_bytes())
                .await
                .context("writing to MCP server")?;
            w.flush().await.ok();
        }
        let mut reader = self.reader.lock().await;
        let mut buf = String::new();
        let read_fut = reader.read_line(&mut buf);
        let line_read = tokio::time::timeout(std::time::Duration::from_secs(60), read_fut).await;
        match line_read {
            Ok(Ok(0)) => anyhow::bail!("MCP server {} closed the connection", self.name),
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(e).context("reading from MCP server"),
            Err(_) => anyhow::bail!("MCP server {} timed out", self.name),
        }
        let v: Value = serde_json::from_str(buf.trim()).context("parsing MCP response")?;
        if let Some(err) = v.get("error") {
            anyhow::bail!("MCP {} error: {}", self.name, err);
        }
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn notify(&self, method: &str, params: Value) {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
        let line = format!("{}\n", msg);
        let mut w = self.writer.lock().await;
        let _ = w.write_all(line.as_bytes()).await;
        let _ = w.flush().await;
    }
}

pub struct McpPool {
    clients: Vec<Arc<McpClient>>,
    tool_owner: HashMap<String, String>,
    read_only_tools: HashMap<String, bool>,
}

impl McpPool {
    pub async fn connect_all(cfg: &Config) -> (Self, Vec<String>) {
        let mut clients = Vec::new();
        let mut warnings = Vec::new();
        let mut tool_owner = HashMap::new();
        let mut read_only_tools = HashMap::new();
        for server in cfg.mcp_servers.iter().filter(|s| s.enabled) {
            match connect_one(server).await {
                Ok(client) => {
                    for t in &client.tools {
                        if let Some(name) = t.get("name").and_then(|n| n.as_str()) {
                            let namespaced =
                                format!("mcp__{}__{}", sanitize(&client.name), sanitize(name));
                            tool_owner.insert(namespaced.clone(), name.to_string());
                            let ro = t
                                .pointer("/annotations/readOnlyHint")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            read_only_tools.insert(namespaced, ro);
                        }
                    }
                    clients.push(Arc::new(client));
                }
                Err(e) => warnings.push(format!("MCP server {} unavailable: {}", server.name, e)),
            }
        }
        (
            Self {
                clients,
                tool_owner,
                read_only_tools,
            },
            warnings,
        )
    }

    pub fn specs(&self) -> Vec<Value> {
        let mut out = Vec::new();
        for client in &self.clients {
            for t in &client.tools {
                let raw_name = t.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                let namespaced = format!("mcp__{}__{}", sanitize(&client.name), sanitize(raw_name));
                let ro = t
                    .pointer("/annotations/readOnlyHint")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                out.push(json!({
                    "name": namespaced,
                    "description": format!("[MCP {}] {}", client.name, t.get("description").and_then(|d| d.as_str()).unwrap_or("")),
                    "parameters": t.get("inputSchema").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                    "read_only": ro,
                }));
            }
        }
        out
    }

    pub fn is_read_only(&self, namespaced: &str) -> bool {
        self.read_only_tools
            .get(namespaced)
            .copied()
            .unwrap_or(false)
    }

    pub async fn call(&self, namespaced: &str, args: &Value) -> Result<ToolOutput> {
        let (client_name, raw) = parse_namespaced(namespaced).context("bad MCP tool name")?;
        let raw_name = self.tool_owner.get(namespaced).cloned().unwrap_or(raw);
        let client = self
            .clients
            .iter()
            .find(|c| sanitize(&c.name) == client_name)
            .context("MCP server not connected")?;
        let result = client
            .request("tools/call", json!({"name": raw_name, "arguments": args}))
            .await?;
        let text = extract_texts(&result);
        let is_error = result
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        Ok(ToolOutput { text, is_error })
    }

    pub fn server_names(&self) -> Vec<String> {
        self.clients.iter().map(|c| c.name.clone()).collect()
    }

    pub async fn list_tools(&self) -> Vec<(String, Vec<Value>)> {
        self.clients
            .iter()
            .map(|c| (c.name.clone(), c.tools.clone()))
            .collect()
    }
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn parse_namespaced(name: &str) -> Option<(String, String)> {
    let rest = name.strip_prefix("mcp__")?;
    let (server, tool) = rest.split_once("__")?;
    Some((server.to_string(), tool.to_string()))
}

fn extract_texts(result: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(content) = result.get("content").and_then(|c| c.as_array()) {
        for item in content {
            match item.get("type").and_then(|t| t.as_str()) {
                Some("text") => parts.push(
                    item.get("text")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_string(),
                ),
                _ => parts.push(item.to_string()),
            }
        }
    }
    if parts.is_empty() {
        result.to_string()
    } else {
        parts.join("\n")
    }
}

async fn connect_one(server: &McpServerConfig) -> Result<McpClient> {
    if server.command.trim().is_empty() {
        anyhow::bail!("no command configured");
    }
    let mut cmd = Command::new(&server.command);
    cmd.args(&server.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    for (k, v) in &server.env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting MCP server {}", server.name))?;
    let stdin = child.stdin.take().context("mcp stdin")?;
    let stdout = child.stdout.take().context("mcp stdout")?;
    let client = McpClient {
        name: server.name.clone(),
        _child: child,
        writer: Arc::new(Mutex::new(stdin)),
        reader: Arc::new(Mutex::new(BufReader::new(stdout))),
        next_id: Mutex::new(0),
        tools: Vec::new(),
    };
    let init = client
        .request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": {"name": "axiom-agent", "version": env!("CARGO_PKG_VERSION")},
            }),
        )
        .await?;
    let _ = init;
    client.notify("notifications/initialized", json!({})).await;
    let tools_result = client
        .request("tools/list", json!({}))
        .await
        .unwrap_or_else(|_| json!({"tools": []}));
    let tools = tools_result
        .get("tools")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    let mut client = client;
    client.tools = tools;
    Ok(client)
}

pub fn builtin_mcp_specs(read_only: bool) -> Vec<Value> {
    let mut specs = tool_specs(true, read_only);
    specs.retain(|s| {
        let n = s.get("name").and_then(|v| v.as_str()).unwrap_or("");
        n != "task" && n != "todo_write"
    });
    specs
        .into_iter()
        .map(|s| {
            json!({
                "name": s.get("name").cloned().unwrap_or_default(),
                "description": s.get("description").cloned().unwrap_or_default(),
                "inputSchema": s.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                "annotations": {"readOnlyHint": read_only || crate::tools::read_only_tools().contains(&s.get("name").and_then(|v| v.as_str()).unwrap_or(""))},
            })
        })
        .collect()
}

pub async fn serve_stdio(
    workspace: std::path::PathBuf,
    policy: crate::config::PolicyConfig,
    read_only: bool,
    auto_approve: bool,
) -> Result<()> {
    use tokio::io::AsyncBufReadExt as _;
    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    let mut stdout = tokio::io::stdout();
    let mut ctx = ToolContext::new(workspace.clone(), policy, "mcp-serve".into());
    ctx.auto_approve = auto_approve;
    ctx.plan_mode = read_only;
    while let Some(line) = lines.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let response: Value = match method {
            "initialize" => json!({
                "jsonrpc": "2.0", "id": id,
                "result": {
                    "protocolVersion": PROTOCOL,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "axiom-agent", "version": env!("CARGO_PKG_VERSION")},
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0", "id": id,
                "result": {"tools": builtin_mcp_specs(read_only)},
            }),
            "tools/call" => {
                let name = req
                    .pointer("/params/name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string();
                let args = req
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if read_only && !crate::tools::read_only_tools().contains(&name.as_str()) {
                    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": "server is read-only"}], "isError": true}})
                } else {
                    let out = crate::tools::execute_tool(&mut ctx, &name, &args).await;
                    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": out.text}], "isError": out.is_error}})
                }
            }
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            _ if req.get("id").is_none() => continue,
            _ => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not found: {}", method)}})
            }
        };
        stdout
            .write_all(format!("{}\n", response).as_bytes())
            .await?;
        stdout.flush().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespaced_parse() {
        assert_eq!(
            parse_namespaced("mcp__fs__read_file"),
            Some(("fs".into(), "read_file".into()))
        );
        assert_eq!(parse_namespaced("read_file"), None);
    }

    #[test]
    fn extract_text_blocks() {
        let v = json!({"content": [{"type": "text", "text": "hello"}, {"type": "text", "text": "world"}]});
        assert_eq!(extract_texts(&v), "hello\nworld");
    }
}

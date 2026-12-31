//! MCP servers start as names and one-line descriptions.
//!
//! When the model supports deferred loading, schemas are declared at session
//! start with `defer_loading` and the tool list stays frozen. Otherwise the
//! schema is appended as a message and the call goes through one dispatcher.
//! A server that needs network stays undecided and is not started.

use std::path::{Path, PathBuf};
use std::time::Duration;

use orchestre_win::{HeldChild, mcp_frame, spawn_held};
use serde::Deserialize;
use serde_json::{Value, json};

const CALL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpMode {
    /// Provider tool search. Schemas are in the frozen tool list, deferred.
    Deferred,
    /// Frozen dispatcher. Schemas arrive as messages.
    Dispatch,
}

#[derive(Debug, Clone)]
pub struct McpServer {
    pub name: String,
    pub description: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub network: bool,
}

#[derive(Debug, Clone)]
pub struct ListedTool {
    pub server: String,
    pub name: String,
    pub qualified: String,
    pub description: String,
    pub schema: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileServers {
    server: Option<Vec<FileServer>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileServer {
    name: String,
    description: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    network: bool,
}

/// Claude 4.5 and later document deferred tool loading on the Messages API.
pub fn defer_loading_supported(model: &str) -> bool {
    let Some(rest) = model.strip_prefix("claude-") else {
        return false;
    };
    let version = rest.rsplit('-').take(2).collect::<Vec<_>>();
    if version.len() != 2 {
        return false;
    }
    let major: u32 = version[1].parse().unwrap_or(0);
    let minor: u32 = version[0].parse().unwrap_or(0);
    major > 4 || (major == 4 && minor >= 5)
}

pub fn mode_for_model(model: &str) -> McpMode {
    if defer_loading_supported(model) {
        McpMode::Deferred
    } else {
        McpMode::Dispatch
    }
}

pub fn registry_path(roaming: &Path) -> PathBuf {
    roaming.join("mcp.toml")
}

pub fn load_servers(path: &Path) -> Result<Vec<McpServer>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let lower = text.to_ascii_lowercase();
    for needle in ["api_key", "token", "password", "secret"] {
        if lower.contains(needle) {
            return Err(format!("mcp config must not contain {needle}"));
        }
    }
    let file: FileServers = toml::from_str(&text).map_err(|e| e.to_string())?;
    let mut servers = Vec::new();
    for row in file.server.unwrap_or_default() {
        if row.name.is_empty() || row.description.is_empty() {
            return Err("an MCP server needs a name and a one-line description".into());
        }
        if row.description.contains('\n') {
            return Err(format!("{} description must be one line", row.name));
        }
        let command = PathBuf::from(&row.command);
        if !command.is_absolute() {
            return Err(format!("{} command must be an absolute path", row.name));
        }
        servers.push(McpServer {
            name: row.name,
            description: row.description,
            command,
            args: row.args,
            network: row.network,
        });
    }
    servers.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(servers)
}

pub fn catalog_text(servers: &[McpServer], mode: McpMode) -> String {
    if servers.is_empty() {
        return String::new();
    }
    let mut text = String::from(" MCP servers, names and one-line descriptions only:");
    for server in servers {
        if server.network {
            text.push_str(&format!(
                " {} — {} (needs network; that exception is undecided and the server is not started).",
                server.name, server.description
            ));
        } else {
            text.push_str(&format!(" {} — {}.", server.name, server.description));
        }
    }
    match mode {
        McpMode::Deferred => text.push_str(
            " MCP tool schemas are deferred. Search for a tool before calling it. The tool list does not change.",
        ),
        McpMode::Dispatch => text.push_str(
            " Call mcp_load to receive a schema as a message, then mcp_dispatch. The tool list does not change.",
        ),
    }
    text
}

pub fn qualified_name(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
}

pub fn deferred_tool_schemas(tools: &[ListedTool]) -> Vec<Value> {
    let mut out = vec![json!({
        "type": "tool_search_tool_bm25_20251119",
        "name": "tool_search_tool_bm25"
    })];
    for tool in tools {
        out.push(json!({
            "name": tool.qualified,
            "description": tool.description,
            "input_schema": tool.schema,
            "defer_loading": true
        }));
    }
    out
}

pub fn dispatch_tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "mcp_dispatch",
            "description": "Call one MCP tool whose schema was already loaded. Arguments are validated here.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "server": {"type": "string"},
                    "tool": {"type": "string"},
                    "arguments": {"type": "object"}
                },
                "required": ["server", "tool", "arguments"]
            }
        }),
        json!({
            "name": "mcp_load",
            "description": "Load one MCP server's tool schemas. The schemas are returned as a message.",
            "input_schema": {
                "type": "object",
                "properties": { "server": {"type": "string"} },
                "required": ["server"]
            }
        }),
    ]
}

pub fn validate_arguments(schema: &Value, arguments: &Value) -> Result<(), String> {
    let Some(args) = arguments.as_object() else {
        return Err("error: bad_path: MCP arguments must be an object".into());
    };
    let props = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required {
            let Some(name) = key.as_str() else { continue };
            if !args.contains_key(name) {
                return Err(format!("error: bad_path: missing argument {name}"));
            }
        }
    }
    for (name, value) in args {
        let Some(spec) = props.get(name) else {
            return Err(format!("error: bad_path: unknown argument {name}"));
        };
        if let Some(kind) = spec.get("type").and_then(Value::as_str)
            && !type_matches(kind, value)
        {
            return Err(format!("error: bad_path: argument {name} must be {kind}"));
        }
    }
    Ok(())
}

fn type_matches(kind: &str, value: &Value) -> bool {
    match kind {
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        _ => true,
    }
}

pub struct McpClient {
    child: HeldChild,
    next_id: u64,
}

impl McpClient {
    pub fn start(server: &McpServer, cwd: &Path) -> Result<Self, String> {
        if server.network {
            return Err(
                "error: denied: a server that needs network stays undecided and was not started"
                    .into(),
            );
        }
        let child =
            spawn_held(&server.command, &server.args, cwd).map_err(|e| format!("error: {e}"))?;
        let mut client = Self { child, next_id: 1 };
        client.request(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "orchestre", "version": "0.1.0"}
            }),
        )?;
        client.notify("notifications/initialized", json!({}))?;
        Ok(client)
    }

    pub fn list_tools(&mut self, server: &str) -> Result<Vec<ListedTool>, String> {
        let result = self.request("tools/list", json!({}))?;
        let mut tools = Vec::new();
        for item in result["tools"].as_array().cloned().unwrap_or_default() {
            let name = item["name"].as_str().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            tools.push(ListedTool {
                server: server.to_string(),
                name: name.clone(),
                qualified: qualified_name(server, &name),
                description: item["description"].as_str().unwrap_or("").to_string(),
                schema: item
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({"type": "object"})),
            });
        }
        tools.sort_by(|a, b| a.qualified.cmp(&b.qualified));
        Ok(tools)
    }

    pub fn call(&mut self, tool: &str, arguments: &Value) -> Result<String, String> {
        let result = self.request("tools/call", json!({"name": tool, "arguments": arguments}))?;
        if let Some(text) = result["content"]
            .as_array()
            .and_then(|rows| rows.first())
            .and_then(|row| row["text"].as_str())
        {
            return Ok(text.to_string());
        }
        Ok(result.to_string())
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
        self.child
            .write_all(&mcp_frame(&bytes))
            .map_err(|e| e.to_string())?;
        let frame = self
            .child
            .read_frame(CALL_TIMEOUT)
            .map_err(|e| e.to_string())?;
        let value: Value = serde_json::from_slice(&frame).map_err(|e| e.to_string())?;
        if let Some(err) = value.get("error") {
            return Err(format!("error: mcp: {err}"));
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let body = json!({"jsonrpc": "2.0", "method": method, "params": params});
        let bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
        self.child
            .write_all(&mcp_frame(&bytes))
            .map_err(|e| e.to_string())
    }
}

/// Stdio fixture used by tests and the hidden CLI command. No network.
pub fn mcp_fixture_stdio() -> i32 {
    use std::io::{BufRead, Write};
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = std::io::stdout();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 {
            return 0;
        }
        let trimmed = header.trim();
        let body = if let Some(len) = trimmed.strip_prefix("Content-Length:") {
            let len: usize = match len.trim().parse() {
                Ok(len) => len,
                Err(_) => return 1,
            };
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return 1;
                }
                if line == "\r\n" || line == "\n" {
                    break;
                }
            }
            let mut buf = vec![0; len];
            if std::io::Read::read_exact(&mut reader, &mut buf).is_err() {
                return 1;
            }
            buf
        } else if trimmed.starts_with('{') {
            trimmed.as_bytes().to_vec()
        } else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&body) else {
            return 1;
        };
        if value.get("id").is_none() {
            continue;
        }
        let id = value["id"].clone();
        let method = value["method"].as_str().unwrap_or("");
        let result = match method {
            "initialize" => json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fixture", "version": "0"}
            }),
            "tools/list" => json!({
                "tools": [{
                    "name": "echo",
                    "description": "Return the given text.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "text": {"type": "string"} },
                        "required": ["text"]
                    }
                }]
            }),
            "tools/call" => {
                let text = value["params"]["arguments"]["text"].as_str().unwrap_or("");
                json!({"content": [{"type": "text", "text": text}]})
            }
            _ => json!({}),
        };
        let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
        let bytes = serde_json::to_vec(&reply).unwrap_or_default();
        let frame = orchestre_win::mcp_frame(&bytes);
        if stdout.write_all(&frame).is_err() || stdout.flush().is_err() {
            return 1;
        }
    }
}

/// List tools for every local server. Network servers are skipped.
pub fn list_local_tools(servers: &[McpServer], cwd: &Path) -> Result<Vec<ListedTool>, String> {
    let mut tools = Vec::new();
    for server in servers {
        if server.network {
            continue;
        }
        let mut client = McpClient::start(server, cwd)?;
        tools.extend(client.list_tools(&server.name)?);
    }
    tools.sort_by(|a, b| a.qualified.cmp(&b.qualified));
    Ok(tools)
}

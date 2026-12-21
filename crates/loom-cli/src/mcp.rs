//! Stdio Model Context Protocol (MCP) server exposing Loom's Inbox question
//! queue (`ask_user`) over `$LOOM_CONTROL_SOCK`.

use anyhow::Result;
use loom_core::control::client::ControlClient;
use loom_core::control::{
    ENV_SESSION_ID, QuestionAskParams, QuestionAskResult, QuestionOptionInput,
};
use loom_core::models::QuestionStatus;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

/// Runs the stdio MCP server until stdin closes.
pub fn run_stdio(socket_path: &Path) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    serve_io(&mut reader, &mut writer, socket_path)
}

pub fn serve_io<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    socket_path: &Path,
) -> Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<JsonRpcRequest>(trimmed) {
            Ok(req) => handle_request(req, socket_path),
            Err(e) => Some(JsonRpcResponse::err(
                Value::Null,
                -32700,
                format!("parse error: {e}"),
            )),
        };
        if let Some(resp) = resp {
            serde_json::to_writer(&mut *writer, &resp)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
}

fn handle_request(req: JsonRpcRequest, socket_path: &Path) -> Option<JsonRpcResponse> {
    // Notifications have no `id` and must not receive a response.
    let id = req.id?;

    let resp = match req.method.as_str() {
        "initialize" => {
            let protocol_version = req
                .params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": protocol_version,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "loom",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )
        }
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => JsonRpcResponse::ok(id, json!({ "tools": [ask_user_tool_schema()] })),
        "tools/call" => handle_tool_call(id, &req.params, socket_path),
        other => JsonRpcResponse::err(id, -32601, format!("method not found: {other}")),
    };
    Some(resp)
}

fn ask_user_tool_schema() -> Value {
    json!({
        "name": "ask_user",
        "description": "Queue a structured question for the user in Loom's Inbox and wait for their answer. Use this when you need a decision, clarification, or multiple-choice selection from the user.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "The question to ask the user."
                },
                "context": {
                    "type": "string",
                    "description": "Optional background details, file paths, trade-offs, or snippets to help the user decide."
                },
                "options": {
                    "type": "array",
                    "description": "Optional multiple-choice options for the user to choose from.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "description": "Optional stable identifier for this option."
                            },
                            "label": {
                                "type": "string",
                                "description": "Short label shown on the option button."
                            },
                            "description": {
                                "type": "string",
                                "description": "Optional longer explanation of this option."
                            },
                            "recommended": {
                                "type": "boolean",
                                "description": "Whether to highlight this option as recommended."
                            }
                        },
                        "required": ["label"]
                    }
                },
                "multi_select": {
                    "type": "boolean",
                    "description": "Allow the user to select more than one option (default: false)."
                },
                "allow_custom": {
                    "type": "boolean",
                    "description": "Allow the user to type a custom freeform answer (default: true)."
                },
                "timeout_seconds": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Optional timeout in seconds before expiring the question."
                },
                "session_id": {
                    "type": "string",
                    "description": "Override the requesting Loom session id (defaults to $LOOM_SESSION_ID)."
                }
            },
            "required": ["prompt"]
        }
    })
}

#[derive(Debug, Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[derive(Debug, Deserialize)]
struct AskUserArgs {
    prompt: String,
    #[serde(default)]
    context: String,
    #[serde(default)]
    options: Vec<QuestionOptionInput>,
    #[serde(default)]
    multi_select: bool,
    #[serde(default = "default_true")]
    allow_custom: bool,
    #[serde(default)]
    timeout_seconds: Option<u64>,
    #[serde(default)]
    session_id: Option<String>,
}

fn default_true() -> bool {
    true
}

fn handle_tool_call(id: Value, params: &Value, socket_path: &Path) -> JsonRpcResponse {
    let call: ToolCallParams = match serde_json::from_value(params.clone()) {
        Ok(c) => c,
        Err(e) => return JsonRpcResponse::err(id, -32602, format!("invalid params: {e}")),
    };
    if call.name != "ask_user" {
        return JsonRpcResponse::err(id, -32602, format!("unknown tool: {}", call.name));
    }

    let args: AskUserArgs = match serde_json::from_value(call.arguments) {
        Ok(a) => a,
        Err(e) => {
            return tool_error(id, format!("invalid ask_user arguments: {e}"));
        }
    };

    let session_id = args
        .session_id
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var(ENV_SESSION_ID).ok().filter(|s| !s.is_empty()));
    let Some(session_id) = session_id else {
        return tool_error(
            id,
            "LOOM_SESSION_ID is not set and no session_id argument was provided",
        );
    };

    let mut client = match ControlClient::connect(socket_path) {
        Ok(c) => c,
        Err(e) => return tool_error(id, format!("{e:#}")),
    };

    let rpc_params = QuestionAskParams {
        session_id: Some(session_id),
        prompt: args.prompt,
        context: args.context,
        options: args.options,
        multi_select: args.multi_select,
        allow_custom: args.allow_custom,
        wait: true,
        timeout_ms: args.timeout_seconds.map(|s| s.saturating_mul(1000)),
    };

    let res: QuestionAskResult = match client.call("question.ask", &rpc_params) {
        Ok(r) => r,
        Err(e) => return tool_error(id, format!("{e:#}")),
    };

    if res.timed_out {
        return tool_error(id, "The question timed out before the user answered.");
    }

    match res.question.status {
        QuestionStatus::Answered => {
            let text = format_answer_for_agent(&res);
            JsonRpcResponse::ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": false
                }),
            )
        }
        QuestionStatus::Dismissed => {
            tool_error(id, "The user dismissed the question without answering.")
        }
        QuestionStatus::Expired => {
            tool_error(id, "The question expired before the user answered.")
        }
        QuestionStatus::Pending => {
            tool_error(id, "The question returned while still pending.")
        }
    }
}

fn tool_error(id: Value, msg: impl Into<String>) -> JsonRpcResponse {
    JsonRpcResponse::ok(
        id,
        json!({
            "content": [{ "type": "text", "text": msg.into() }],
            "isError": true
        }),
    )
}

fn format_answer_for_agent(res: &QuestionAskResult) -> String {
    let Some(ans) = &res.question.answer else {
        return "Answered (empty)".into();
    };
    let mut parts = Vec::new();
    if !ans.selected_labels.is_empty() {
        parts.push(format!("Selected: {}", ans.selected_labels.join(", ")));
    }
    if let Some(custom) = &ans.custom_text {
        parts.push(format!("Custom response: {custom}"));
    }
    let summary = if parts.is_empty() {
        "Answered".to_string()
    } else {
        parts.join("\n")
    };
    let json_payload = serde_json::to_string(ans).unwrap_or_default();
    format!("{summary}\n\n```json\n{json_payload}\n```")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn handles_initialize_ping_and_tools_list() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            "\n"
        );
        let mut reader = Cursor::new(input.as_bytes());
        let mut out = Vec::new();
        serve_io(&mut reader, &mut out, Path::new("/nonexistent.sock")).unwrap();

        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "loom");

        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));

        assert_eq!(lines[2]["id"], 3);
        assert_eq!(lines[2]["result"]["tools"][0]["name"], "ask_user");
    }
}

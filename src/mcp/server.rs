use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tracing::debug;

use crate::errors::AppError;
use crate::mcp::service::McpService;
use crate::mcp::tools::tool_definitions;
use crate::mcp::{MCP_PROTOCOL_VERSION, MCP_SERVER_NAME};

/// JSON-RPC 2.0 MCP server communicating over newline-delimited STDIO streams.
pub struct McpStdioServer {
    service: McpService,
}

impl McpStdioServer {
    pub fn new(service: McpService) -> Self {
        Self { service }
    }

    /// Run the MCP server on process stdin/stdout.
    pub async fn serve_stdio(&self) -> Result<(), AppError> {
        let stdin = BufReader::new(tokio::io::stdin());
        let stdout = tokio::io::stdout();
        self.serve_io(stdin, stdout).await
    }

    /// Run the MCP server over arbitrary async buffered reader and writer streams.
    /// Executes `tools/call` concurrently so `cancel_execution` can abort in-flight requests.
    pub async fn serve_io<R, W>(&self, mut reader: R, writer: W) -> Result<(), AppError>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let writer = Arc::new(Mutex::new(writer));
        let mut pending: Vec<JoinHandle<()>> = Vec::new();
        let mut line = String::new();

        loop {
            line.clear();
            let bytes = reader.read_line(&mut line).await?;
            if bytes == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            // Prune completed background tool tasks to keep memory bounded.
            pending.retain(|h| !h.is_finished());

            let msg: Value = match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(e) => {
                    let err_resp = json_rpc_error(Value::Null, -32700, format!("Parse error: {e}"));
                    write_frame(&writer, &err_resp).await?;
                    continue;
                }
            };

            let id = msg.get("id").cloned();
            let Some(method) = msg.get("method").and_then(Value::as_str) else {
                if let Some(req_id) = id {
                    let err_resp =
                        json_rpc_error(req_id, -32600, "Invalid Request: missing method");
                    write_frame(&writer, &err_resp).await?;
                }
                continue;
            };
            let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

            match method {
                "initialize" => {
                    if let Some(req_id) = id {
                        let resp = json_rpc_ok(
                            req_id,
                            json!({
                                "protocolVersion": MCP_PROTOCOL_VERSION,
                                "capabilities": {
                                    "tools": {}
                                },
                                "serverInfo": {
                                    "name": MCP_SERVER_NAME,
                                    "version": env!("CARGO_PKG_VERSION"),
                                }
                            }),
                        );
                        write_frame(&writer, &resp).await?;
                    }
                }
                "notifications/initialized" | "notifications/cancelled" => {
                    debug!(method, "Received MCP notification");
                }
                "ping" => {
                    if let Some(req_id) = id {
                        write_frame(&writer, &json_rpc_ok(req_id, json!({}))).await?;
                    }
                }
                "tools/list" => {
                    if let Some(req_id) = id {
                        let tools: Vec<Value> = tool_definitions()
                            .into_iter()
                            .map(|t| t.to_mcp_json())
                            .collect();
                        write_frame(&writer, &json_rpc_ok(req_id, json!({ "tools": tools })))
                            .await?;
                    }
                }
                "tools/call" => {
                    let Some(req_id) = id else {
                        continue;
                    };
                    let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                        let err_resp = json_rpc_error(
                            req_id,
                            -32602,
                            "Invalid params: 'name' string is required",
                        );
                        write_frame(&writer, &err_resp).await?;
                        continue;
                    };
                    let tool_name = tool_name.to_string();
                    let arguments = params
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let service = self.service.clone();
                    let writer_clone = writer.clone();

                    pending.push(tokio::spawn(async move {
                        let output = service.call_tool(&tool_name, arguments).await;
                        let text = serde_json::to_string_pretty(&output.payload)
                            .unwrap_or_else(|_| output.payload.to_string());
                        let result = json!({
                            "content": [
                                {
                                    "type": "text",
                                    "text": text,
                                }
                            ],
                            "isError": output.is_error,
                        });
                        let resp = json_rpc_ok(req_id, result);
                        let _ = write_frame(&writer_clone, &resp).await;
                    }));
                }
                other => {
                    if let Some(req_id) = id {
                        let err_resp =
                            json_rpc_error(req_id, -32601, format!("Method not found: {other}"));
                        write_frame(&writer, &err_resp).await?;
                    }
                }
            }
        }

        // Wait for any in-flight tool responses to finish writing before shutdown.
        for handle in pending {
            let _ = handle.await;
        }
        self.service.cancel_all();
        Ok(())
    }
}

fn json_rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn json_rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        },
    })
}

async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &Arc<Mutex<W>>,
    payload: &Value,
) -> Result<(), AppError> {
    let mut line = serde_json::to_string(payload)?;
    line.push('\n');
    let mut guard = writer.lock().await;
    guard.write_all(line.as_bytes()).await?;
    guard.flush().await?;
    Ok(())
}

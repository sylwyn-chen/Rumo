use std::sync::Arc;

use serde_json::{json, Value};

use crate::mcp::tools;
use crate::mcp::McpSharedState;

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";

pub const JSONRPC_PARSE_ERROR: i64 = -32700;
pub const JSONRPC_INVALID_REQUEST: i64 = -32600;
pub const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
pub const JSONRPC_INVALID_PARAMS: i64 = -32602;

const MAX_JSONRPC_BATCH_SIZE: usize = 32;

pub async fn handle_jsonrpc_payload(
    state: &Arc<McpSharedState>,
    payload: Value,
) -> Option<Value> {
    match payload {
        Value::Array(items) => {
            if items.is_empty() {
                return Some(jsonrpc_error(
                    Value::Null,
                    JSONRPC_INVALID_REQUEST,
                    "Empty JSON-RPC batch",
                ));
            }
            if items.len() > MAX_JSONRPC_BATCH_SIZE {
                return Some(jsonrpc_error(
                    Value::Null,
                    JSONRPC_INVALID_REQUEST,
                    &format!("JSON-RPC batch size exceeds maximum of {MAX_JSONRPC_BATCH_SIZE}"),
                ));
            }
            let mut responses = Vec::new();
            for item in items {
                if let Some(resp) = handle_single_message(state, item).await {
                    responses.push(resp);
                }
            }
            if responses.is_empty() {
                None
            } else {
                Some(Value::Array(responses))
            }
        }
        other => handle_single_message(state, other).await,
    }
}

async fn handle_single_message(state: &Arc<McpSharedState>, msg: Value) -> Option<Value> {
    let Some(obj) = msg.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            JSONRPC_INVALID_REQUEST,
            "JSON-RPC message must be an object",
        ));
    };

    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        if id.is_some() && (obj.contains_key("result") || obj.contains_key("error")) {
            return None;
        }
        return Some(jsonrpc_error(
            id.unwrap_or(Value::Null),
            JSONRPC_INVALID_REQUEST,
            "Missing or invalid 'method' field",
        ));
    };

    let Some(req_id) = id else {
        tracing::debug!(method, "Received MCP notification");
        return None;
    };

    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    let response = match method {
        "initialize" => handle_initialize(state, req_id, &params),
        "ping" => jsonrpc_result(req_id, json!({})),
        "tools/list" => {
            let snap = state.snapshot();
            let list = tools::list_tools(snap.any_write_enabled());
            jsonrpc_result(req_id, json!({ "tools": list }))
        }
        "tools/call" => handle_tools_call(state, req_id, &params).await,
        "resources/list" => jsonrpc_result(req_id, json!({ "resources": [] })),
        "resources/templates/list" => jsonrpc_result(req_id, json!({ "resourceTemplates": [] })),
        "prompts/list" => jsonrpc_result(req_id, json!({ "prompts": [] })),
        other => jsonrpc_error(
            req_id,
            JSONRPC_METHOD_NOT_FOUND,
            &format!("Method not found: {other}"),
        ),
    };

    Some(response)
}

fn handle_initialize(state: &Arc<McpSharedState>, id: Value, params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL_VERSION);

    let protocol_version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        DEFAULT_PROTOCOL_VERSION
    };

    let snap = state.snapshot();
    let mode_desc = if snap.any_write_enabled() {
        "per-connection read-only / read-write (check list_connections to see which connections allow writes)"
    } else {
        "read-only across all authorized connections"
    };

    let instructions = format!(
        "Rumo local MongoDB MCP server (current mode: {mode_desc}). \
         Start with list_connections to see authorized connections and database scopes, \
         then list_databases / list_collections / get_collection_schema before running queries. \
         Filter, projection, sort, pipeline, and document inputs accept standard JSON, Extended JSON, \
         or MongoDB shell literals such as ObjectId(\"...\"), ISODate(\"...\"), and NumberLong(...)."
    );

    jsonrpc_result(
        id,
        json!({
            "protocolVersion": protocol_version,
            "capabilities": {
                "tools": {
                    "listChanged": false
                }
            },
            "serverInfo": {
                "name": "rumo-mcp",
                "version": env!("CARGO_PKG_VERSION")
            },
            "instructions": instructions
        }),
    )
}

async fn handle_tools_call(state: &Arc<McpSharedState>, id: Value, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return jsonrpc_error(id, JSONRPC_INVALID_PARAMS, "Missing required field 'name'");
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    if !arguments.is_object() {
        return jsonrpc_error(
            id,
            JSONRPC_INVALID_PARAMS,
            "Field 'arguments' must be a JSON object",
        );
    }

    match tools::execute_tool(state, name, &arguments).await {
        tools::ToolDispatchResult::UnknownTool => jsonrpc_error(
            id,
            JSONRPC_INVALID_PARAMS,
            &format!("Unknown tool: {name}"),
        ),
        tools::ToolDispatchResult::Ok(text) => jsonrpc_result(
            id,
            json!({
                "content": [
                    {
                        "type": "text",
                        "text": text
                    }
                ],
                "isError": false
            }),
        ),
        tools::ToolDispatchResult::ToolError(msg) => jsonrpc_result(
            id,
            json!({
                "content": [
                    {
                        "type": "text",
                        "text": msg
                    }
                ],
                "isError": true
            }),
        ),
    }
}

pub fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

pub fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::McpRuntimeSnapshot;

    fn make_state(allow_write: bool) -> Arc<McpSharedState> {
        use crate::config::{ConnectionProfile, McpConnectionScope, McpDatabaseScope};
        let profile = ConnectionProfile {
            id: "c1".into(),
            name: "Dev".into(),
            ..Default::default()
        };
        let snap = McpRuntimeSnapshot {
            scopes: vec![McpConnectionScope {
                connection_id: "c1".into(),
                enabled: true,
                allow_write,
                databases: McpDatabaseScope::All,
            }],
            profiles: vec![profile],
            session_passwords: std::collections::HashMap::new(),
        };
        Arc::new(McpSharedState::new(snap, Arc::new(|_| {})))
    }

    #[tokio::test]
    async fn initialize_negotiates_protocol_version_and_capabilities() {
        let state = make_state(false);
        let resp = handle_jsonrpc_payload(
            &state,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "clientInfo": { "name": "test-client", "version": "1.0" },
                    "capabilities": {}
                }
            }),
        )
        .await
        .expect("initialize must return response");

        assert_eq!(resp["id"], 1);
        assert_eq!(resp["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(resp["result"]["serverInfo"]["name"], "rumo-mcp");
    }

    #[tokio::test]
    async fn notification_returns_none_for_202_accepted() {
        let state = make_state(false);
        let resp = handle_jsonrpc_payload(
            &state,
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
        )
        .await;
        assert!(resp.is_none());
    }

    #[tokio::test]
    async fn tools_list_hides_write_tools_when_read_only() {
        let ro_state = make_state(false);
        let ro_resp = handle_jsonrpc_payload(
            &ro_state,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .await
        .unwrap();
        let ro_names: Vec<&str> = ro_resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(ro_names.len(), 9);
        assert!(ro_names.contains(&"find_documents"));
        assert!(ro_names.contains(&"explain_query"));
        assert!(!ro_names.contains(&"insert_documents"));
        assert!(!ro_names.contains(&"update_documents"));
        assert!(!ro_names.contains(&"delete_documents"));

        let rw_state = make_state(true);
        let rw_resp = handle_jsonrpc_payload(
            &rw_state,
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
        )
        .await
        .unwrap();
        let rw_names: Vec<&str> = rw_resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(rw_names.len(), 12);
        assert!(rw_names.contains(&"insert_documents"));
        assert!(rw_names.contains(&"update_documents"));
        assert!(rw_names.contains(&"delete_documents"));
    }

    #[tokio::test]
    async fn calling_write_tool_in_read_only_mode_is_rejected() {
        let ro_state = make_state(false);
        let resp = handle_jsonrpc_payload(
            &ro_state,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "delete_documents",
                    "arguments": {
                        "database": "app",
                        "collection": "users",
                        "filter": { "_id": 1 }
                    }
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(resp["result"]["isError"], true);
        let msg = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(msg.contains("只读") || msg.contains("read-only"));
    }
}

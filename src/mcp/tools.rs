use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use chrono::Utc;
use mongodb::bson::{doc, Bson, Document};
use serde_json::{json, Value};

use crate::config::{
    ConnectionProfile, ExecutionLogEntry, ExecutionSource, McpConnectionScope, McpDatabaseScope,
};
use crate::logging::sanitize_error_message;
use crate::mcp::{McpRuntimeSnapshot, McpSharedState};
use crate::mongo::model::document_to_pretty_extjson;
use crate::mongo::shell::{parse_mongo_doc, parse_mongo_doc_array, strip_comments};
use crate::mongo::{sample_collection_schema, MongoSession};

const DEFAULT_FIND_LIMIT: i64 = 20;
const MAX_FIND_LIMIT: i64 = 200;
const DEFAULT_AGGREGATE_LIMIT: usize = 100;
const MAX_AGGREGATE_LIMIT: usize = 500;
const DEFAULT_DISTINCT_LIMIT: usize = 200;
const MAX_DISTINCT_LIMIT: usize = 500;
const MAX_INSERT_BATCH: usize = 500;
const MAX_RESPONSE_BYTES: usize = 128 * 1024;
const MCP_QUERY_MAX_TIME: Duration = Duration::from_secs(30);
const MCP_COUNT_MAX_TIME: Duration = Duration::from_secs(10);

pub enum ToolDispatchResult {
    Ok(String),
    ToolError(String),
    UnknownTool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineWriteStage {
    pub stage: &'static str,
    pub target_db: Option<String>,
}

pub fn list_tools(allow_write: bool) -> Vec<Value> {
    let mut tools = vec![
        tool_def(
            "list_connections",
            "List MongoDB connections authorized for MCP in Rumo, including each connection's endpoint summary and allowed database scope.",
            json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "list_databases",
            "List authorized databases for a MongoDB connection. If only one connection is authorized in Rumo, the 'connection' parameter may be omitted.",
            json!({
                "type": "object",
                "properties": {
                    "connection": {
                        "type": "string",
                        "description": "Connection name or ID from list_connections (optional when only one connection is authorized)."
                    }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "list_collections",
            "List collections and views in an authorized database.",
            json!({
                "type": "object",
                "properties": {
                    "connection": {
                        "type": "string",
                        "description": "Connection name or ID (optional when only one connection is authorized)."
                    },
                    "database": {
                        "type": "string",
                        "description": "Authorized database name."
                    }
                },
                "required": ["database"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "get_collection_schema",
            "Sample documents from a collection to infer field paths, BSON types, and frequencies, together with indexes and estimated document count.",
            json!({
                "type": "object",
                "properties": {
                    "connection": {
                        "type": "string",
                        "description": "Connection name or ID (optional when only one connection is authorized)."
                    },
                    "database": {
                        "type": "string",
                        "description": "Authorized database name."
                    },
                    "collection": {
                        "type": "string",
                        "description": "Collection name."
                    }
                },
                "required": ["database", "collection"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "find_documents",
            "Query documents in a collection with optional filter, projection, sort, limit (1..=200, default 20), and skip. Accepts JSON objects, Extended JSON, or MongoDB shell syntax (e.g. ObjectId(...), ISODate(...)).",
            json!({
                "type": "object",
                "properties": {
                    "connection": { "type": "string", "description": "Connection name or ID (optional when only one connection is authorized)." },
                    "database": { "type": "string", "description": "Authorized database name." },
                    "collection": { "type": "string", "description": "Collection name." },
                    "filter": { "description": "MongoDB filter document (JSON object or MongoDB shell string)." },
                    "projection": { "description": "MongoDB projection document (JSON object or string)." },
                    "sort": { "description": "MongoDB sort document (JSON object or string)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Max documents to return (default 20, max 200)." },
                    "skip": { "type": "integer", "minimum": 0, "description": "Number of documents to skip (default 0)." }
                },
                "required": ["database", "collection"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "aggregate",
            "Run a MongoDB aggregation pipeline on a collection. In read-only mode, $out and $merge stages are blocked.",
            json!({
                "type": "object",
                "properties": {
                    "connection": { "type": "string", "description": "Connection name or ID (optional when only one connection is authorized)." },
                    "database": { "type": "string", "description": "Authorized database name." },
                    "collection": { "type": "string", "description": "Collection name." },
                    "pipeline": { "description": "Aggregation pipeline array (JSON array or MongoDB shell string)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Max documents to read from cursor (default 100, max 500)." },
                    "allow_disk_use": { "type": "boolean", "description": "Whether to allow disk use for large aggregations." }
                },
                "required": ["database", "collection", "pipeline"],
                "additionalProperties": false
            }),
            !allow_write,
            allow_write,
        ),
        tool_def(
            "count_documents",
            "Count documents matching a filter in a collection.",
            json!({
                "type": "object",
                "properties": {
                    "connection": { "type": "string", "description": "Connection name or ID (optional when only one connection is authorized)." },
                    "database": { "type": "string", "description": "Authorized database name." },
                    "collection": { "type": "string", "description": "Collection name." },
                    "filter": { "description": "Optional MongoDB filter document (JSON object or string)." }
                },
                "required": ["database", "collection"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "distinct_values",
            "Return distinct values for a field in a collection with optional filter.",
            json!({
                "type": "object",
                "properties": {
                    "connection": { "type": "string", "description": "Connection name or ID (optional when only one connection is authorized)." },
                    "database": { "type": "string", "description": "Authorized database name." },
                    "collection": { "type": "string", "description": "Collection name." },
                    "field": { "type": "string", "description": "Field name or dot-path to get distinct values for." },
                    "filter": { "description": "Optional MongoDB filter document (JSON object or string)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Max distinct values to return (default 200, max 500)." }
                },
                "required": ["database", "collection", "field"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "explain_query",
            "Explain a MongoDB find or aggregate query to inspect index usage and execution plan.",
            json!({
                "type": "object",
                "properties": {
                    "connection": { "type": "string", "description": "Connection name or ID (optional when only one connection is authorized)." },
                    "database": { "type": "string", "description": "Authorized database name." },
                    "collection": { "type": "string", "description": "Collection name." },
                    "operation": { "type": "string", "enum": ["find", "aggregate"], "description": "Query type to explain (default 'find')." },
                    "filter": { "description": "Filter document when operation is 'find'." },
                    "projection": { "description": "Projection document when operation is 'find'." },
                    "sort": { "description": "Sort document when operation is 'find'." },
                    "limit": { "type": "integer", "minimum": 1, "description": "Optional limit when operation is 'find'." },
                    "pipeline": { "description": "Aggregation pipeline when operation is 'aggregate'." },
                    "verbosity": { "type": "string", "enum": ["queryPlanner", "executionStats"], "description": "Explain verbosity (default 'queryPlanner')." }
                },
                "required": ["database", "collection"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
    ];

    if allow_write {
        tools.push(tool_def(
            "insert_documents",
            "Insert one or multiple documents (max 500) into a collection. Requires Allow Write mode in Rumo.",
            json!({
                "type": "object",
                "properties": {
                    "connection": { "type": "string", "description": "Connection name or ID (optional when only one connection is authorized)." },
                    "database": { "type": "string", "description": "Authorized database name." },
                    "collection": { "type": "string", "description": "Collection name." },
                    "documents": { "description": "A single document object or an array of document objects (also accepts MongoDB shell string)." }
                },
                "required": ["database", "collection", "documents"],
                "additionalProperties": false
            }),
            false,
            false,
        ));
        tools.push(tool_def(
            "update_documents",
            "Update one or multiple documents matching a filter using MongoDB update operators ($set, $unset, $inc, etc.). Requires Allow Write mode; updateMany rejects empty filters.",
            json!({
                "type": "object",
                "properties": {
                    "connection": { "type": "string", "description": "Connection name or ID (optional when only one connection is authorized)." },
                    "database": { "type": "string", "description": "Authorized database name." },
                    "collection": { "type": "string", "description": "Collection name." },
                    "filter": { "description": "Filter matching target document(s)." },
                    "update": { "description": "Update operator document (e.g. {\"$set\": {...}})." },
                    "many": { "type": "boolean", "description": "If true, runs updateMany (requires non-empty filter); default false (updateOne)." },
                    "upsert": { "type": "boolean", "description": "If true, inserts a document when no document matches (default false)." }
                },
                "required": ["database", "collection", "filter", "update"],
                "additionalProperties": false
            }),
            false,
            true,
        ));
        tools.push(tool_def(
            "delete_documents",
            "Delete one or multiple documents matching a non-empty filter. Requires Allow Write mode; empty filters are always rejected for safety.",
            json!({
                "type": "object",
                "properties": {
                    "connection": { "type": "string", "description": "Connection name or ID (optional when only one connection is authorized)." },
                    "database": { "type": "string", "description": "Authorized database name." },
                    "collection": { "type": "string", "description": "Collection name." },
                    "filter": { "description": "Non-empty filter matching document(s) to delete." },
                    "many": { "type": "boolean", "description": "If true, runs deleteMany; default false (deleteOne)." }
                },
                "required": ["database", "collection", "filter"],
                "additionalProperties": false
            }),
            false,
            true,
        ));
    }

    tools
}

fn tool_def(
    name: &str,
    description: &str,
    input_schema: Value,
    read_only: bool,
    destructive: bool,
) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": {
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
            "idempotentHint": read_only,
            "openWorldHint": false
        }
    })
}

pub async fn execute_tool(
    state: &Arc<McpSharedState>,
    name: &str,
    args: &Value,
) -> ToolDispatchResult {
    let result = match name {
        "list_connections" => tool_list_connections(state).await,
        "list_databases" => tool_list_databases(state, args).await,
        "list_collections" => tool_list_collections(state, args).await,
        "get_collection_schema" => tool_get_collection_schema(state, args).await,
        "find_documents" => tool_find_documents(state, args).await,
        "aggregate" => tool_aggregate(state, args).await,
        "count_documents" => tool_count_documents(state, args).await,
        "distinct_values" => tool_distinct_values(state, args).await,
        "explain_query" => tool_explain_query(state, args).await,
        "insert_documents" => tool_insert_documents(state, args).await,
        "update_documents" => tool_update_documents(state, args).await,
        "delete_documents" => tool_delete_documents(state, args).await,
        _ => return ToolDispatchResult::UnknownTool,
    };

    match result {
        Ok(text) => ToolDispatchResult::Ok(text),
        Err(err) => ToolDispatchResult::ToolError(sanitize_error_message(&err.to_string())),
    }
}

struct AuthorizedConnection {
    profile: ConnectionProfile,
    scope: McpConnectionScope,
    session_password: Option<String>,
}

fn resolve_authorized_connection(
    snap: &McpRuntimeSnapshot,
    conn_arg: Option<&str>,
) -> Result<AuthorizedConnection> {
    let authorized: Vec<(&ConnectionProfile, &McpConnectionScope)> = snap
        .profiles
        .iter()
        .filter_map(|p| {
            let scope = snap
                .scopes
                .iter()
                .find(|s| s.connection_id == p.id && s.allows_any_database())?;
            Some((p, scope))
        })
        .collect();

    if authorized.is_empty() {
        bail!("当前 Rumo MCP 未授权任何连接，请在 Rumo 的 MCP 配置弹窗中勾选需要开放的连接与数据库");
    }

    let picked = match conn_arg.map(str::trim).filter(|s| !s.is_empty()) {
        None => {
            if authorized.len() == 1 {
                authorized[0]
            } else {
                let names: Vec<&str> = authorized.iter().map(|(p, _)| p.name.as_str()).collect();
                bail!(
                    "当前已授权多个连接，请通过 'connection' 参数指定连接名称或 ID，可选: {}",
                    names.join(", ")
                );
            }
        }
        Some(target) => {
            if let Some(by_id) = authorized.iter().find(|(p, _)| p.id == target) {
                *by_id
            } else {
                let exact_name: Vec<_> = authorized
                    .iter()
                    .filter(|(p, _)| p.name == target)
                    .copied()
                    .collect();
                if exact_name.len() == 1 {
                    exact_name[0]
                } else if exact_name.len() > 1 {
                    let ids: Vec<String> = exact_name
                        .iter()
                        .map(|(p, _)| format!("{} ({})", p.name, p.id))
                        .collect();
                    bail!(
                        "存在多个同名已授权连接「{target}」，请改用 connection ID 精确指定: {}",
                        ids.join(", ")
                    );
                } else {
                    let ci: Vec<_> = authorized
                        .iter()
                        .filter(|(p, _)| p.name.eq_ignore_ascii_case(target))
                        .copied()
                        .collect();
                    if ci.len() == 1 {
                        ci[0]
                    } else if ci.len() > 1 {
                        let ids: Vec<String> = ci
                            .iter()
                            .map(|(p, _)| format!("{} ({})", p.name, p.id))
                            .collect();
                        bail!(
                            "存在多个匹配名称「{target}」的已授权连接，请改用 connection ID 精确指定: {}",
                            ids.join(", ")
                        );
                    } else {
                        let names: Vec<&str> =
                            authorized.iter().map(|(p, _)| p.name.as_str()).collect();
                        bail!(
                            "连接「{target}」未授权或不存在。当前可用连接: {}",
                            names.join(", ")
                        );
                    }
                }
            }
        }
    };

    let (profile, scope) = picked;
    Ok(AuthorizedConnection {
        profile: profile.clone(),
        scope: scope.clone(),
        session_password: snap.session_passwords.get(&profile.id).cloned(),
    })
}

fn ensure_database_allowed(scope: &McpConnectionScope, database: &str) -> Result<()> {
    let db = database.trim();
    if db.is_empty() {
        bail!("参数 'database' 不能为空");
    }
    if !scope.allows_database(db) {
        bail!("数据库「{db}」未在 Rumo MCP 作用域中授权访问");
    }
    Ok(())
}

fn require_non_empty_str<'a>(args: &'a Value, field: &str) -> Result<&'a str> {
    let Some(val) = args.get(field).and_then(Value::as_str) else {
        bail!("缺少必填字符串参数 '{field}'");
    };
    let trimmed = val.trim();
    if trimmed.is_empty() {
        bail!("参数 '{field}' 不能为空");
    }
    Ok(trimmed)
}

fn optional_str<'a>(args: &'a Value, field: &str) -> Option<&'a str> {
    args.get(field).and_then(Value::as_str)
}

fn optional_i64(args: &Value, field: &str) -> Result<Option<i64>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("参数 '{field}' 必须是整数")),
    }
}

fn optional_u64(args: &Value, field: &str) -> Result<Option<u64>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("参数 '{field}' 必须是非负整数")),
    }
}

fn optional_bool(args: &Value, field: &str, default: bool) -> Result<bool> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| anyhow::anyhow!("参数 '{field}' 必须是布尔值")),
    }
}

pub fn parse_doc_arg(
    val: Option<&Value>,
    field_name: &str,
    allow_empty: bool,
) -> Result<Option<Document>> {
    match val {
        None | Some(Value::Null) => {
            if allow_empty {
                Ok(None)
            } else {
                bail!("缺少必填参数 '{field_name}'")
            }
        }
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                if allow_empty {
                    return Ok(None);
                }
                bail!("参数 '{field_name}' 不能为空");
            }
            let stripped = strip_comments(trimmed);
            Ok(Some(parse_mongo_doc(&stripped, field_name)?))
        }
        Some(Value::Object(_)) => {
            let serialized = serde_json::to_string(val.unwrap())?;
            Ok(Some(parse_mongo_doc(&serialized, field_name)?))
        }
        Some(_) => bail!("参数 '{field_name}' 必须是 JSON 对象或 MongoDB 文档字符串"),
    }
}

pub fn parse_doc_array_arg(
    val: Option<&Value>,
    field_name: &str,
    allow_single: bool,
) -> Result<Vec<Document>> {
    match val {
        None | Some(Value::Null) => bail!("缺少必填参数 '{field_name}'"),
        Some(Value::Array(_)) => {
            let serialized = serde_json::to_string(val.unwrap())?;
            parse_mongo_doc_array(&serialized, field_name)
        }
        Some(Value::Object(_)) if allow_single => {
            let serialized = serde_json::to_string(val.unwrap())?;
            Ok(vec![parse_mongo_doc(&serialized, field_name)?])
        }
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                bail!("参数 '{field_name}' 不能为空");
            }
            let stripped = strip_comments(trimmed);
            let st = stripped.trim();
            if st.starts_with('[') {
                parse_mongo_doc_array(st, field_name)
            } else if allow_single && st.starts_with('{') {
                Ok(vec![parse_mongo_doc(st, field_name)?])
            } else {
                bail!("参数 '{field_name}' 必须是文档数组")
            }
        }
        Some(_) => bail!("参数 '{field_name}' 必须是文档数组"),
    }
}

pub fn inspect_pipeline_write_stages(pipeline: &[Document]) -> Vec<PipelineWriteStage> {
    inspect_pipeline_write_stages_depth(pipeline, 0)
}

fn inspect_pipeline_write_stages_depth(
    pipeline: &[Document],
    depth: usize,
) -> Vec<PipelineWriteStage> {
    const MAX_PIPELINE_INSPECT_DEPTH: usize = 64;
    if depth >= MAX_PIPELINE_INSPECT_DEPTH {
        return Vec::new();
    }
    let mut found = Vec::new();
    for stage in pipeline {
        if let Some(out_val) = stage.get("$out") {
            let target_db = match out_val {
                Bson::Document(d) => d.get_str("db").ok().map(ToString::to_string),
                _ => None,
            };
            found.push(PipelineWriteStage {
                stage: "$out",
                target_db,
            });
        }
        if let Some(merge_val) = stage.get("$merge") {
            let target_db = match merge_val {
                Bson::Document(d) => match d.get("into") {
                    Some(Bson::Document(into_doc)) => {
                        into_doc.get_str("db").ok().map(ToString::to_string)
                    }
                    _ => None,
                },
                _ => None,
            };
            found.push(PipelineWriteStage {
                stage: "$merge",
                target_db,
            });
        }
        if let Some(Bson::Document(lookup)) = stage.get("$lookup") {
            if let Some(Bson::Array(sub)) = lookup.get("pipeline") {
                let sub_docs: Vec<Document> = sub
                    .iter()
                    .filter_map(|b| b.as_document().cloned())
                    .collect();
                found.extend(inspect_pipeline_write_stages_depth(&sub_docs, depth + 1));
            }
        }
        if let Some(Bson::Document(union_with)) = stage.get("$unionWith") {
            if let Some(Bson::Array(sub)) = union_with.get("pipeline") {
                let sub_docs: Vec<Document> = sub
                    .iter()
                    .filter_map(|b| b.as_document().cloned())
                    .collect();
                found.extend(inspect_pipeline_write_stages_depth(&sub_docs, depth + 1));
            }
        }
        if let Some(Bson::Document(facet)) = stage.get("$facet") {
            for (_, branch) in facet {
                if let Bson::Array(sub) = branch {
                    let sub_docs: Vec<Document> = sub
                        .iter()
                        .filter_map(|b| b.as_document().cloned())
                        .collect();
                    found.extend(inspect_pipeline_write_stages_depth(&sub_docs, depth + 1));
                }
            }
        }
    }
    found
}

fn validate_pipeline_permissions(
    pipeline: &[Document],
    allow_write: bool,
    scope: &McpConnectionScope,
) -> Result<()> {
    if pipeline.iter().any(|s| s.contains_key("$changeStream")) {
        bail!("MCP 聚合工具不支持长驻流式阶段 $changeStream");
    }

    let write_stages = inspect_pipeline_write_stages(pipeline);
    if write_stages.is_empty() {
        return Ok(());
    }
    if !allow_write {
        let names: Vec<&str> = write_stages.iter().map(|s| s.stage).collect();
        bail!(
            "当前为只读模式（read-only），已拦截包含写阶段的聚合管道: {}",
            names.join(", ")
        );
    }
    for ws in write_stages {
        if let Some(target_db) = ws.target_db {
            if !scope.allows_database(&target_db) {
                bail!(
                    "聚合管道中的 {} 指向未授权数据库「{}」，已拒绝执行",
                    ws.stage,
                    target_db
                );
            }
        }
    }
    Ok(())
}

fn json_values_to_capped_array(values: Vec<Value>, max_bytes: usize) -> (Vec<Value>, bool) {
    let mut out = Vec::with_capacity(values.len());
    let mut total_bytes = 0usize;
    let mut truncated = false;

    for val in values {
        let estimated = serde_json::to_string_pretty(&val)
            .map(|s| s.len() + s.bytes().filter(|&b| b == b'\n').count() * 4 + 8)
            .unwrap_or(64);
        if !out.is_empty() && total_bytes + estimated > max_bytes {
            truncated = true;
            break;
        }
        total_bytes += estimated;
        out.push(val);
    }

    (out, truncated)
}

fn format_json_capped(value: &Value, max_bytes: usize) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    if text.len() <= max_bytes {
        return text;
    }
    let mut cut = max_bytes.min(text.len());
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!(
        "{}\n... [truncated: response exceeded {} KB; narrow projection or limit]",
        &text[..cut],
        max_bytes / 1024
    )
}

fn escape_collection_name(collection: &str) -> String {
    collection.replace('\\', "\\\\").replace('\'', "\\'")
}

fn format_doc_compact(doc: &Document) -> String {
    document_to_pretty_extjson(doc)
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_else(|_| "{}".to_string())
}

#[allow(clippy::too_many_arguments)]
fn log_mcp_operation(
    state: &McpSharedState,
    session: &MongoSession,
    database: &str,
    collection: &str,
    operation: &str,
    statement: String,
    success: bool,
    elapsed_ms: u64,
    result_count: Option<u64>,
    error: Option<String>,
) {
    let entry = ExecutionLogEntry::new(
        Utc::now(),
        session.connection_id.clone(),
        session.connection_name.clone(),
        database.to_string(),
        collection.to_string(),
        operation.to_string(),
        ExecutionSource::Mcp,
        statement,
        success,
        elapsed_ms,
        result_count,
        error,
    );
    state.emit_log(entry);
}


async fn tool_list_connections(state: &Arc<McpSharedState>) -> Result<String> {
    let snap = state.snapshot();
    let mut list = Vec::new();
    for profile in &snap.profiles {
        let Some(scope) = snap
            .scopes
            .iter()
            .find(|s| s.connection_id == profile.id && s.allows_any_database())
        else {
            continue;
        };
        let connected = state.has_session(&profile.id).await;
        let session_pw = snap.session_passwords.get(&profile.id).map(String::as_str);
        let requires_password = !connected && profile.needs_password_prompt(session_pw);
        let db_scope = match &scope.databases {
            McpDatabaseScope::All => json!("all"),
            McpDatabaseScope::Selected(dbs) => json!(dbs),
        };
        list.push(json!({
            "id": profile.id,
            "name": profile.name,
            "endpoint": profile.display_endpoint(),
            "default_database": if profile.default_database.trim().is_empty() {
                Value::Null
            } else {
                json!(profile.default_database.trim())
            },
            "read_only": !scope.allow_write,
            "allow_write": scope.allow_write,
            "database_scope": db_scope,
            "connected": connected,
            "requires_password": requires_password,
        }));
    }

    Ok(format_json_capped(
        &json!({
            "any_write_enabled": snap.any_write_enabled(),
            "connections": list
        }),
        MAX_RESPONSE_BYTES,
    ))
}

async fn tool_list_databases(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;

    let dbs = match session.list_databases().await {
        Ok(list) => list
            .into_iter()
            .filter(|db| auth.scope.allows_database(&db.name))
            .map(|db| {
                json!({
                    "name": db.name,
                    "size_on_disk": db.size_on_disk,
                    "empty": db.empty,
                })
            })
            .collect::<Vec<_>>(),
        Err(err) => {
            if let McpDatabaseScope::Selected(selected) = &auth.scope.databases {
                selected
                    .iter()
                    .map(|name| {
                        json!({
                            "name": name,
                            "size_on_disk": Value::Null,
                            "empty": Value::Null,
                        })
                    })
                    .collect()
            } else {
                return Err(err);
            }
        }
    };

    Ok(format_json_capped(
        &json!({
            "connection": auth.profile.name,
            "connection_id": auth.profile.id,
            "databases": dbs,
        }),
        MAX_RESPONSE_BYTES,
    ))
}

async fn tool_list_collections(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    let database = require_non_empty_str(args, "database")?;
    ensure_database_allowed(&auth.scope, database)?;

    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;
    let colls = session.list_collections(database).await?;
    let items: Vec<Value> = colls
        .into_iter()
        .map(|c| json!({ "name": c.name, "type": c.collection_type }))
        .collect();

    Ok(format_json_capped(
        &json!({
            "connection": auth.profile.name,
            "database": database,
            "collections": items,
        }),
        MAX_RESPONSE_BYTES,
    ))
}

async fn tool_get_collection_schema(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    let database = require_non_empty_str(args, "database")?;
    let collection = require_non_empty_str(args, "collection")?;
    ensure_database_allowed(&auth.scope, database)?;

    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;

    let start = Instant::now();
    let schema = sample_collection_schema(&session.client, database, collection).await?;
    let coll = session.client.database(database).collection::<Document>(collection);
    let estimated_count = coll.estimated_document_count().await.ok();

    let mut indexes = Vec::new();
    if let Ok(mut idx_cursor) = coll.list_indexes().await {
        while let Ok(true) = idx_cursor.advance().await {
            if let Ok(model) = idx_cursor.deserialize_current() {
                let name = model
                    .options
                    .as_ref()
                    .and_then(|o| o.name.clone())
                    .unwrap_or_default();
                let unique = model
                    .options
                    .as_ref()
                    .and_then(|o| o.unique)
                    .unwrap_or(false);
                let sparse = model
                    .options
                    .as_ref()
                    .and_then(|o| o.sparse)
                    .unwrap_or(false);
                let expire_after_secs = model
                    .options
                    .as_ref()
                    .and_then(|o| o.expire_after)
                    .map(|d| d.as_secs());
                indexes.push(json!({
                    "name": name,
                    "keys": Bson::Document(model.keys).into_relaxed_extjson(),
                    "unique": unique,
                    "sparse": sparse,
                    "expire_after_seconds": expire_after_secs,
                }));
            }
        }
    }

    let fields: Vec<Value> = schema
        .fields()
        .iter()
        .map(|f| {
            json!({
                "path": f.path,
                "type": f.type_summary,
                "frequency": f.frequency,
                "depth": f.depth,
            })
        })
        .collect();

    let elapsed_ms = start.elapsed().as_millis() as u64;
    let esc = escape_collection_name(collection);
    log_mcp_operation(
        state,
        &session,
        database,
        collection,
        "schema",
        format!("db.getCollection('{esc}').find({{}}).limit(30) // MCP schema & indexes"),
        true,
        elapsed_ms,
        Some(fields.len() as u64),
        None,
    );

    Ok(format_json_capped(
        &json!({
            "connection": auth.profile.name,
            "database": database,
            "collection": collection,
            "estimated_document_count": estimated_count,
            "field_count": fields.len(),
            "fields": fields,
            "indexes": indexes,
        }),
        MAX_RESPONSE_BYTES,
    ))
}

async fn tool_find_documents(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    let database = require_non_empty_str(args, "database")?;
    let collection = require_non_empty_str(args, "collection")?;
    ensure_database_allowed(&auth.scope, database)?;

    let filter = parse_doc_arg(args.get("filter"), "filter", true)?.unwrap_or_default();
    let projection = parse_doc_arg(args.get("projection"), "projection", true)?;
    let sort = parse_doc_arg(args.get("sort"), "sort", true)?;
    let limit = optional_i64(args, "limit")?
        .unwrap_or(DEFAULT_FIND_LIMIT)
        .clamp(1, MAX_FIND_LIMIT);
    let skip = optional_u64(args, "skip")?.unwrap_or(0);

    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;

    let esc = escape_collection_name(collection);
    let mut stmt = format!(
        "db.getCollection('{esc}').find({})",
        format_doc_compact(&filter)
    );
    if let Some(proj) = &projection {
        stmt.push_str(&format!(".projection({})", format_doc_compact(proj)));
    }
    if let Some(s) = &sort {
        stmt.push_str(&format!(".sort({})", format_doc_compact(s)));
    }
    if skip > 0 {
        stmt.push_str(&format!(".skip({skip})"));
    }
    stmt.push_str(&format!(".limit({limit})"));

    let coll = session.client.database(database).collection::<Document>(collection);
    let start = Instant::now();

    let mut action = coll
        .find(filter.clone())
        .limit(limit)
        .skip(skip)
        .max_time(MCP_QUERY_MAX_TIME);
    if let Some(proj) = projection {
        action = action.projection(proj);
    }
    if let Some(s) = sort {
        action = action.sort(s);
    }

    let cursor_res = action.await;
    let mut cursor = match cursor_res {
        Ok(c) => c,
        Err(e) => {
            let err_msg = sanitize_error_message(&e.to_string());
            log_mcp_operation(
                state,
                &session,
                database,
                collection,
                "find",
                stmt,
                false,
                start.elapsed().as_millis() as u64,
                None,
                Some(err_msg.clone()),
            );
            bail!("查询 `{database}.{collection}` 失败: {err_msg}");
        }
    };

    let budget = MAX_RESPONSE_BYTES.saturating_sub(2048);
    let mut json_docs = Vec::new();
    let mut fetched: usize = 0;
    let mut total_bytes = 0usize;
    let mut truncated = false;
    while cursor
        .advance()
        .await
        .map_err(|e| anyhow::anyhow!("读取查询结果失败: {}", sanitize_error_message(&e.to_string())))?
    {
        let doc = cursor.deserialize_current()?;
        fetched += 1;
        let val = Bson::Document(doc).into_relaxed_extjson();
        let estimated = serde_json::to_string_pretty(&val)
            .map(|s| s.len() + s.bytes().filter(|&b| b == b'\n').count() * 4 + 8)
            .unwrap_or(64);
        if !json_docs.is_empty() && total_bytes + estimated > budget {
            truncated = true;
            break;
        }
        total_bytes += estimated;
        json_docs.push(val);
    }

    let elapsed_ms = start.elapsed().as_millis() as u64;
    let total_count = if filter.is_empty() {
        coll.estimated_document_count()
            .max_time(MCP_COUNT_MAX_TIME)
            .await
            .ok()
    } else {
        coll.count_documents(filter)
            .max_time(MCP_COUNT_MAX_TIME)
            .await
            .ok()
    };

    log_mcp_operation(
        state,
        &session,
        database,
        collection,
        "find",
        stmt,
        true,
        elapsed_ms,
        Some(json_docs.len() as u64),
        None,
    );

    Ok(format_json_capped(
        &json!({
            "connection": auth.profile.name,
            "database": database,
            "collection": collection,
            "returned": json_docs.len(),
            "fetched": fetched,
            "total_count": total_count,
            "skip": skip,
            "limit": limit,
            "elapsed_ms": elapsed_ms,
            "truncated": truncated,
            "documents": json_docs,
        }),
        MAX_RESPONSE_BYTES,
    ))
}

async fn tool_aggregate(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    let database = require_non_empty_str(args, "database")?;
    let collection = require_non_empty_str(args, "collection")?;
    ensure_database_allowed(&auth.scope, database)?;

    let pipeline = parse_doc_array_arg(args.get("pipeline"), "pipeline", false)?;
    validate_pipeline_permissions(&pipeline, auth.scope.allow_write, &auth.scope)?;

    let limit = optional_u64(args, "limit")?
        .map(|n| n as usize)
        .unwrap_or(DEFAULT_AGGREGATE_LIMIT)
        .clamp(1, MAX_AGGREGATE_LIMIT);
    let allow_disk_use = optional_bool(args, "allow_disk_use", false)?;

    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;

    let esc = escape_collection_name(collection);
    let stages_str: Vec<String> = pipeline.iter().map(format_doc_compact).collect();
    let stmt = format!(
        "db.getCollection('{esc}').aggregate([{}])",
        stages_str.join(", ")
    );

    let coll = session.client.database(database).collection::<Document>(collection);
    let start = Instant::now();
    let mut action = coll.aggregate(pipeline).max_time(MCP_QUERY_MAX_TIME);
    if allow_disk_use {
        action = action.allow_disk_use(true);
    }

    let mut cursor = match action.await {
        Ok(c) => c,
        Err(e) => {
            let err_msg = sanitize_error_message(&e.to_string());
            log_mcp_operation(
                state,
                &session,
                database,
                collection,
                "aggregate",
                stmt,
                false,
                start.elapsed().as_millis() as u64,
                None,
                Some(err_msg.clone()),
            );
            bail!("聚合查询 `{database}.{collection}` 失败: {err_msg}");
        }
    };

    let budget = MAX_RESPONSE_BYTES.saturating_sub(2048);
    let mut json_docs = Vec::new();
    let mut total_bytes = 0usize;
    let mut has_more = false;
    let mut size_truncated = false;
    while cursor
        .advance()
        .await
        .map_err(|e| anyhow::anyhow!("读取聚合结果失败: {}", sanitize_error_message(&e.to_string())))?
    {
        if json_docs.len() >= limit {
            has_more = true;
            break;
        }
        let doc = cursor.deserialize_current()?;
        let val = Bson::Document(doc).into_relaxed_extjson();
        let estimated = serde_json::to_string_pretty(&val)
            .map(|s| s.len() + s.bytes().filter(|&b| b == b'\n').count() * 4 + 8)
            .unwrap_or(64);
        if !json_docs.is_empty() && total_bytes + estimated > budget {
            size_truncated = true;
            break;
        }
        total_bytes += estimated;
        json_docs.push(val);
    }

    let elapsed_ms = start.elapsed().as_millis() as u64;
    log_mcp_operation(
        state,
        &session,
        database,
        collection,
        "aggregate",
        stmt,
        true,
        elapsed_ms,
        Some(json_docs.len() as u64),
        None,
    );

    Ok(format_json_capped(
        &json!({
            "connection": auth.profile.name,
            "database": database,
            "collection": collection,
            "returned": json_docs.len(),
            "limit": limit,
            "has_more": has_more,
            "truncated": size_truncated || has_more,
            "elapsed_ms": elapsed_ms,
            "documents": json_docs,
        }),
        MAX_RESPONSE_BYTES,
    ))
}

async fn tool_count_documents(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    let database = require_non_empty_str(args, "database")?;
    let collection = require_non_empty_str(args, "collection")?;
    ensure_database_allowed(&auth.scope, database)?;

    let filter = parse_doc_arg(args.get("filter"), "filter", true)?.unwrap_or_default();
    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;

    let esc = escape_collection_name(collection);
    let stmt = format!(
        "db.getCollection('{esc}').countDocuments({})",
        format_doc_compact(&filter)
    );

    let coll = session.client.database(database).collection::<Document>(collection);
    let start = Instant::now();
    let count = match coll.count_documents(filter).max_time(MCP_QUERY_MAX_TIME).await {
        Ok(c) => c,
        Err(e) => {
            let err_msg = sanitize_error_message(&e.to_string());
            log_mcp_operation(
                state,
                &session,
                database,
                collection,
                "countDocuments",
                stmt,
                false,
                start.elapsed().as_millis() as u64,
                None,
                Some(err_msg.clone()),
            );
            bail!("countDocuments 失败: {err_msg}");
        }
    };

    let elapsed_ms = start.elapsed().as_millis() as u64;
    log_mcp_operation(
        state,
        &session,
        database,
        collection,
        "countDocuments",
        stmt,
        true,
        elapsed_ms,
        Some(count),
        None,
    );

    Ok(format_json_capped(
        &json!({
            "connection": auth.profile.name,
            "database": database,
            "collection": collection,
            "count": count,
            "elapsed_ms": elapsed_ms,
        }),
        MAX_RESPONSE_BYTES,
    ))
}

async fn tool_distinct_values(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    let database = require_non_empty_str(args, "database")?;
    let collection = require_non_empty_str(args, "collection")?;
    let field = require_non_empty_str(args, "field")?;
    ensure_database_allowed(&auth.scope, database)?;

    let filter = parse_doc_arg(args.get("filter"), "filter", true)?.unwrap_or_default();
    let limit = optional_u64(args, "limit")?
        .map(|n| n as usize)
        .unwrap_or(DEFAULT_DISTINCT_LIMIT)
        .clamp(1, MAX_DISTINCT_LIMIT);

    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;

    let esc = escape_collection_name(collection);
    let field_esc = escape_collection_name(field);
    let stmt = format!(
        "db.getCollection('{esc}').distinct('{field_esc}', {})",
        format_doc_compact(&filter)
    );

    let coll = session.client.database(database).collection::<Document>(collection);
    let start = Instant::now();
    let values = match coll.distinct(field, filter).max_time(MCP_QUERY_MAX_TIME).await {
        Ok(v) => v,
        Err(e) => {
            let err_msg = sanitize_error_message(&e.to_string());
            log_mcp_operation(
                state,
                &session,
                database,
                collection,
                "distinct",
                stmt,
                false,
                start.elapsed().as_millis() as u64,
                None,
                Some(err_msg.clone()),
            );
            bail!("distinct 失败: {err_msg}");
        }
    };

    let elapsed_ms = start.elapsed().as_millis() as u64;
    let total_count = values.len();
    let raw_values: Vec<Value> = values
        .into_iter()
        .take(limit)
        .map(Bson::into_relaxed_extjson)
        .collect();
    let (json_values, size_truncated) =
        json_values_to_capped_array(raw_values, MAX_RESPONSE_BYTES.saturating_sub(2048));
    let truncated = total_count > limit || size_truncated;

    log_mcp_operation(
        state,
        &session,
        database,
        collection,
        "distinct",
        stmt,
        true,
        elapsed_ms,
        Some(total_count as u64),
        None,
    );

    Ok(format_json_capped(
        &json!({
            "connection": auth.profile.name,
            "database": database,
            "collection": collection,
            "field": field,
            "total_distinct_count": total_count,
            "returned": json_values.len(),
            "truncated": truncated,
            "elapsed_ms": elapsed_ms,
            "values": json_values,
        }),
        MAX_RESPONSE_BYTES,
    ))
}

async fn tool_explain_query(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    let database = require_non_empty_str(args, "database")?;
    let collection = require_non_empty_str(args, "collection")?;
    ensure_database_allowed(&auth.scope, database)?;

    let operation = optional_str(args, "operation")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("find");
    let verbosity = match optional_str(args, "verbosity")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("queryPlanner")
    {
        "queryPlanner" => "queryPlanner",
        "executionStats" => "executionStats",
        other => bail!("verbosity 仅支持 'queryPlanner' 或 'executionStats'，收到: {other}"),
    };

    let esc = escape_collection_name(collection);
    let (explain_target, stmt) = match operation {
        "find" => {
            let filter = parse_doc_arg(args.get("filter"), "filter", true)?.unwrap_or_default();
            let projection = parse_doc_arg(args.get("projection"), "projection", true)?;
            let sort = parse_doc_arg(args.get("sort"), "sort", true)?;
            let limit = optional_i64(args, "limit")?;

            let mut cmd = doc! {
                "find": collection,
                "filter": filter.clone(),
            };
            if let Some(proj) = &projection {
                cmd.insert("projection", proj.clone());
            }
            if let Some(s) = &sort {
                cmd.insert("sort", s.clone());
            }
            if let Some(lim) = limit {
                if lim <= 0 {
                    bail!("参数 'limit' 必须大于 0");
                }
                cmd.insert("limit", lim);
            }
            let stmt = format!(
                "db.getCollection('{esc}').find({}).explain('{verbosity}')",
                format_doc_compact(&filter)
            );
            (cmd, stmt)
        }
        "aggregate" => {
            let pipeline = parse_doc_array_arg(args.get("pipeline"), "pipeline", false)?;
            validate_pipeline_permissions(&pipeline, false, &auth.scope)?;
            let stages_bson: Vec<Bson> = pipeline.iter().cloned().map(Bson::Document).collect();
            let stages_str: Vec<String> = pipeline.iter().map(format_doc_compact).collect();
            let cmd = doc! {
                "aggregate": collection,
                "pipeline": stages_bson,
                "cursor": {},
            };
            let stmt = format!(
                "db.getCollection('{esc}').explain('{verbosity}').aggregate([{}])",
                stages_str.join(", ")
            );
            (cmd, stmt)
        }
        other => bail!("explain_query 仅支持 operation = 'find' 或 'aggregate'，收到: {other}"),
    };

    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;

    let start = Instant::now();
    let explain_doc = match session
        .client
        .database(database)
        .run_command(doc! {
            "explain": explain_target,
            "verbosity": verbosity,
            "maxTimeMS": MCP_QUERY_MAX_TIME.as_millis() as i64,
        })
        .await
    {
        Ok(d) => d,
        Err(e) => {
            let err_msg = sanitize_error_message(&e.to_string());
            log_mcp_operation(
                state,
                &session,
                database,
                collection,
                "explain",
                stmt,
                false,
                start.elapsed().as_millis() as u64,
                None,
                Some(err_msg.clone()),
            );
            bail!("explain 失败: {err_msg}");
        }
    };

    let elapsed_ms = start.elapsed().as_millis() as u64;
    log_mcp_operation(
        state,
        &session,
        database,
        collection,
        "explain",
        stmt,
        true,
        elapsed_ms,
        None,
        None,
    );

    let explain_json = Bson::Document(explain_doc).into_relaxed_extjson();
    let winning_plan = explain_json
        .get("queryPlanner")
        .and_then(|qp| qp.get("winningPlan"))
        .cloned()
        .unwrap_or(Value::Null);
    let execution_stats = explain_json
        .get("executionStats")
        .cloned()
        .unwrap_or(Value::Null);

    Ok(format_json_capped(
        &json!({
            "connection": auth.profile.name,
            "database": database,
            "collection": collection,
            "operation": operation,
            "verbosity": verbosity,
            "elapsed_ms": elapsed_ms,
            "winning_plan": winning_plan,
            "execution_stats": execution_stats,
            "raw_explain": explain_json,
        }),
        MAX_RESPONSE_BYTES,
    ))
}

async fn tool_insert_documents(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    if !auth.scope.allow_write {
        bail!(
            "连接「{}」当前为只读模式（read-only），不允许执行 insert_documents。请在 Rumo 的 MCP 配置中将该连接切换为「可写」。",
            auth.profile.name
        );
    }
    let database = require_non_empty_str(args, "database")?;
    let collection = require_non_empty_str(args, "collection")?;
    ensure_database_allowed(&auth.scope, database)?;

    let docs = parse_doc_array_arg(args.get("documents"), "documents", true)?;
    if docs.is_empty() {
        bail!("documents 不能为空数组");
    }
    if docs.len() > MAX_INSERT_BATCH {
        bail!("单次最多插入 {MAX_INSERT_BATCH} 条文档，当前收到 {} 条", docs.len());
    }

    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;
    let coll = session.client.database(database).collection::<Document>(collection);
    let esc = escape_collection_name(collection);
    let start = Instant::now();

    if docs.len() == 1 {
        let doc_item = docs.into_iter().next().unwrap();
        let stmt = format!(
            "db.getCollection('{esc}').insertOne({})",
            format_doc_compact(&doc_item)
        );
        match coll.insert_one(doc_item).await {
            Ok(res) => {
                let elapsed_ms = start.elapsed().as_millis() as u64;
                log_mcp_operation(
                    state,
                    &session,
                    database,
                    collection,
                    "insertOne",
                    stmt,
                    true,
                    elapsed_ms,
                    Some(1),
                    None,
                );
                Ok(format_json_capped(
                    &json!({
                        "acknowledged": true,
                        "inserted_count": 1,
                        "inserted_ids": [res.inserted_id.into_relaxed_extjson()],
                        "elapsed_ms": elapsed_ms,
                    }),
                    MAX_RESPONSE_BYTES,
                ))
            }
            Err(e) => {
                let err_msg = sanitize_error_message(&e.to_string());
                log_mcp_operation(
                    state,
                    &session,
                    database,
                    collection,
                    "insertOne",
                    stmt,
                    false,
                    start.elapsed().as_millis() as u64,
                    None,
                    Some(err_msg.clone()),
                );
                bail!("insertOne 失败: {err_msg}");
            }
        }
    } else {
        let count = docs.len();
        let stmt = format!(
            "db.getCollection('{esc}').insertMany([/* {count} documents */])"
        );
        match coll.insert_many(docs).await {
            Ok(res) => {
                let elapsed_ms = start.elapsed().as_millis() as u64;
                let inserted_count = res.inserted_ids.len() as u64;
                let mut pairs: Vec<(usize, Value)> = res
                    .inserted_ids
                    .into_iter()
                    .map(|(idx, id)| (idx, id.into_relaxed_extjson()))
                    .collect();
                pairs.sort_by_key(|(idx, _)| *idx);
                let ids: Vec<Value> = pairs.into_iter().map(|(_, v)| v).collect();

                log_mcp_operation(
                    state,
                    &session,
                    database,
                    collection,
                    "insertMany",
                    stmt,
                    true,
                    elapsed_ms,
                    Some(inserted_count),
                    None,
                );
                Ok(format_json_capped(
                    &json!({
                        "acknowledged": true,
                        "inserted_count": inserted_count,
                        "inserted_ids": ids,
                        "elapsed_ms": elapsed_ms,
                    }),
                    MAX_RESPONSE_BYTES,
                ))
            }
            Err(e) => {
                let err_msg = sanitize_error_message(&e.to_string());
                log_mcp_operation(
                    state,
                    &session,
                    database,
                    collection,
                    "insertMany",
                    stmt,
                    false,
                    start.elapsed().as_millis() as u64,
                    None,
                    Some(err_msg.clone()),
                );
                bail!("insertMany 失败: {err_msg}");
            }
        }
    }
}

async fn tool_update_documents(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    if !auth.scope.allow_write {
        bail!(
            "连接「{}」当前为只读模式（read-only），不允许执行 update_documents。请在 Rumo 的 MCP 配置中将该连接切换为「可写」。",
            auth.profile.name
        );
    }
    let database = require_non_empty_str(args, "database")?;
    let collection = require_non_empty_str(args, "collection")?;
    ensure_database_allowed(&auth.scope, database)?;

    let filter = parse_doc_arg(args.get("filter"), "filter", false)?.unwrap_or_default();
    let update = parse_doc_arg(args.get("update"), "update", false)?.unwrap_or_default();
    let many = optional_bool(args, "many", false)?;
    let upsert = optional_bool(args, "upsert", false)?;

    if many && filter.is_empty() {
        bail!("出于安全限制，禁止对空过滤条件 {{}} 执行 updateMany；请提供明确的 filter 条件");
    }
    if update.is_empty() || !update.keys().all(|k| k.starts_with('$')) {
        bail!("参数 'update' 必须使用 MongoDB 更新操作符（例如 {{\"$set\": {{...}}}}）");
    }

    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;
    let coll = session.client.database(database).collection::<Document>(collection);
    let esc = escape_collection_name(collection);
    let op = if many { "updateMany" } else { "updateOne" };
    let stmt = if upsert {
        format!(
            "db.getCollection('{esc}').{op}({}, {}, {{ upsert: true }})",
            format_doc_compact(&filter),
            format_doc_compact(&update)
        )
    } else {
        format!(
            "db.getCollection('{esc}').{op}({}, {})",
            format_doc_compact(&filter),
            format_doc_compact(&update)
        )
    };

    let start = Instant::now();
    let res = if many {
        coll.update_many(filter, update).upsert(upsert).await
    } else {
        coll.update_one(filter, update).upsert(upsert).await
    };

    match res {
        Ok(r) => {
            let elapsed_ms = start.elapsed().as_millis() as u64;
            log_mcp_operation(
                state,
                &session,
                database,
                collection,
                op,
                stmt,
                true,
                elapsed_ms,
                Some(r.modified_count),
                None,
            );
            Ok(format_json_capped(
                &json!({
                    "acknowledged": true,
                    "operation": op,
                    "matched_count": r.matched_count,
                    "modified_count": r.modified_count,
                    "upserted_id": r.upserted_id.map(Bson::into_relaxed_extjson).unwrap_or(Value::Null),
                    "elapsed_ms": elapsed_ms,
                }),
                MAX_RESPONSE_BYTES,
            ))
        }
        Err(e) => {
            let err_msg = sanitize_error_message(&e.to_string());
            log_mcp_operation(
                state,
                &session,
                database,
                collection,
                op,
                stmt,
                false,
                start.elapsed().as_millis() as u64,
                None,
                Some(err_msg.clone()),
            );
            bail!("{op} 失败: {err_msg}");
        }
    }
}

async fn tool_delete_documents(state: &Arc<McpSharedState>, args: &Value) -> Result<String> {
    let snap = state.snapshot();
    let auth = resolve_authorized_connection(&snap, optional_str(args, "connection"))?;
    if !auth.scope.allow_write {
        bail!(
            "连接「{}」当前为只读模式（read-only），不允许执行 delete_documents。请在 Rumo 的 MCP 配置中将该连接切换为「可写」。",
            auth.profile.name
        );
    }
    let database = require_non_empty_str(args, "database")?;
    let collection = require_non_empty_str(args, "collection")?;
    ensure_database_allowed(&auth.scope, database)?;

    let filter = parse_doc_arg(args.get("filter"), "filter", false)?.unwrap_or_default();
    let many = optional_bool(args, "many", false)?;

    if filter.is_empty() {
        bail!("出于安全限制，delete_documents 禁止传入空过滤条件 {{}}；请提供明确的删除条件");
    }

    let session = state
        .get_or_connect_session(&auth.profile, auth.session_password.as_deref())
        .await?;
    let coll = session.client.database(database).collection::<Document>(collection);
    let esc = escape_collection_name(collection);
    let op = if many { "deleteMany" } else { "deleteOne" };
    let stmt = format!(
        "db.getCollection('{esc}').{op}({})",
        format_doc_compact(&filter)
    );

    let start = Instant::now();
    let res = if many {
        coll.delete_many(filter).await
    } else {
        coll.delete_one(filter).await
    };

    match res {
        Ok(r) => {
            let elapsed_ms = start.elapsed().as_millis() as u64;
            log_mcp_operation(
                state,
                &session,
                database,
                collection,
                op,
                stmt,
                true,
                elapsed_ms,
                Some(r.deleted_count),
                None,
            );
            Ok(format_json_capped(
                &json!({
                    "acknowledged": true,
                    "operation": op,
                    "deleted_count": r.deleted_count,
                    "elapsed_ms": elapsed_ms,
                }),
                MAX_RESPONSE_BYTES,
            ))
        }
        Err(e) => {
            let err_msg = sanitize_error_message(&e.to_string());
            log_mcp_operation(
                state,
                &session,
                database,
                collection,
                op,
                stmt,
                false,
                start.elapsed().as_millis() as u64,
                None,
                Some(err_msg.clone()),
            );
            bail!("{op} 失败: {err_msg}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot(allow_write: bool) -> McpRuntimeSnapshot {
        let p1 = ConnectionProfile {
            id: "c1".into(),
            name: "Local Dev".into(),
            host: "127.0.0.1".into(),
            port: 27017,
            password: Some("secret_pw".into()),
            remember_password: true,
            ..Default::default()
        };
        let p2 = ConnectionProfile {
            id: "c2".into(),
            name: "Prod".into(),
            host: "prod.internal".into(),
            port: 27017,
            ..Default::default()
        };
        McpRuntimeSnapshot {
            scopes: vec![McpConnectionScope {
                connection_id: "c1".into(),
                enabled: true,
                allow_write,
                databases: McpDatabaseScope::Selected(vec!["shop".into()]),
            }],
            profiles: vec![p1, p2],
            session_passwords: std::collections::HashMap::new(),
        }
    }

    #[tokio::test]
    async fn list_connections_only_exposes_authorized_and_redacts_secrets() {
        let state = Arc::new(McpSharedState::new(
            sample_snapshot(false),
            Arc::new(|_| {}),
        ));
        let text = tool_list_connections(&state).await.unwrap();
        assert!(text.contains("Local Dev"));
        assert!(!text.contains("Prod"));
        assert!(!text.contains("secret_pw"));
        assert!(text.contains("\"shop\""));
    }

    #[test]
    fn scope_blocks_unauthorized_connection_and_database() {
        let snap = sample_snapshot(false);
        let auth = resolve_authorized_connection(&snap, None).unwrap();
        assert_eq!(auth.profile.id, "c1");
        assert!(ensure_database_allowed(&auth.scope, "shop").is_ok());
        assert!(ensure_database_allowed(&auth.scope, "admin").is_err());

        assert!(resolve_authorized_connection(&snap, Some("Prod")).is_err());
    }

    #[test]
    fn pipeline_inspector_catches_top_level_and_nested_write_stages() {
        let p_out = vec![doc! { "$match": {} }, doc! { "$out": { "db": "other", "coll": "x" } }];
        let stages = inspect_pipeline_write_stages(&p_out);
        assert_eq!(stages.len(), 1);
        assert_eq!(stages[0].stage, "$out");
        assert_eq!(stages[0].target_db.as_deref(), Some("other"));

        let scope = McpConnectionScope {
            connection_id: "c1".into(),
            enabled: true,
            allow_write: false,
            databases: McpDatabaseScope::Selected(vec!["shop".into()]),
        };
        assert!(validate_pipeline_permissions(&p_out, false, &scope).is_err());
        assert!(validate_pipeline_permissions(&p_out, true, &scope).is_err());

        let p_ok = vec![doc! { "$merge": { "into": { "db": "shop", "coll": "summary" } } }];
        assert!(validate_pipeline_permissions(&p_ok, true, &scope).is_ok());

        let p_nested = vec![doc! { "$facet": { "a": [{ "$merge": "target" }] } }];
        assert!(validate_pipeline_permissions(&p_nested, false, &scope).is_err());
    }

    #[test]
    fn parse_doc_arg_supports_json_object_and_mongo_shell_literals() {
        let obj_val = json!({ "status": "active", "age": { "$gt": 18 } });
        let d1 = parse_doc_arg(Some(&obj_val), "filter", false)
            .unwrap()
            .unwrap();
        assert_eq!(d1.get_str("status").unwrap(), "active");

        let shell_val = json!("{ _id: ObjectId('507f1f77bcf86cd799439011'), count: NumberLong(42) }");
        let d2 = parse_doc_arg(Some(&shell_val), "filter", false)
            .unwrap()
            .unwrap();
        assert!(matches!(d2.get("_id"), Some(Bson::ObjectId(_))));
        assert!(matches!(d2.get("count"), Some(Bson::Int64(42))));
    }

    #[tokio::test]
    async fn delete_and_update_many_reject_empty_filter_even_in_write_mode() {
        let state = Arc::new(McpSharedState::new(
            sample_snapshot(true),
            Arc::new(|_| {}),
        ));
        let del_err = tool_delete_documents(
            &state,
            &json!({
                "database": "shop",
                "collection": "orders",
                "filter": {},
                "many": true
            }),
        )
        .await
        .unwrap_err();
        assert!(del_err.to_string().contains("空过滤条件"));

        let upd_err = tool_update_documents(
            &state,
            &json!({
                "database": "shop",
                "collection": "orders",
                "filter": {},
                "update": { "$set": { "x": 1 } },
                "many": true
            }),
        )
        .await
        .unwrap_err();
        assert!(upd_err.to_string().contains("空过滤条件"));
    }

    #[tokio::test]
    async fn per_connection_write_permission_isolates_read_only_and_writable_connections() {
        let mut snap = sample_snapshot(true);
        snap.scopes.push(McpConnectionScope {
            connection_id: "c2".into(),
            enabled: true,
            allow_write: false,
            databases: McpDatabaseScope::All,
        });
        let state = Arc::new(McpSharedState::new(snap, Arc::new(|_| {})));

        let prod_err = tool_delete_documents(
            &state,
            &json!({
                "connection": "Prod",
                "database": "shop",
                "collection": "orders",
                "filter": { "_id": 1 }
            }),
        )
        .await
        .unwrap_err();
        assert!(prod_err.to_string().contains("Prod"));
        assert!(prod_err.to_string().contains("只读"));

        let dev_err = tool_delete_documents(
            &state,
            &json!({
                "connection": "Local Dev",
                "database": "shop",
                "collection": "orders",
                "filter": {}
            }),
        )
        .await
        .unwrap_err();
        assert!(dev_err.to_string().contains("空过滤条件"));
    }

    #[test]
    fn duplicate_connection_names_require_id_and_change_stream_is_blocked() {
        let mut snap = sample_snapshot(true);
        snap.profiles[1].name = "Local Dev".into();
        snap.scopes.push(McpConnectionScope {
            connection_id: "c2".into(),
            enabled: true,
            allow_write: false,
            databases: McpDatabaseScope::All,
        });

        let ambig = resolve_authorized_connection(&snap, Some("Local Dev"));
        assert!(ambig.is_err());
        assert!(ambig.err().unwrap().to_string().contains("同名"));
        let by_id = resolve_authorized_connection(&snap, Some("c2")).unwrap();
        assert_eq!(by_id.profile.id, "c2");

        let cs_err = validate_pipeline_permissions(
            &[doc! { "$changeStream": {} }],
            true,
            &snap.scopes[0],
        )
        .unwrap_err();
        assert!(cs_err.to_string().contains("$changeStream"));

        let rw_tools = list_tools(true);
        let agg_tool = rw_tools.iter().find(|t| t["name"] == "aggregate").unwrap();
        assert_eq!(agg_tool["annotations"]["readOnlyHint"], false);
        assert_eq!(agg_tool["annotations"]["destructiveHint"], true);

        let upd_tool = rw_tools
            .iter()
            .find(|t| t["name"] == "update_documents")
            .unwrap();
        assert_eq!(upd_tool["annotations"]["destructiveHint"], true);
    }
}

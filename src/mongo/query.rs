use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use mongodb::bson::{doc, Bson, Document};
use mongodb::Client;

use crate::logging::sanitize_error_message;
use crate::mongo::model::{DocumentItem, QueryResult, ShellQueryRequest};
use crate::mongo::shell::{parse_shell_statement, ShellCommand};

pub const MIN_LIMIT: i64 = 1;
pub const MAX_LIMIT: i64 = 1000;
pub const DEFAULT_LIMIT: i64 = 50;
const MAX_AGGREGATE_DOCS: usize = 1000;
const FIND_COUNT_MAX_TIME: Duration = Duration::from_secs(5);

pub fn parse_json_object_to_doc(
    input: &str,
    field_name: &str,
    allow_empty: bool,
) -> Result<Option<Document>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        if allow_empty {
            return Ok(None);
        }
        bail!("{field_name} 不能为空");
    }

    let stripped = crate::mongo::shell::strip_comments(trimmed);
    let doc = crate::mongo::shell::parse_mongo_doc(&stripped, field_name)?;
    Ok(Some(doc))
}

pub fn bson_exact_eq(a: &Bson, b: &Bson) -> bool {
    match (a, b) {
        (Bson::Double(x), Bson::Double(y)) => {
            if x.is_nan() && y.is_nan() {
                true
            } else {
                x.to_bits() == y.to_bits()
            }
        }
        (Bson::Document(da), Bson::Document(db)) => doc_exact_eq(da, db),
        (Bson::Array(aa), Bson::Array(ab)) => {
            aa.len() == ab.len() && aa.iter().zip(ab.iter()).all(|(x, y)| bson_exact_eq(x, y))
        }
        (Bson::JavaScriptCodeWithScope(ca), Bson::JavaScriptCodeWithScope(cb)) => {
            ca.code == cb.code && doc_exact_eq(&ca.scope, &cb.scope)
        }
        _ => std::mem::discriminant(a) == std::mem::discriminant(b) && a == b,
    }
}

pub fn doc_exact_eq(a: &Document, b: &Document) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|((ka, va), (kb, vb))| ka == kb && bson_exact_eq(va, vb))
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdatePlan {
    NoChanges,
    Patch { set: Document, unset: Document },
    Replace(Document),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentUpdateOutcome {
    Updated,
    NoChanges,
}

fn is_safe_dot_segment(key: &str) -> bool {
    !key.is_empty() && !key.contains('.') && !key.starts_with('$')
}

fn diff_nested_docs(
    prefix: &str,
    old_doc: &Document,
    new_doc: &Document,
    set: &mut Document,
    unset: &mut Document,
) -> bool {
    let mut local_set = Document::new();
    let mut local_unset = Document::new();

    for (k, new_v) in new_doc {
        match old_doc.get(k) {
            Some(old_v) if bson_exact_eq(old_v, new_v) => continue,
            Some(Bson::Document(old_sub)) => {
                if !is_safe_dot_segment(k) {
                    return false;
                }
                let path = format!("{prefix}.{k}");
                if let Bson::Document(new_sub) = new_v {
                    if !diff_nested_docs(&path, old_sub, new_sub, &mut local_set, &mut local_unset)
                    {
                        local_set.insert(path, new_v.clone());
                    }
                } else {
                    local_set.insert(path, new_v.clone());
                }
            }
            _ => {
                if !is_safe_dot_segment(k) {
                    return false;
                }
                local_set.insert(format!("{prefix}.{k}"), new_v.clone());
            }
        }
    }

    for (k, _) in old_doc {
        if !new_doc.contains_key(k) {
            if !is_safe_dot_segment(k) {
                return false;
            }
            local_unset.insert(format!("{prefix}.{k}"), "");
        }
    }

    for (k, v) in local_set {
        set.insert(k, v);
    }
    for (k, v) in local_unset {
        unset.insert(k, v);
    }
    true
}

pub fn plan_document_update(original: &Document, edited: &Document) -> UpdatePlan {
    if doc_exact_eq(original, edited) {
        return UpdatePlan::NoChanges;
    }

    let mut set = Document::new();
    let mut unset = Document::new();

    for (k, new_v) in edited {
        if k == "_id" {
            continue;
        }
        match original.get(k) {
            Some(old_v) if bson_exact_eq(old_v, new_v) => continue,
            Some(Bson::Document(old_sub)) => {
                if !is_safe_dot_segment(k) {
                    return UpdatePlan::Replace(edited.clone());
                }
                if let Bson::Document(new_sub) = new_v {
                    if !diff_nested_docs(k, old_sub, new_sub, &mut set, &mut unset) {
                        set.insert(k.clone(), new_v.clone());
                    }
                } else {
                    set.insert(k.clone(), new_v.clone());
                }
            }
            _ => {
                if !is_safe_dot_segment(k) {
                    return UpdatePlan::Replace(edited.clone());
                }
                set.insert(k.clone(), new_v.clone());
            }
        }
    }

    for (k, _) in original {
        if k == "_id" {
            continue;
        }
        if !edited.contains_key(k) {
            if !is_safe_dot_segment(k) {
                return UpdatePlan::Replace(edited.clone());
            }
            unset.insert(k.clone(), "");
        }
    }

    if set.is_empty() && unset.is_empty() {
        UpdatePlan::NoChanges
    } else {
        UpdatePlan::Patch { set, unset }
    }
}

pub fn merge_projected_replacement(
    full_doc: &Document,
    original_projected: &Document,
    edited_projected: &Document,
) -> Document {
    let mut merged = full_doc.clone();
    for (k, _) in original_projected {
        if k == "_id" {
            continue;
        }
        if !edited_projected.contains_key(k) {
            merged.remove(k);
        }
    }
    for (k, new_v) in edited_projected {
        if k == "_id" {
            continue;
        }
        let unchanged = original_projected
            .get(k)
            .is_some_and(|old_v| bson_exact_eq(old_v, new_v));
        if !unchanged {
            merged.insert(k.clone(), new_v.clone());
        }
    }
    merged
}

pub fn validate_replacement_document(original_id: &Bson, new_doc: &mut Document) -> Result<()> {
    match new_doc.get("_id") {
        None => {
            new_doc.insert("_id", original_id.clone());
            Ok(())
        }
        Some(new_id) if bson_exact_eq(new_id, original_id) => Ok(()),
        Some(_) => bail!("不允许修改文档的 _id 字段"),
    }
}

pub async fn execute_shell_query(client: &Client, req: &ShellQueryRequest) -> Result<QueryResult> {
    let cmd = parse_shell_statement(&req.script, &req.default_collection)?;
    let start = Instant::now();

    match cmd {
        ShellCommand::Find {
            collection,
            filter,
            projection,
            sort,
            limit,
            skip,
            count_only,
            is_find_one,
        } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);

            if count_only {
                let count = if filter.is_empty() {
                    coll.estimated_document_count().await
                } else {
                    coll.count_documents(filter).await
                }
                .map_err(|e| {
                    anyhow::anyhow!(
                        "计数 `{}.{}` 失败: {}",
                        req.database,
                        collection,
                        sanitize_error_message(&e.to_string())
                    )
                })?;
                let elapsed_ms = start.elapsed().as_millis();
                return Ok(QueryResult {
                    database: req.database.clone(),
                    collection,
                    documents: vec![DocumentItem::from_document(doc! { "count": count as i64 })],
                    total_count: Some(1),
                    elapsed_ms,
                    limit: 1,
                    skip: 0,
                    base_skip: 0,
                    can_paginate: false,
                    is_projected: true,
                    table_columns_cache: std::sync::OnceLock::new(),
                });
            }

            let effective_limit = match limit {
                Some(0) => MAX_LIMIT,
                Some(n) => n.clamp(MIN_LIMIT, MAX_LIMIT),
                None => {
                    if req.default_limit <= 0 {
                        DEFAULT_LIMIT
                    } else {
                        req.default_limit
                    }
                    .clamp(MIN_LIMIT, MAX_LIMIT)
                }
            };
            let base_skip = skip.unwrap_or(0);
            let effective_skip = base_skip.saturating_add(if is_find_one { 0 } else { req.page_skip });
            let is_projected = projection.is_some();

            let mut action = coll
                .find(filter.clone())
                .limit(effective_limit)
                .skip(effective_skip);
            if let Some(proj) = projection {
                action = action.projection(proj);
            }
            if let Some(s) = sort {
                action = action.sort(s);
            }

            let mut cursor = action.await.map_err(|e| {
                anyhow::anyhow!(
                    "查询 `{}.{}` 失败: {}",
                    req.database,
                    collection,
                    sanitize_error_message(&e.to_string())
                )
            })?;

            let mut documents = Vec::new();
            while cursor.advance().await.map_err(|e| {
                anyhow::anyhow!(
                    "读取查询结果失败: {}",
                    sanitize_error_message(&e.to_string())
                )
            })? {
                let doc = cursor
                    .deserialize_current()
                    .map_err(|e| anyhow::anyhow!("反序列化文档失败: {}", e))?;
                documents.push(DocumentItem::from_document(doc));
            }

            let elapsed_ms = start.elapsed().as_millis();
            let total_count = if filter.is_empty() {
                coll.estimated_document_count()
                    .max_time(FIND_COUNT_MAX_TIME)
                    .await
                    .ok()
            } else {
                coll.count_documents(filter)
                    .max_time(FIND_COUNT_MAX_TIME)
                    .await
                    .ok()
            };

            tracing::info!(
                db = %req.database,
                coll = %collection,
                count = documents.len(),
                skip = effective_skip,
                limit = effective_limit,
                elapsed_ms,
                "find 查询完成"
            );

            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents,
                total_count,
                elapsed_ms,
                limit: effective_limit,
                skip: effective_skip,
                base_skip,
                can_paginate: !is_find_one,
                is_projected,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::Aggregate {
            collection,
            pipeline,
            allow_disk_use,
        } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);

            let mut action = coll.aggregate(pipeline);
            if allow_disk_use {
                action = action.allow_disk_use(true);
            }

            let mut cursor = action.await.map_err(|e| {
                anyhow::anyhow!(
                    "聚合查询 `{}.{}` 失败: {}",
                    req.database,
                    collection,
                    sanitize_error_message(&e.to_string())
                )
            })?;

            let mut documents = Vec::new();
            let mut has_more = false;
            while cursor.advance().await.map_err(|e| {
                anyhow::anyhow!(
                    "读取聚合结果失败: {}",
                    sanitize_error_message(&e.to_string())
                )
            })? {
                if documents.len() >= MAX_AGGREGATE_DOCS {
                    has_more = true;
                    break;
                }
                let doc = cursor
                    .deserialize_current()
                    .map_err(|e| anyhow::anyhow!("反序列化聚合文档失败: {}", e))?;
                documents.push(DocumentItem::from_document(doc));
            }

            let elapsed_ms = start.elapsed().as_millis();
            let count = documents.len() as u64;
            tracing::info!(
                db = %req.database,
                coll = %collection,
                count,
                has_more,
                elapsed_ms,
                "aggregate 聚合查询完成"
            );

            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents,
                total_count: if has_more { None } else { Some(count) },
                elapsed_ms,
                limit: MAX_AGGREGATE_DOCS as i64,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::CountDocuments { collection, filter } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let count = coll.count_documents(filter).await.map_err(|e| {
                anyhow::anyhow!(
                    "countDocuments 失败: {}",
                    sanitize_error_message(&e.to_string())
                )
            })?;
            let elapsed_ms = start.elapsed().as_millis();
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(doc! { "count": count as i64 })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::EstimatedDocumentCount { collection } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let count = coll.estimated_document_count().await.map_err(|e| {
                anyhow::anyhow!(
                    "estimatedDocumentCount 失败: {}",
                    sanitize_error_message(&e.to_string())
                )
            })?;
            let elapsed_ms = start.elapsed().as_millis();
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(
                    doc! { "estimatedCount": count as i64 },
                )],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::Distinct {
            collection,
            field,
            filter,
        } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let values = coll
                .distinct(&field, filter)
                .await
                .map_err(|e| {
                    anyhow::anyhow!(
                        "distinct 查询失败: {}",
                        sanitize_error_message(&e.to_string())
                    )
                })?;
            let elapsed_ms = start.elapsed().as_millis();
            let count = values.len() as i64;
            let result_doc = doc! {
                "field": field,
                "count": count,
                "values": values,
            };
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(result_doc)],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::InsertOne {
            collection,
            document,
        } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let res = coll.insert_one(document).await.map_err(|e| {
                anyhow::anyhow!("insertOne 失败: {}", sanitize_error_message(&e.to_string()))
            })?;
            let elapsed_ms = start.elapsed().as_millis();
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(doc! {
                    "acknowledged": true,
                    "insertedId": res.inserted_id,
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::InsertMany {
            collection,
            documents,
            ordered,
        } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let res = coll.insert_many(documents).ordered(ordered).await.map_err(|e| {
                anyhow::anyhow!(
                    "insertMany 失败: {}",
                    sanitize_error_message(&e.to_string())
                )
            })?;
            let elapsed_ms = start.elapsed().as_millis();
            let mut ids_doc = Document::new();
            for (k, v) in res.inserted_ids {
                ids_doc.insert(k.to_string(), v);
            }
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(doc! {
                    "acknowledged": true,
                    "insertedCount": ids_doc.len() as i64,
                    "insertedIds": ids_doc,
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::UpdateOne {
            collection,
            filter,
            update,
            upsert,
        } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let res = coll
                .update_one(filter, update)
                .upsert(upsert)
                .await
                .map_err(|e| {
                    anyhow::anyhow!("updateOne 失败: {}", sanitize_error_message(&e.to_string()))
                })?;
            let elapsed_ms = start.elapsed().as_millis();
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(doc! {
                    "acknowledged": true,
                    "matchedCount": res.matched_count as i64,
                    "modifiedCount": res.modified_count as i64,
                    "upsertedId": res.upserted_id.unwrap_or(Bson::Null),
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::UpdateMany {
            collection,
            filter,
            update,
            upsert,
        } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let res = coll
                .update_many(filter, update)
                .upsert(upsert)
                .await
                .map_err(|e| {
                    anyhow::anyhow!(
                        "updateMany 失败: {}",
                        sanitize_error_message(&e.to_string())
                    )
                })?;
            let elapsed_ms = start.elapsed().as_millis();
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(doc! {
                    "acknowledged": true,
                    "matchedCount": res.matched_count as i64,
                    "modifiedCount": res.modified_count as i64,
                    "upsertedId": res.upserted_id.unwrap_or(Bson::Null),
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::ReplaceOne {
            collection,
            filter,
            replacement,
            upsert,
        } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let res = coll
                .replace_one(filter, replacement)
                .upsert(upsert)
                .await
                .map_err(|e| {
                    anyhow::anyhow!(
                        "replaceOne 失败: {}",
                        sanitize_error_message(&e.to_string())
                    )
                })?;
            let elapsed_ms = start.elapsed().as_millis();
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(doc! {
                    "acknowledged": true,
                    "matchedCount": res.matched_count as i64,
                    "modifiedCount": res.modified_count as i64,
                    "upsertedId": res.upserted_id.unwrap_or(Bson::Null),
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::DeleteOne { collection, filter } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let res = coll.delete_one(filter).await.map_err(|e| {
                anyhow::anyhow!("deleteOne 失败: {}", sanitize_error_message(&e.to_string()))
            })?;
            let elapsed_ms = start.elapsed().as_millis();
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(doc! {
                    "acknowledged": true,
                    "deletedCount": res.deleted_count as i64,
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::DeleteMany { collection, filter } => {
            let coll = client
                .database(&req.database)
                .collection::<Document>(&collection);
            let res = coll.delete_many(filter).await.map_err(|e| {
                anyhow::anyhow!(
                    "deleteMany 失败: {}",
                    sanitize_error_message(&e.to_string())
                )
            })?;
            let elapsed_ms = start.elapsed().as_millis();
            Ok(QueryResult {
                database: req.database.clone(),
                collection,
                documents: vec![DocumentItem::from_document(doc! {
                    "acknowledged": true,
                    "deletedCount": res.deleted_count as i64,
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::CreateCollection {
            collection,
            options,
        } => {
            crate::mongo::connection::create_collection_with_options(
                client,
                &req.database,
                &collection,
                options,
            )
            .await?;
            let elapsed_ms = start.elapsed().as_millis();
            Ok(QueryResult {
                database: req.database.clone(),
                collection: collection.clone(),
                documents: vec![DocumentItem::from_document(doc! {
                    "ok": 1,
                    "acknowledged": true,
                    "collection": collection,
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::CreateUser {
            user,
            spec,
            write_concern,
        } => {
            let secret_pwd = spec.get_str("pwd").ok().map(|s| s.to_string());
            let mut cmd = doc! { "createUser": &user };
            for (k, v) in spec {
                if k == "user" || k == "createUser" {
                    continue;
                }
                cmd.insert(k, v);
            }
            if let Some(wc) = write_concern {
                if !wc.is_empty() && !cmd.contains_key("writeConcern") {
                    cmd.insert("writeConcern", wc);
                }
            }
            client
                .database(&req.database)
                .run_command(cmd)
                .await
                .map_err(|e| {
                    let sanitized = sanitize_error_message(&e.to_string());
                    let redacted =
                        crate::logging::redact_secret(&sanitized, secret_pwd.as_deref());
                    anyhow::anyhow!("createUser 失败: {redacted}")
                })?;
            let elapsed_ms = start.elapsed().as_millis();
            tracing::info!(db = %req.database, user = %user, elapsed_ms, "用户创建成功");
            Ok(QueryResult {
                database: req.database.clone(),
                collection: String::new(),
                documents: vec![DocumentItem::from_document(doc! {
                    "ok": 1,
                    "acknowledged": true,
                    "user": user,
                    "database": &req.database,
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::GetUsers { options } => {
            let mut cmd = doc! { "usersInfo": 1 };
            if let Some(opts) = options {
                for (k, v) in opts {
                    if k == "usersInfo" {
                        continue;
                    }
                    cmd.insert(k, v);
                }
            }
            let res = client
                .database(&req.database)
                .run_command(cmd)
                .await
                .map_err(|e| {
                    anyhow::anyhow!("getUsers 失败: {}", sanitize_error_message(&e.to_string()))
                })?;
            let mut documents = Vec::new();
            if let Ok(users) = res.get_array("users") {
                for item in users {
                    if let Bson::Document(user_doc) = item {
                        documents.push(DocumentItem::from_document(user_doc.clone()));
                    }
                }
            }
            let elapsed_ms = start.elapsed().as_millis();
            let count = documents.len() as u64;
            tracing::info!(db = %req.database, count, elapsed_ms, "getUsers 查询完成");
            Ok(QueryResult {
                database: req.database.clone(),
                collection: String::new(),
                documents,
                total_count: Some(count),
                elapsed_ms,
                limit: count.max(1) as i64,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
        ShellCommand::DropUser {
            user,
            write_concern,
        } => {
            let mut cmd = doc! { "dropUser": &user };
            if let Some(wc) = write_concern {
                if !wc.is_empty() {
                    cmd.insert("writeConcern", wc);
                }
            }
            client
                .database(&req.database)
                .run_command(cmd)
                .await
                .map_err(|e| {
                    anyhow::anyhow!("dropUser 失败: {}", sanitize_error_message(&e.to_string()))
                })?;
            let elapsed_ms = start.elapsed().as_millis();
            tracing::info!(db = %req.database, user = %user, elapsed_ms, "用户删除成功");
            Ok(QueryResult {
                database: req.database.clone(),
                collection: String::new(),
                documents: vec![DocumentItem::from_document(doc! {
                    "ok": 1,
                    "acknowledged": true,
                    "droppedUser": user,
                    "database": &req.database,
                })],
                total_count: Some(1),
                elapsed_ms,
                limit: 1,
                skip: 0,
                base_skip: 0,
                can_paginate: false,
                is_projected: true,
                table_columns_cache: std::sync::OnceLock::new(),
            })
        }
    }
}

pub async fn insert_document(
    client: &Client,
    database: &str,
    collection: &str,
    json_text: &str,
) -> Result<Bson> {
    let doc = parse_json_object_to_doc(json_text, "文档", false)?
        .ok_or_else(|| anyhow::anyhow!("文档不能为空"))?;

    let coll = client.database(database).collection::<Document>(collection);
    let res = coll
        .insert_one(doc)
        .await
        .map_err(|e| anyhow::anyhow!("插入文档失败: {}", sanitize_error_message(&e.to_string())))?;

    tracing::info!(db = %database, coll = %collection, "文档插入成功");
    Ok(res.inserted_id)
}

#[allow(clippy::too_many_arguments)]
pub async fn update_document_safely(
    client: &Client,
    database: &str,
    collection: &str,
    original_id: &Bson,
    original_doc: &Document,
    is_projected: bool,
    json_text: &str,
) -> Result<DocumentUpdateOutcome> {
    let mut new_doc = parse_json_object_to_doc(json_text, "文档", false)?
        .ok_or_else(|| anyhow::anyhow!("文档不能为空"))?;

    validate_replacement_document(original_id, &mut new_doc)?;

    let plan = plan_document_update(original_doc, &new_doc);
    let coll = client.database(database).collection::<Document>(collection);

    match plan {
        UpdatePlan::NoChanges => {
            tracing::info!(db = %database, coll = %collection, "文档无变化，跳过写入");
            Ok(DocumentUpdateOutcome::NoChanges)
        }
        UpdatePlan::Patch { set, unset } => {
            let mut update_doc = Document::new();
            if !set.is_empty() {
                update_doc.insert("$set", set);
            }
            if !unset.is_empty() {
                update_doc.insert("$unset", unset);
            }
            let res = coll
                .update_one(doc! { "_id": original_id.clone() }, update_doc)
                .await
                .map_err(|e| {
                    anyhow::anyhow!("更新文档失败: {}", sanitize_error_message(&e.to_string()))
                })?;

            if res.matched_count == 0 {
                bail!("未找到匹配的文档（可能已被删除）");
            }

            tracing::info!(db = %database, coll = %collection, "文档增量更新成功");
            Ok(DocumentUpdateOutcome::Updated)
        }
        UpdatePlan::Replace(replacement) => {
            let final_replacement = if is_projected {
                let full_doc = coll
                    .find_one(doc! { "_id": original_id.clone() })
                    .await
                    .map_err(|e| {
                        anyhow::anyhow!(
                            "回查完整文档失败，已中止整文档替换以防丢失未投影字段: {}",
                            sanitize_error_message(&e.to_string())
                        )
                    })?
                    .ok_or_else(|| anyhow::anyhow!("未找到匹配的文档（可能已被删除）"))?;
                merge_projected_replacement(&full_doc, original_doc, &replacement)
            } else {
                replacement
            };

            let res = coll
                .replace_one(doc! { "_id": original_id.clone() }, final_replacement)
                .await
                .map_err(|e| {
                    anyhow::anyhow!("更新文档失败: {}", sanitize_error_message(&e.to_string()))
                })?;

            if res.matched_count == 0 {
                bail!("未找到匹配的文档（可能已被删除）");
            }

            tracing::info!(db = %database, coll = %collection, "文档替换更新成功");
            Ok(DocumentUpdateOutcome::Updated)
        }
    }
}

pub async fn delete_document(
    client: &Client,
    database: &str,
    collection: &str,
    id: &Bson,
) -> Result<()> {
    let coll = client.database(database).collection::<Document>(collection);
    let res = coll
        .delete_one(doc! { "_id": id.clone() })
        .await
        .map_err(|e| anyhow::anyhow!("删除文档失败: {}", sanitize_error_message(&e.to_string())))?;

    if res.deleted_count == 0 {
        bail!("未找到要删除的文档（可能已被删除）");
    }

    tracing::info!(db = %database, coll = %collection, "文档删除成功");
    Ok(())
}

fn escape_collection_name(collection: &str) -> String {
    collection.replace('\\', "\\\\").replace('\'', "\\'")
}

fn shell_command_operation_name(cmd: &ShellCommand) -> &'static str {
    match cmd {
        ShellCommand::Find { count_only: true, .. } => "count",
        ShellCommand::Find {
            count_only: false, ..
        } => "find",
        ShellCommand::Aggregate { .. } => "aggregate",
        ShellCommand::CountDocuments { .. } => "countDocuments",
        ShellCommand::EstimatedDocumentCount { .. } => "estimatedDocumentCount",
        ShellCommand::Distinct { .. } => "distinct",
        ShellCommand::InsertOne { .. } => "insertOne",
        ShellCommand::InsertMany { .. } => "insertMany",
        ShellCommand::UpdateOne { .. } => "updateOne",
        ShellCommand::UpdateMany { .. } => "updateMany",
        ShellCommand::ReplaceOne { .. } => "replaceOne",
        ShellCommand::DeleteOne { .. } => "deleteOne",
        ShellCommand::DeleteMany { .. } => "deleteMany",
        ShellCommand::CreateCollection { .. } => "createCollection",
        ShellCommand::CreateUser { .. } => "createUser",
        ShellCommand::GetUsers { .. } => "getUsers",
        ShellCommand::DropUser { .. } => "dropUser",
    }
}

fn shell_command_collection(cmd: &ShellCommand) -> &str {
    match cmd {
        ShellCommand::Find { collection, .. }
        | ShellCommand::Aggregate { collection, .. }
        | ShellCommand::CountDocuments { collection, .. }
        | ShellCommand::EstimatedDocumentCount { collection }
        | ShellCommand::Distinct { collection, .. }
        | ShellCommand::InsertOne { collection, .. }
        | ShellCommand::InsertMany { collection, .. }
        | ShellCommand::UpdateOne { collection, .. }
        | ShellCommand::UpdateMany { collection, .. }
        | ShellCommand::ReplaceOne { collection, .. }
        | ShellCommand::DeleteOne { collection, .. }
        | ShellCommand::DeleteMany { collection, .. }
        | ShellCommand::CreateCollection { collection, .. } => collection,
        ShellCommand::CreateUser { .. }
        | ShellCommand::GetUsers { .. }
        | ShellCommand::DropUser { .. } => "",
    }
}

pub fn inspect_shell_statement(script: &str, default_collection: &str) -> (&'static str, String) {
    if let Ok(cmd) = parse_shell_statement(script, default_collection) {
        return (
            shell_command_operation_name(&cmd),
            shell_command_collection(&cmd).to_string(),
        );
    }

    let collection = crate::mongo::extract_collection_target(script, default_collection)
        .map(|d| d.name)
        .unwrap_or_else(|| default_collection.to_string());

    let lower = script.to_ascii_lowercase();
    let op = if lower.contains(".aggregate(") {
        "aggregate"
    } else if lower.contains(".insertone(") {
        "insertOne"
    } else if lower.contains(".insertmany(") {
        "insertMany"
    } else if lower.contains(".updateone(") {
        "updateOne"
    } else if lower.contains(".updatemany(") {
        "updateMany"
    } else if lower.contains(".replaceone(") {
        "replaceOne"
    } else if lower.contains(".deleteone(") {
        "deleteOne"
    } else if lower.contains(".deletemany(") {
        "deleteMany"
    } else if lower.contains(".createcollection(") {
        "createCollection"
    } else if lower.contains(".createuser(") {
        "createUser"
    } else if lower.contains(".getusers(") {
        "getUsers"
    } else if lower.contains(".dropuser(") {
        "dropUser"
    } else if lower.contains(".countdocuments(") {
        "countDocuments"
    } else if lower.contains(".estimateddocumentcount(") {
        "estimatedDocumentCount"
    } else if lower.contains(".distinct(") {
        "distinct"
    } else if lower.contains(".findone(") || lower.contains(".find(") {
        "find"
    } else {
        "script"
    };

    (op, collection)
}

pub fn extract_query_result_count(operation: &str, res: &QueryResult) -> Option<u64> {
    let first_i64 = |key: &str| -> Option<u64> {
        res.documents
            .first()
            .and_then(|d| d.document.get(key))
            .and_then(|v| match v {
                Bson::Int64(n) if *n >= 0 => Some(*n as u64),
                Bson::Int32(n) if *n >= 0 => Some(*n as u64),
                _ => None,
            })
    };

    match operation {
        "count" | "countDocuments" | "distinct" => first_i64("count"),
        "estimatedDocumentCount" => first_i64("estimatedCount"),
        "insertOne" => Some(1),
        "insertMany" => first_i64("insertedCount"),
        "updateOne" | "updateMany" | "replaceOne" => {
            first_i64("modifiedCount").or_else(|| first_i64("matchedCount"))
        }
        "deleteOne" | "deleteMany" => first_i64("deletedCount"),
        "createCollection" | "createUser" | "dropUser" => None,
        _ => Some(res.documents.len() as u64),
    }
}

pub fn format_create_collection_statement(collection: &str) -> String {
    let escaped = escape_collection_name(collection);
    format!("db.createCollection('{escaped}')")
}

pub fn format_insert_one_statement(collection: &str, json_text: &str) -> String {
    let escaped = escape_collection_name(collection);
    let body = parse_json_object_to_doc(json_text, "文档", false)
        .ok()
        .flatten()
        .and_then(|doc| crate::mongo::model::document_to_pretty_extjson(&doc).ok())
        .unwrap_or_else(|| json_text.trim().to_string());
    format!("db.getCollection('{escaped}').insertOne({body})")
}

pub fn describe_document_update_statement(
    collection: &str,
    original_id: &Bson,
    original_doc: &Document,
    json_text: &str,
) -> Option<(&'static str, String)> {
    let escaped = escape_collection_name(collection);
    let id_str = crate::mongo::model::bson_to_pretty_extjson(original_id)
        .unwrap_or_else(|_| crate::mongo::model::format_bson_summary(original_id));
    let filter_str = format!("{{ \"_id\": {id_str} }}");

    let parsed = match parse_json_object_to_doc(json_text, "文档", false) {
        Ok(Some(mut doc)) => {
            if validate_replacement_document(original_id, &mut doc).is_ok() {
                Some(doc)
            } else {
                None
            }
        }
        _ => None,
    };

    let Some(new_doc) = parsed else {
        return Some((
            "updateOne",
            format!(
                "db.getCollection('{escaped}').updateOne({filter_str}, {})",
                json_text.trim()
            ),
        ));
    };

    match plan_document_update(original_doc, &new_doc) {
        UpdatePlan::NoChanges => None,
        UpdatePlan::Patch { set, unset } => {
            let mut update_doc = Document::new();
            if !set.is_empty() {
                update_doc.insert("$set", set);
            }
            if !unset.is_empty() {
                update_doc.insert("$unset", unset);
            }
            let update_str = crate::mongo::model::document_to_pretty_extjson(&update_doc)
                .unwrap_or_else(|_| format!("{update_doc:?}"));
            Some((
                "updateOne",
                format!("db.getCollection('{escaped}').updateOne({filter_str}, {update_str})"),
            ))
        }
        UpdatePlan::Replace(replacement) => {
            let repl_str = crate::mongo::model::document_to_pretty_extjson(&replacement)
                .unwrap_or_else(|_| format!("{replacement:?}"));
            Some((
                "replaceOne",
                format!("db.getCollection('{escaped}').replaceOne({filter_str}, {repl_str})"),
            ))
        }
    }
}

pub fn format_delete_one_statement(collection: &str, id: &Bson) -> String {
    let escaped = escape_collection_name(collection);
    let id_str = crate::mongo::model::bson_to_pretty_extjson(id)
        .unwrap_or_else(|_| crate::mongo::model::format_bson_summary(id));
    format!("db.getCollection('{escaped}').deleteOne({{ \"_id\": {id_str} }})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mongo::model::document_to_pretty_extjson;
    use mongodb::bson::oid::ObjectId;

    #[test]
    fn extended_json_round_trip_preserves_bson_types() {
        let input = r#"{
            "_id": { "$oid": "507f1f77bcf86cd799439011" },
            "title": "你好 Rumo",
            "createdAt": { "$date": "2026-01-02T03:04:05Z" },
            "bigCount": { "$numberLong": "9007199254740993" },
            "active": true
        }"#;

        let parsed = parse_json_object_to_doc(input, "文档", false)
            .unwrap()
            .unwrap();

        assert!(matches!(parsed.get("_id"), Some(Bson::ObjectId(_))));
        assert!(matches!(parsed.get("createdAt"), Some(Bson::DateTime(_))));
        assert!(matches!(
            parsed.get("bigCount"),
            Some(Bson::Int64(9007199254740993))
        ));
        assert_eq!(parsed.get_str("title").unwrap(), "你好 Rumo");

        let ext_json = document_to_pretty_extjson(&parsed).unwrap();
        assert!(ext_json.contains("ObjectId(\"507f1f77bcf86cd799439011\")"));
        let reparsed = parse_json_object_to_doc(&ext_json, "文档", false)
            .unwrap()
            .unwrap();
        assert_eq!(parsed, reparsed);
    }

    #[test]
    fn parse_rejects_malformed_and_non_object_json() {
        assert!(parse_json_object_to_doc("{bad", "Filter", false).is_err());
        assert!(parse_json_object_to_doc("[1, 2, 3]", "Filter", false).is_err());
        assert!(parse_json_object_to_doc("123", "Filter", false).is_err());
        assert!(parse_json_object_to_doc("   ", "Filter", true)
            .unwrap()
            .is_none());
        assert!(parse_json_object_to_doc("   ", "文档", false).is_err());
    }

    #[test]
    fn validate_replacement_locks_id() {
        let orig_id = Bson::ObjectId(ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap());
        let other_id = Bson::ObjectId(ObjectId::parse_str("507f1f77bcf86cd799439012").unwrap());

        let mut same = doc! { "_id": orig_id.clone(), "a": 1 };
        assert!(validate_replacement_document(&orig_id, &mut same).is_ok());

        let mut omitted = doc! { "a": 2 };
        assert!(validate_replacement_document(&orig_id, &mut omitted).is_ok());
        assert_eq!(omitted.get("_id"), Some(&orig_id));

        let mut changed = doc! { "_id": other_id, "a": 3 };
        let err = validate_replacement_document(&orig_id, &mut changed).unwrap_err();
        assert!(err.to_string().contains("_id"));
    }

    #[tokio::test]
    #[ignore = "requires a reachable MongoDB instance (set RUMO_TEST_MONGODB_URI)"]
    async fn live_crud_round_trip() {
        let uri = std::env::var("RUMO_TEST_MONGODB_URI")
            .unwrap_or_else(|_| "mongodb://127.0.0.1:27017".to_string());
        let profile = crate::config::ConnectionProfile {
            mode: crate::config::ConnectionMode::Uri,
            uri,
            ..Default::default()
        };

        let session = crate::mongo::connect(&profile, None).await.unwrap();
        let dbs = session.list_databases().await.unwrap();
        assert!(!dbs.is_empty());

        let db_name = "rumo_integration_test_tmp";
        let coll_name = "items";
        let id = insert_document(
            &session.client,
            db_name,
            coll_name,
            r#"{"name": "rumo-test", "count": 1}"#,
        )
        .await
        .unwrap();

        let id_json = serde_json::to_string(&id.clone().into_relaxed_extjson()).unwrap();
        let found = execute_shell_query(
            &session.client,
            &ShellQueryRequest {
                database: db_name.to_string(),
                default_collection: coll_name.to_string(),
                script: format!(
                    "db.getCollection('{coll_name}').find({{\"_id\": {id_json}}})"
                ),
                default_limit: 50,
                page_skip: 0,
            },
        )
        .await
        .unwrap();
        assert_eq!(found.documents.len(), 1);

        let orig = found.documents[0].document.clone();
        let outcome = update_document_safely(
            &session.client,
            db_name,
            coll_name,
            &id,
            &orig,
            found.is_projected,
            &format!(r#"{{"_id": {id_json}, "name": "rumo-updated", "count": 2}}"#),
        )
        .await
        .unwrap();
        assert_eq!(outcome, DocumentUpdateOutcome::Updated);

        delete_document(&session.client, db_name, coll_name, &id)
            .await
            .unwrap();

        let _ = session.client.database(db_name).drop().await;
    }

    #[test]
    fn lossless_round_trip_preserves_all_bson_types_and_key_order() {
        use mongodb::bson::{
            spec::BinarySubtype, Binary, DateTime, Decimal128, JavaScriptCodeWithScope, Regex,
            Timestamp,
        };
        use std::str::FromStr;

        let oid = ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap();
        let oid2 = ObjectId::parse_str("65f0a1b2c3d4e5f60718293a").unwrap();

        let original = doc! {
            "_id": oid,
            "str_url": "https://example.com/a//b/*not_a_comment*/中文🚀",
            "i32_zero": 0_i32,
            "i32_pos": 42_i32,
            "i32_neg": -1_i32,
            "i32_min": i32::MIN,
            "i32_max": i32::MAX,
            "i64_zero": 0_i64,
            "i64_small": 42_i64,
            "i64_neg": -1_i64,
            "i64_big": 9_007_199_254_740_993_i64,
            "i64_min": i64::MIN,
            "i64_max": i64::MAX,
            "dbl_zero": 0.0_f64,
            "dbl_neg_zero": -0.0_f64,
            "dbl_int_val": 1.0_f64,
            "dbl_pi": std::f64::consts::PI,
            "dbl_huge": 1e30_f64,
            "dbl_nan": f64::NAN,
            "dbl_inf": f64::INFINITY,
            "dbl_ninf": f64::NEG_INFINITY,
            "dec128": Decimal128::from_str("1234567890.00100").unwrap(),
            "bool_t": true,
            "bool_f": false,
            "null_v": Bson::Null,
            "dt_ms": DateTime::from_millis(1_767_323_045_123),
            "dt_pre_1970": DateTime::from_millis(-86_400_500),
            "ts": Timestamp { time: 1_700_000_000, increment: 7 },
            "bin_generic": Binary { subtype: BinarySubtype::Generic, bytes: vec![0, 1, 2, 255] },
            "bin_uuid": Binary { subtype: BinarySubtype::Uuid, bytes: vec![1; 16] },
            "regex": Regex { pattern: "^foo.*bar$".to_string(), options: "im".to_string() },
            "code": Bson::JavaScriptCode("function() { return 1; }".to_string()),
            "code_scope": Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
                code: "function() { return x + y; }".to_string(),
                scope: doc! { "x": -1_i32, "y": 100_i64, "ref": oid2 },
            }),
            "sym": Bson::Symbol("my_sym".to_string()),
            "undef": Bson::Undefined,
            "min_key": Bson::MinKey,
            "max_key": Bson::MaxKey,
            "nested": {
                "z_first": 1_i32,
                "a_second": 2_i64,
                "ref_id": oid2,
            },
            "mixed_array": [
                Bson::Int32(-5),
                Bson::Int64(5),
                Bson::Double(5.0),
                Bson::ObjectId(oid2),
                Bson::Null,
            ],
        };

        let pretty1 = document_to_pretty_extjson(&original).unwrap();
        assert!(pretty1.contains("ObjectId(\"507f1f77bcf86cd799439011\")"));
        assert!(pretty1.contains("NumberLong(42)"));
        assert!(pretty1.contains("NumberLong(\"9007199254740993\")"));

        let reparsed1 = parse_json_object_to_doc(&pretty1, "文档", false)
            .unwrap()
            .unwrap();
        assert!(
            doc_exact_eq(&original, &reparsed1),
            "document field values or types differ from original after round-trip"
        );
        assert_eq!(plan_document_update(&original, &reparsed1), UpdatePlan::NoChanges);

        let pretty2 = document_to_pretty_extjson(&reparsed1).unwrap();
        assert_eq!(pretty1, pretty2);
        let reparsed2 = parse_json_object_to_doc(&pretty2, "文档", false)
            .unwrap()
            .unwrap();
        assert!(doc_exact_eq(&original, &reparsed2));
    }

    #[test]
    fn editing_one_field_only_patches_that_field_and_leaves_all_others_untouched() {
        let oid = ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap();
        let original = doc! {
            "_id": oid,
            "name": "Alice",
            "status": -1_i32,
            "version": 1_i64,
            "ratio": 1.0_f64,
            "meta": {
                "role": "admin",
                "flags": -7_i32,
                "seq": 42_i64,
            },
        };

        let pretty = document_to_pretty_extjson(&original).unwrap();
        let edited_text = pretty.replace("\"Alice\"", "\"Bob\"");
        let edited_doc = parse_json_object_to_doc(&edited_text, "文档", false)
            .unwrap()
            .unwrap();
        assert_eq!(
            plan_document_update(&original, &edited_doc),
            UpdatePlan::Patch {
                set: doc! { "name": "Bob" },
                unset: Document::new(),
            }
        );

        let edited_nested_text = pretty.replace("\"admin\"", "\"editor\"");
        let edited_nested_doc = parse_json_object_to_doc(&edited_nested_text, "文档", false)
            .unwrap()
            .unwrap();
        assert_eq!(
            plan_document_update(&original, &edited_nested_doc),
            UpdatePlan::Patch {
                set: doc! { "meta.role": "editor" },
                unset: Document::new(),
            }
        );

        let mut edited_add_del = original.clone();
        edited_add_del.remove("ratio");
        edited_add_del.insert("tag", "vip");
        assert_eq!(
            plan_document_update(&original, &edited_add_del),
            UpdatePlan::Patch {
                set: doc! { "tag": "vip" },
                unset: doc! { "ratio": "" },
            }
        );
    }

    #[test]
    fn dotted_and_dollar_keys_handled_safely() {
        let oid = ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap();
        let original = doc! {
            "_id": oid,
            "v1.0": "keep",
            "name": "Alice",
            "meta": {
                "a.b": 1_i32,
                "ok": "yes",
            }
        };

        let mut only_name = original.clone();
        only_name.insert("name", "Bob");
        assert_eq!(
            plan_document_update(&original, &only_name),
            UpdatePlan::Patch {
                set: doc! { "name": "Bob" },
                unset: Document::new(),
            }
        );

        let mut nested_dotted = original.clone();
        nested_dotted.insert("meta", doc! { "a.b": 2_i32, "ok": "yes" });
        assert_eq!(
            plan_document_update(&original, &nested_dotted),
            UpdatePlan::Patch {
                set: doc! { "meta": { "a.b": 2_i32, "ok": "yes" } },
                unset: Document::new(),
            }
        );

        let mut top_dotted = original.clone();
        top_dotted.insert("v1.0", "changed");
        assert!(matches!(
            plan_document_update(&original, &top_dotted),
            UpdatePlan::Replace(_)
        ));
    }

    #[test]
    fn inspect_and_format_statements_for_execution_log() {
        assert_eq!(
            inspect_shell_statement("db.orders.find({ paid: true }).limit(10)", "users"),
            ("find", "orders".to_string())
        );
        assert_eq!(
            inspect_shell_statement("db.getCollection('logs').aggregate([{ $limit: 5 }])", "users"),
            ("aggregate", "logs".to_string())
        );
        assert_eq!(
            inspect_shell_statement("db.users.find({}).count()", "users"),
            ("count", "users".to_string())
        );
        assert_eq!(
            inspect_shell_statement("db.events.deleteMany({ broken: ", "users"),
            ("deleteMany", "events".to_string())
        );

        let oid = ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap();
        let ins_stmt = format_insert_one_statement("users", "{ name: 'Alice', age: 20 }");
        assert!(parse_shell_statement(&ins_stmt, "fallback").is_ok());

        let original = doc! { "_id": oid, "name": "Alice", "age": 20_i32 };
        let same_json = document_to_pretty_extjson(&original).unwrap();
        assert!(
            describe_document_update_statement("users", &Bson::ObjectId(oid), &original, &same_json)
                .is_none()
        );

        let edited_json = r#"{ "_id": ObjectId("507f1f77bcf86cd799439011"), "name": "Bob", "age": 20 }"#;
        let (op, upd_stmt) = describe_document_update_statement(
            "users",
            &Bson::ObjectId(oid),
            &original,
            edited_json,
        )
        .unwrap();
        assert_eq!(op, "updateOne");
        assert!(upd_stmt.contains("$set"));
        assert!(parse_shell_statement(&upd_stmt, "fallback").is_ok());

        let del_stmt = format_delete_one_statement("users", &Bson::ObjectId(oid));
        assert!(del_stmt.contains("deleteOne"));
        assert!(parse_shell_statement(&del_stmt, "fallback").is_ok());
    }

    #[test]
    fn merge_projected_replacement_preserves_unprojected_fields_when_dotted_key_edited() {
        let full_doc = doc! {
            "_id": 1_i32,
            "secret": "must_keep",
            "v1.0": "old",
            "projected_keep": 10_i32,
            "projected_drop": "gone",
            "unprojected_nested": { "x": 1_i32 },
        };
        let original_projected = doc! {
            "_id": 1_i32,
            "v1.0": "old",
            "projected_keep": 10_i32,
            "projected_drop": "gone",
        };
        let edited_projected = doc! {
            "_id": 1_i32,
            "v1.0": "new",
            "projected_keep": 10_i32,
            "added": true,
        };

        assert!(matches!(
            plan_document_update(&original_projected, &edited_projected),
            UpdatePlan::Replace(_)
        ));

        let merged = merge_projected_replacement(&full_doc, &original_projected, &edited_projected);
        assert_eq!(merged.get_str("secret").unwrap(), "must_keep");
        assert_eq!(
            merged.get_document("unprojected_nested").unwrap().get_i32("x").unwrap(),
            1
        );
        assert_eq!(merged.get_str("v1.0").unwrap(), "new");
        assert_eq!(merged.get_i32("projected_keep").unwrap(), 10);
        assert!(!merged.contains_key("projected_drop"));
        assert!(merged.get_bool("added").unwrap());
    }

    #[test]
    fn inspect_and_format_create_collection_statement() {
        assert_eq!(
            inspect_shell_statement("db.createCollection('events')", "users"),
            ("createCollection", "events".to_string())
        );
        assert_eq!(
            inspect_shell_statement(
                "db.createCollection('audit.logs', { capped: true, size: 4096 })",
                "users"
            ),
            ("createCollection", "audit.logs".to_string())
        );
        assert_eq!(
            format_create_collection_statement("audit'logs"),
            "db.createCollection('audit\\'logs')"
        );

        let dummy_res = QueryResult {
            database: "shop".into(),
            collection: "events".into(),
            documents: vec![DocumentItem::from_document(doc! {
                "ok": 1,
                "acknowledged": true,
                "collection": "events",
            })],
            total_count: Some(1),
            elapsed_ms: 5,
            limit: 1,
            skip: 0,
            base_skip: 0,
            can_paginate: false,
            is_projected: true,
            table_columns_cache: std::sync::OnceLock::new(),
        };
        assert_eq!(extract_query_result_count("createCollection", &dummy_res), None);

        assert_eq!(
            inspect_shell_statement(
                "db.createUser({ user: 'app', pwd: 'p', roles: [] })",
                "users"
            ),
            ("createUser", String::new())
        );
        assert_eq!(
            inspect_shell_statement("db.getUsers()", "users"),
            ("getUsers", String::new())
        );
        assert_eq!(
            inspect_shell_statement("db.dropUser('app')", "users"),
            ("dropUser", String::new())
        );
        assert_eq!(extract_query_result_count("createUser", &dummy_res), None);
        assert_eq!(extract_query_result_count("dropUser", &dummy_res), None);
        assert_eq!(extract_query_result_count("getUsers", &dummy_res), Some(1));
    }
}

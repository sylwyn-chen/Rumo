use std::collections::HashSet;
use std::sync::OnceLock;

use anyhow::Result;
use mongodb::bson::{Bson, Document};

use crate::i18n::Language;

#[derive(Debug, Clone)]
pub struct DatabaseInfo {
    pub name: String,
    pub size_on_disk: Option<u64>,
    #[allow(dead_code)]
    pub empty: bool,
}

#[derive(Debug, Clone)]
pub struct CollectionInfo {
    pub name: String,
    pub collection_type: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct QueryRequest {
    pub database: String,
    pub collection: String,
    pub filter_json: String,
    pub projection_json: String,
    pub sort_json: String,
    pub limit: i64,
    pub skip: u64,
}

#[derive(Debug, Clone)]
pub struct ShellQueryRequest {
    pub database: String,
    pub default_collection: String,
    pub script: String,
    pub default_limit: i64,
    pub page_skip: u64,
}

#[derive(Debug, Clone)]
pub struct DocumentItem {
    pub id: Option<Bson>,
    pub document: Document,
    pub pretty_json: String,
    pub pretty_json_line_count: usize,
}

impl DocumentItem {
    pub fn from_document(document: Document) -> Self {
        let id = document.get("_id").cloned();
        let pretty_json = document_to_pretty_extjson(&document)
            .unwrap_or_else(|_| format!("{:?}", document));
        let pretty_json_line_count = pretty_json.lines().count().max(1);
        Self {
            id,
            document,
            pretty_json,
            pretty_json_line_count,
        }
    }

    pub fn id_summary_for(&self, lang: Language) -> String {
        match &self.id {
            Some(id) => format_bson_summary_for(id, lang),
            None => lang.t("(无 _id)", "(no _id)").to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct QueryResult {
    pub database: String,
    pub collection: String,
    pub documents: Vec<DocumentItem>,
    pub total_count: Option<u64>,
    pub elapsed_ms: u128,
    pub limit: i64,
    pub skip: u64,
    pub base_skip: u64,
    pub can_paginate: bool,
    pub is_projected: bool,
    pub table_columns_cache: OnceLock<Vec<String>>,
}

impl QueryResult {
    pub fn table_columns(&self) -> &[String] {
        self.table_columns_cache
            .get_or_init(|| collect_table_columns(&self.documents))
    }
}

pub fn bson_to_pretty_extjson(val: &Bson) -> Result<String> {
    let mut out = String::new();
    write_pretty_bson(val, 0, &mut out)?;
    Ok(out)
}

pub fn document_to_pretty_extjson(doc: &Document) -> Result<String> {
    bson_to_pretty_extjson(&Bson::Document(doc.clone()))
}

fn write_pretty_bson(val: &Bson, indent: usize, out: &mut String) -> Result<()> {
    match val {
        Bson::ObjectId(oid) => {
            out.push_str("ObjectId(\"");
            out.push_str(&oid.to_hex());
            out.push_str("\")");
        }
        Bson::Int32(n) => {
            out.push_str(&n.to_string());
        }
        Bson::Int64(n) => {
            const JS_MAX_SAFE_INT: i64 = 9_007_199_254_740_991;
            if *n >= -JS_MAX_SAFE_INT && *n <= JS_MAX_SAFE_INT {
                out.push_str("NumberLong(");
                out.push_str(&n.to_string());
                out.push(')');
            } else {
                out.push_str("NumberLong(\"");
                out.push_str(&n.to_string());
                out.push_str("\")");
            }
        }
        Bson::Double(v) => {
            if v.is_finite() {
                if *v == 0.0 && v.is_sign_negative() {
                    out.push_str("{ \"$numberDouble\": \"-0.0\" }");
                } else {
                    out.push_str(&serde_json::to_string(v)?);
                }
            } else {
                let ext = Bson::Double(*v).into_canonical_extjson();
                out.push_str(&serde_json::to_string(&ext)?);
            }
        }
        Bson::JavaScriptCodeWithScope(c) => {
            out.push_str("{\n");
            let child_indent = indent + 2;
            for _ in 0..child_indent {
                out.push(' ');
            }
            out.push_str("\"$code\": ");
            out.push_str(&serde_json::to_string(&c.code)?);
            out.push_str(",\n");
            for _ in 0..child_indent {
                out.push(' ');
            }
            out.push_str("\"$scope\": ");
            write_pretty_bson(&Bson::Document(c.scope.clone()), child_indent, out)?;
            out.push('\n');
            for _ in 0..indent {
                out.push(' ');
            }
            out.push('}');
        }
        Bson::Document(doc) => {
            if doc.is_empty() {
                out.push_str("{}");
            } else {
                out.push_str("{\n");
                let child_indent = indent + 2;
                let len = doc.len();
                for (i, (k, v)) in doc.iter().enumerate() {
                    for _ in 0..child_indent {
                        out.push(' ');
                    }
                    out.push_str(&serde_json::to_string(k)?);
                    out.push_str(": ");
                    write_pretty_bson(v, child_indent, out)?;
                    if i + 1 < len {
                        out.push(',');
                    }
                    out.push('\n');
                }
                for _ in 0..indent {
                    out.push(' ');
                }
                out.push('}');
            }
        }
        Bson::Array(arr) => {
            if arr.is_empty() {
                out.push_str("[]");
            } else {
                out.push_str("[\n");
                let child_indent = indent + 2;
                let len = arr.len();
                for (i, elem) in arr.iter().enumerate() {
                    for _ in 0..child_indent {
                        out.push(' ');
                    }
                    write_pretty_bson(elem, child_indent, out)?;
                    if i + 1 < len {
                        out.push(',');
                    }
                    out.push('\n');
                }
                for _ in 0..indent {
                    out.push(' ');
                }
                out.push(']');
            }
        }
        other => {
            let ext = other.clone().into_relaxed_extjson();
            let s = serde_json::to_string_pretty(&ext)?;
            if s.contains('\n') {
                let pad = " ".repeat(indent);
                for (line_idx, line) in s.lines().enumerate() {
                    if line_idx > 0 {
                        out.push('\n');
                        out.push_str(&pad);
                    }
                    out.push_str(line);
                }
            } else {
                out.push_str(&s);
            }
        }
    }
    Ok(())
}

pub fn format_bson_type_tag(val: &Bson) -> &'static str {
    match val {
        Bson::Double(_) => "Double",
        Bson::String(_) => "String",
        Bson::Array(_) => "Array",
        Bson::Document(_) => "Object",
        Bson::Boolean(_) => "Boolean",
        Bson::Null => "Null",
        Bson::RegularExpression(_) => "Regex",
        Bson::JavaScriptCode(_) => "Code",
        Bson::JavaScriptCodeWithScope(_) => "CodeWithScope",
        Bson::Int32(_) => "Int32",
        Bson::Int64(_) => "Int64",
        Bson::Timestamp(_) => "Timestamp",
        Bson::Binary(_) => "Binary",
        Bson::ObjectId(_) => "ObjectId",
        Bson::DateTime(_) => "Date",
        Bson::Symbol(_) => "Symbol",
        Bson::Decimal128(_) => "Decimal128",
        Bson::Undefined => "Undefined",
        Bson::MaxKey => "MaxKey",
        Bson::MinKey => "MinKey",
        Bson::DbPointer(_) => "DBPointer",
    }
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}...")
    } else {
        truncated
    }
}

pub fn format_bson_summary(val: &Bson) -> String {
    format_bson_summary_for(val, Language::Zh)
}

pub fn format_bson_summary_for(val: &Bson, lang: Language) -> String {
    match val {
        Bson::Double(v) => v.to_string(),
        Bson::String(s) => truncate_chars(&format!("\"{s}\""), 80),
        Bson::Array(arr) => match lang {
            Language::Zh => format!("[ {} 项 ]", arr.len()),
            Language::En => format!("[ {} items ]", arr.len()),
        },
        Bson::Document(doc) => match lang {
            Language::Zh => format!("{{ {} 个字段 }}", doc.len()),
            Language::En => format!("{{ {} fields }}", doc.len()),
        },
        Bson::Boolean(b) => b.to_string(),
        Bson::Null => "null".to_string(),
        Bson::RegularExpression(re) => format!("/{}/{}", re.pattern, re.options),
        Bson::JavaScriptCode(code) => truncate_chars(code, 60),
        Bson::JavaScriptCodeWithScope(c) => truncate_chars(&c.code, 60),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => n.to_string(),
        Bson::Timestamp(ts) => format!("Timestamp({}, {})", ts.time, ts.increment),
        Bson::Binary(bin) => format!("Binary({:?}, {} bytes)", bin.subtype, bin.bytes.len()),
        Bson::ObjectId(oid) => format!("ObjectId(\"{}\")", oid.to_hex()),
        Bson::DateTime(dt) => dt
            .try_to_rfc3339_string()
            .unwrap_or_else(|_| dt.to_string()),
        Bson::Symbol(s) => s.clone(),
        Bson::Decimal128(d) => d.to_string(),
        Bson::Undefined => "undefined".to_string(),
        Bson::MaxKey => "MaxKey".to_string(),
        Bson::MinKey => "MinKey".to_string(),
        Bson::DbPointer(p) => format!("{:?}", p),
    }
}

pub fn collect_table_columns(docs: &[DocumentItem]) -> Vec<String> {
    let mut columns = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let has_id = docs.iter().any(|d| d.document.contains_key("_id"));
    if has_id {
        seen.insert("_id");
        columns.push("_id".to_string());
    }
    for item in docs {
        for key in item.document.keys() {
            if seen.insert(key.as_str()) {
                columns.push(key.clone());
            }
        }
    }
    columns
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::{doc, oid::ObjectId};

    #[test]
    fn collect_columns_puts_id_first_and_deduplicates() {
        let docs = vec![
            DocumentItem::from_document(doc! { "name": "Alice", "_id": 1, "age": 30 }),
            DocumentItem::from_document(doc! { "name": "Bob", "city": "北京", "_id": 2 }),
        ];
        let cols = collect_table_columns(&docs);
        assert_eq!(cols, vec!["_id", "name", "age", "city"]);
    }

    #[test]
    fn truncate_handles_multibyte_chinese_safely() {
        let text = "你好世界测试字符串截断逻辑";
        let result = truncate_chars(text, 4);
        assert_eq!(result, "你好世界...");
    }

    #[test]
    fn format_object_id_and_summary() {
        let oid = ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap();
        let b = Bson::ObjectId(oid);
        assert_eq!(format_bson_type_tag(&b), "ObjectId");
        assert_eq!(
            format_bson_summary(&b),
            "ObjectId(\"507f1f77bcf86cd799439011\")"
        );

        let d = doc! {
            "_id": oid,
            "refs": [oid],
            "nested": { "owner": oid }
        };
        let pretty = document_to_pretty_extjson(&d).unwrap();
        assert!(pretty.contains("\"_id\": ObjectId(\"507f1f77bcf86cd799439011\")"));
        assert!(pretty.contains("\"owner\": ObjectId(\"507f1f77bcf86cd799439011\")"));
        assert!(!pretty.contains("$oid"));
    }

    #[test]
    fn localized_summaries_respect_language_and_cached_line_count() {
        let doc_no_id = DocumentItem::from_document(doc! {
            "tags": ["a", "b"],
            "meta": { "k": 1_i32 },
        });
        assert_eq!(doc_no_id.id_summary_for(Language::Zh), "(无 _id)");
        assert_eq!(doc_no_id.id_summary_for(Language::En), "(no _id)");
        assert!(doc_no_id.pretty_json_line_count >= 5);

        assert_eq!(
            format_bson_summary_for(&Bson::Array(vec![Bson::Int32(1)]), Language::En),
            "[ 1 items ]"
        );
        assert_eq!(
            format_bson_summary_for(&Bson::Document(doc! { "a": 1, "b": 2 }), Language::En),
            "{ 2 fields }"
        );
        assert_eq!(
            format_bson_summary_for(&Bson::Array(vec![Bson::Int32(1)]), Language::Zh),
            "[ 1 项 ]"
        );
    }
}

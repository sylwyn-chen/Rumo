use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use mongodb::bson::{doc, Bson, Document};
use mongodb::Client;

use crate::logging::sanitize_error_message;
use crate::mongo::model::{format_bson_type_tag, DocumentItem};

const SCHEMA_SAMPLE_LIMIT: i64 = 30;
const MAX_FIELD_DEPTH: usize = 5;
const MAX_FIELDS_PER_COLLECTION: usize = 500;
const MAX_ARRAY_SAMPLE_ITEMS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInfo {
    pub path: String,
    pub primary_type: &'static str,
    pub type_summary: String,
    pub frequency: usize,
    pub depth: usize,
}

#[derive(Debug, Clone, Default)]
struct FieldAccumulator {
    types: BTreeSet<&'static str>,
    array_elem_types: BTreeSet<&'static str>,
    frequency: usize,
}

impl FieldAccumulator {
    fn to_field_info(&self, path: String) -> FieldInfo {
        let depth = path.bytes().filter(|&b| b == b'.').count();
        let primary_type = self.choose_primary_type();
        let type_summary = self.format_type_summary();
        FieldInfo {
            path,
            primary_type,
            type_summary,
            frequency: self.frequency,
            depth,
        }
    }

    fn choose_primary_type(&self) -> &'static str {
        if self.types.is_empty() {
            return "Index";
        }
        self.types
            .iter()
            .copied()
            .find(|t| *t != "Null" && *t != "Undefined")
            .unwrap_or_else(|| self.types.iter().copied().next().unwrap_or("Other"))
    }

    fn format_type_summary(&self) -> String {
        if self.types.is_empty() {
            return "Index".to_string();
        }
        let mut parts: Vec<String> = Vec::with_capacity(self.types.len());
        for &t in &self.types {
            if t == "Array" && !self.array_elem_types.is_empty() {
                if self.array_elem_types.len() == 1 {
                    let elem = self.array_elem_types.iter().next().unwrap();
                    parts.push(format!("Array<{elem}>"));
                } else {
                    parts.push("Array".to_string());
                }
            } else {
                parts.push(t.to_string());
            }
        }
        if parts.len() <= 2 {
            parts.join(" | ")
        } else {
            format!("{} | +{}", parts[..2].join(" | "), parts.len() - 2)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CollectionSchema {
    entries: BTreeMap<String, FieldAccumulator>,
    fields_cache: Vec<FieldInfo>,
    pub sampled: bool,
}

impl CollectionSchema {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fields(&self) -> &[FieldInfo] {
        &self.fields_cache
    }

    pub fn merge_documents(&mut self, docs: &[Document]) {
        if docs.is_empty() {
            return;
        }
        for doc in docs {
            let mut seen_in_doc = BTreeSet::new();
            self.collect_doc("", doc, 0, &mut seen_in_doc);
        }
        self.rebuild_cache();
    }

    pub fn merge_document_items(&mut self, items: &[DocumentItem]) {
        if items.is_empty() {
            return;
        }
        for item in items {
            let mut seen_in_doc = BTreeSet::new();
            self.collect_doc("", &item.document, 0, &mut seen_in_doc);
        }
        self.rebuild_cache();
    }

    pub fn merge_index_keys(&mut self, keys: &[String]) {
        let mut changed = false;
        for key in keys {
            if key.is_empty() || key.starts_with('$') {
                continue;
            }
            if !self.entries.contains_key(key) && self.entries.len() >= MAX_FIELDS_PER_COLLECTION {
                break;
            }
            if !self.entries.contains_key(key) {
                self.entries
                    .insert(key.clone(), FieldAccumulator::default());
                changed = true;
            }
        }
        if changed {
            self.rebuild_cache();
        }
    }

    pub fn merge_schema(&mut self, other: CollectionSchema) {
        for (path, acc) in other.entries {
            if !self.entries.contains_key(&path) && self.entries.len() >= MAX_FIELDS_PER_COLLECTION
            {
                break;
            }
            let target = self.entries.entry(path).or_default();
            target.types.extend(acc.types);
            target.array_elem_types.extend(acc.array_elem_types);
            target.frequency = target.frequency.max(acc.frequency);
        }
        self.sampled |= other.sampled;
        self.rebuild_cache();
    }

    fn collect_doc(
        &mut self,
        prefix: &str,
        doc: &Document,
        depth: usize,
        seen_in_doc: &mut BTreeSet<String>,
    ) {
        if depth > MAX_FIELD_DEPTH {
            return;
        }
        for (key, val) in doc {
            if key.is_empty() {
                continue;
            }
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };

            if !self.entries.contains_key(&path) && self.entries.len() >= MAX_FIELDS_PER_COLLECTION
            {
                continue;
            }

            let tag = format_bson_type_tag(val);
            let is_first_in_doc = seen_in_doc.insert(path.clone());
            let entry = self.entries.entry(path.clone()).or_default();
            entry.types.insert(tag);
            if is_first_in_doc {
                entry.frequency += 1;
            }

            match val {
                Bson::Document(sub) if depth < MAX_FIELD_DEPTH => {
                    self.collect_doc(&path, sub, depth + 1, seen_in_doc);
                }
                Bson::Array(arr) => {
                    let mut elem_tags = BTreeSet::new();
                    for elem in arr.iter().take(MAX_ARRAY_SAMPLE_ITEMS) {
                        elem_tags.insert(format_bson_type_tag(elem));
                    }
                    if let Some(entry) = self.entries.get_mut(&path) {
                        entry.array_elem_types.extend(elem_tags);
                    }
                    if depth < MAX_FIELD_DEPTH {
                        for elem in arr.iter().take(MAX_ARRAY_SAMPLE_ITEMS) {
                            if let Bson::Document(sub) = elem {
                                self.collect_doc(&path, sub, depth + 1, seen_in_doc);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn rebuild_cache(&mut self) {
        let mut list: Vec<FieldInfo> = self
            .entries
            .iter()
            .map(|(path, acc)| acc.to_field_info(path.clone()))
            .collect();

        list.sort_by(|a, b| {
            let a_is_id = a.path == "_id";
            let b_is_id = b.path == "_id";
            a.depth
                .cmp(&b.depth)
                .then_with(|| b_is_id.cmp(&a_is_id))
                .then_with(|| b.frequency.cmp(&a.frequency))
                .then_with(|| a.path.cmp(&b.path))
        });
        self.fields_cache = list;
    }
}

pub async fn sample_collection_schema(
    client: &Client,
    database: &str,
    collection: &str,
) -> Result<CollectionSchema> {
    let coll = client
        .database(database)
        .collection::<Document>(collection);

    let mut schema = CollectionSchema::new();

    let mut cursor = coll
        .find(doc! {})
        .limit(SCHEMA_SAMPLE_LIMIT)
        .await
        .map_err(|e| {
            anyhow::anyhow!(
                "采样集合 `{}.{}` 字段失败: {}",
                database,
                collection,
                sanitize_error_message(&e.to_string())
            )
        })?;

    let mut docs = Vec::new();
    while cursor.advance().await.map_err(|e| {
        anyhow::anyhow!(
            "读取采样文档失败: {}",
            sanitize_error_message(&e.to_string())
        )
    })? {
        if let Ok(d) = cursor.deserialize_current() {
            docs.push(d);
        }
    }
    schema.merge_documents(&docs);

    if let Ok(mut idx_cursor) = coll.list_indexes().await {
        let mut index_keys = Vec::new();
        while let Ok(true) = idx_cursor.advance().await {
            if let Ok(idx_model) = idx_cursor.deserialize_current() {
                for key in idx_model.keys.keys() {
                    if !key.starts_with('$') {
                        index_keys.push(key.clone());
                    }
                }
            }
        }
        schema.merge_index_keys(&index_keys);
    }

    schema.sampled = true;
    Ok(schema)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::oid::ObjectId;

    #[test]
    fn extracts_top_level_nested_and_array_object_fields() {
        let oid = ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap();
        let docs = vec![
            doc! {
                "_id": oid,
                "status": "active",
                "profile": {
                    "nickname": "alice",
                    "age": 28_i32,
                },
                "tags": ["rust", "mongo"],
                "items": [
                    { "sku": "A1", "qty": 2_i32 },
                    { "sku": "B2", "price": 9.9_f64 },
                ],
            },
            doc! {
                "_id": oid,
                "status": Bson::Null,
                "email": "a@example.com",
            },
        ];

        let mut schema = CollectionSchema::new();
        schema.merge_documents(&docs);

        let paths: Vec<&str> = schema.fields().iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths[0], "_id");
        assert!(paths.contains(&"status"));
        assert!(paths.contains(&"profile"));
        assert!(paths.contains(&"profile.nickname"));
        assert!(paths.contains(&"profile.age"));
        assert!(paths.contains(&"tags"));
        assert!(paths.contains(&"items"));
        assert!(paths.contains(&"items.sku"));
        assert!(paths.contains(&"items.qty"));
        assert!(paths.contains(&"items.price"));
        assert!(paths.contains(&"email"));

        let status = schema.fields().iter().find(|f| f.path == "status").unwrap();
        assert_eq!(status.primary_type, "String");
        assert_eq!(status.frequency, 2);
        assert!(status.type_summary.contains("String"));
        assert!(status.type_summary.contains("Null"));

        let tags = schema.fields().iter().find(|f| f.path == "tags").unwrap();
        assert_eq!(tags.type_summary, "Array<String>");

        let items = schema.fields().iter().find(|f| f.path == "items").unwrap();
        assert_eq!(items.type_summary, "Array<Object>");
    }

    #[test]
    fn merges_index_keys_without_overwriting_existing_types() {
        let mut schema = CollectionSchema::new();
        schema.merge_documents(&[doc! { "_id": 1_i32, "name": "Alice" }]);
        schema.merge_index_keys(&["name".to_string(), "sparseCode".to_string()]);

        let name = schema.fields().iter().find(|f| f.path == "name").unwrap();
        assert_eq!(name.primary_type, "String");

        let sparse = schema
            .fields()
            .iter()
            .find(|f| f.path == "sparseCode")
            .unwrap();
        assert_eq!(sparse.type_summary, "Index");
    }
}

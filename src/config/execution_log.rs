use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::logging::sanitize_error_message;

const MAX_STORED_STATEMENT_CHARS: usize = 32_768;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ExecutionSource {
    #[default]
    Query,
    InsertDocument,
    UpdateDocument,
    DeleteDocument,
    CreateCollection,
    Mcp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionLogEntry {
    pub id: String,
    pub executed_at: DateTime<Utc>,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub connection_id: String,
    #[serde(default)]
    pub connection_name: String,
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub collection: String,
    #[serde(default = "default_operation")]
    pub operation: String,
    #[serde(default)]
    pub source: ExecutionSource,
    pub statement: String,
    pub success: bool,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn default_operation() -> String {
    "script".to_string()
}

impl ExecutionLogEntry {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        executed_at: DateTime<Utc>,
        connection_id: String,
        connection_name: String,
        database: String,
        collection: String,
        operation: String,
        source: ExecutionSource,
        statement: String,
        success: bool,
        elapsed_ms: u64,
        result_count: Option<u64>,
        error: Option<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            executed_at,
            seq: 0,
            connection_id,
            connection_name,
            database,
            collection,
            operation,
            source,
            statement: truncate_statement_for_storage(&statement),
            success,
            elapsed_ms,
            result_count,
            error: error.map(|e| sanitize_error_message(&e)),
        }
    }

    pub fn local_datetime(&self) -> DateTime<Local> {
        self.executed_at.with_timezone(&Local)
    }

    pub fn local_date(&self) -> NaiveDate {
        self.local_datetime().date_naive()
    }

    pub fn target_display(&self) -> String {
        let db_coll = match (self.database.is_empty(), self.collection.is_empty()) {
            (true, true) => String::new(),
            (false, true) => self.database.clone(),
            (true, false) => self.collection.clone(),
            (false, false) => format!("{}.{}", self.database, self.collection),
        };
        if self.connection_name.is_empty() {
            db_coll
        } else if db_coll.is_empty() {
            self.connection_name.clone()
        } else {
            format!("{} › {}", self.connection_name, db_coll)
        }
    }

    pub fn statement_preview(&self, max_chars: usize) -> String {
        let mut out = String::new();
        let mut last_ws = true;
        let mut count = 0usize;
        let mut truncated = false;

        for ch in self.statement.chars() {
            if ch.is_whitespace() {
                if !last_ws {
                    if count >= max_chars {
                        truncated = true;
                        break;
                    }
                    out.push(' ');
                    count += 1;
                    last_ws = true;
                }
            } else {
                if count >= max_chars {
                    truncated = true;
                    break;
                }
                out.push(ch);
                count += 1;
                last_ws = false;
            }
        }

        let trimmed = out.trim_end();
        if truncated {
            format!("{trimmed}...")
        } else {
            trimmed.to_string()
        }
    }
}

fn truncate_statement_for_storage(statement: &str) -> String {
    let trimmed = statement.trim();
    let mut chars = trimmed.chars();
    let prefix: String = chars.by_ref().take(MAX_STORED_STATEMENT_CHARS).collect();
    if chars.next().is_some() {
        format!("{prefix}\n/* ... truncated ... */")
    } else {
        prefix
    }
}

pub fn sort_entries_chronological(entries: &mut [ExecutionLogEntry]) {
    entries.sort_by(|a, b| {
        a.executed_at
            .cmp(&b.executed_at)
            .then_with(|| a.seq.cmp(&b.seq))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub fn count_entries_by_day(entries: &[ExecutionLogEntry]) -> BTreeMap<NaiveDate, usize> {
    let mut counts = BTreeMap::new();
    for entry in entries {
        *counts.entry(entry.local_date()).or_insert(0) += 1;
    }
    counts
}

#[derive(Debug, Clone)]
pub struct ExecutionLogStore {
    dir: PathBuf,
}

impl ExecutionLogStore {
    #[cfg(test)]
    pub fn with_dir(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn from_config_path(config_path: &Path) -> Self {
        let dir = config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("execution_logs");
        Self { dir }
    }

    #[allow(dead_code)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn day_file_path(&self, date: NaiveDate) -> PathBuf {
        self.dir.join(format!("{}.jsonl", date.format("%Y-%m-%d")))
    }

    pub fn append(&self, entry: &ExecutionLogEntry) -> Result<()> {
        fs::create_dir_all(&self.dir)
            .with_context(|| format!("创建执行日志目录失败: {}", self.dir.display()))?;

        let path = self.day_file_path(entry.local_date());
        let line = serde_json::to_string(entry).context("序列化语句执行日志失败")?;

        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&path)
            .with_context(|| format!("打开执行日志文件失败: {}", path.display()))?;

        writeln!(file, "{line}")
            .with_context(|| format!("写入执行日志文件失败: {}", path.display()))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::Permissions::from_mode(0o600);
            let _ = fs::set_permissions(&path, perms);
        }

        Ok(())
    }

    pub fn load_all(&self) -> Result<Vec<ExecutionLogEntry>> {
        if !self.dir.exists() {
            return Ok(Vec::new());
        }

        let mut files: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(&self.dir)
            .with_context(|| format!("读取执行日志目录失败: {}", self.dir.display()))?
        {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                files.push(path);
            }
        }
        files.sort();

        let mut entries = Vec::new();
        for path in files {
            let Ok(file) = fs::File::open(&path) else {
                continue;
            };
            let reader = BufReader::new(file);
            for line_res in reader.lines() {
                let Ok(line) = line_res else {
                    continue;
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<ExecutionLogEntry>(trimmed) {
                    Ok(item) => entries.push(item),
                    Err(e) => {
                        tracing::debug!(
                            path = %path.display(),
                            error = %e,
                            "Skipping malformed execution log line"
                        );
                    }
                }
            }
        }

        sort_entries_chronological(&mut entries);
        Ok(entries)
    }

    pub fn clear_day(&self, date: NaiveDate) -> Result<()> {
        if !self.dir.exists() {
            return Ok(());
        }

        let exact_path = self.day_file_path(date);
        if exact_path.exists() {
            fs::remove_file(&exact_path)
                .with_context(|| format!("删除执行日志文件失败: {}", exact_path.display()))?;
        }

        for entry in fs::read_dir(&self.dir)
            .with_context(|| format!("读取执行日志目录失败: {}", self.dir.display()))?
        {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let mut kept_lines = Vec::new();
            let mut removed_any = false;
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<ExecutionLogEntry>(trimmed) {
                    Ok(item) if item.local_date() == date => {
                        removed_any = true;
                    }
                    _ => kept_lines.push(trimmed.to_string()),
                }
            }
            if removed_any {
                if kept_lines.is_empty() {
                    let _ = fs::remove_file(&path);
                } else {
                    let mut content = kept_lines.join("\n");
                    content.push('\n');
                    let tmp_path = self.dir.join(format!(
                        ".{}.tmp.{}",
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("log"),
                        Uuid::new_v4()
                    ));
                    let mut opts = OpenOptions::new();
                    opts.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        opts.mode(0o600);
                    }
                    let write_res = opts.open(&tmp_path).and_then(|mut f| {
                        f.write_all(content.as_bytes())?;
                        f.sync_all()
                    });
                    match write_res {
                        Ok(()) => {
                            fs::rename(&tmp_path, &path).with_context(|| {
                                format!("更新执行日志文件失败: {}", path.display())
                            })?;
                        }
                        Err(e) => {
                            let _ = fs::remove_file(&tmp_path);
                            return Err(e).with_context(|| {
                                format!("更新执行日志文件失败: {}", path.display())
                            });
                        }
                    }
                }
            }
        }

        Ok(())
    }

    pub fn clear_all(&self) -> Result<()> {
        if !self.dir.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(&self.dir)
            .with_context(|| format!("读取执行日志目录失败: {}", self.dir.display()))?
        {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                fs::remove_file(&path)
                    .with_context(|| format!("删除执行日志文件失败: {}", path.display()))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use tempfile::tempdir;

    fn local_utc(y: i32, m: u32, d: u32, hh: u32, mm: u32, ss: u32) -> DateTime<Utc> {
        Local
            .with_ymd_and_hms(y, m, d, hh, mm, ss)
            .earliest()
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn append_load_chronological_and_clear_by_day() {
        let dir = tempdir().unwrap();
        let store = ExecutionLogStore::with_dir(dir.path().join("execution_logs"));

        let mut e1 = ExecutionLogEntry::new(
            local_utc(2026, 12, 24, 10, 30, 0),
            "c1".into(),
            "local".into(),
            "shop".into(),
            "orders".into(),
            "find".into(),
            ExecutionSource::Query,
            "db.getCollection('orders').find({})".into(),
            true,
            12,
            Some(5),
            None,
        );
        e1.seq = 2;

        let mut e2 = ExecutionLogEntry::new(
            local_utc(2026, 12, 23, 9, 15, 0),
            "c1".into(),
            "local".into(),
            "shop".into(),
            "users".into(),
            "aggregate".into(),
            ExecutionSource::Query,
            "db.users.aggregate([{ $limit: 10 }])".into(),
            false,
            4,
            None,
            Some("mongodb://alice:s3cr3t@127.0.0.1:27017/shop failed".into()),
        );
        e2.seq = 1;

        let mut e3 = ExecutionLogEntry::new(
            local_utc(2026, 12, 24, 9, 0, 0),
            "c1".into(),
            "local".into(),
            "shop".into(),
            "users".into(),
            "deleteOne".into(),
            ExecutionSource::DeleteDocument,
            "db.getCollection('users').deleteOne({ \"_id\": 1 })".into(),
            true,
            3,
            Some(1),
            None,
        );
        e3.seq = 3;

        store.append(&e1).unwrap();
        store.append(&e2).unwrap();
        store.append(&e3).unwrap();

        let loaded = store.load_all().unwrap();
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].id, e2.id);
        assert_eq!(loaded[1].id, e3.id);
        assert_eq!(loaded[2].id, e1.id);
        assert!(
            loaded[0]
                .error
                .as_deref()
                .is_some_and(|m| !m.contains("s3cr3t") && m.contains("alice:***@"))
        );

        let counts = count_entries_by_day(&loaded);
        assert_eq!(
            counts.get(&NaiveDate::from_ymd_opt(2026, 12, 23).unwrap()),
            Some(&1)
        );
        assert_eq!(
            counts.get(&NaiveDate::from_ymd_opt(2026, 12, 24).unwrap()),
            Some(&2)
        );

        store
            .clear_day(NaiveDate::from_ymd_opt(2026, 12, 23).unwrap())
            .unwrap();
        let after_day_clear = store.load_all().unwrap();
        assert_eq!(after_day_clear.len(), 2);
        assert!(after_day_clear
            .iter()
            .all(|e| e.local_date() == NaiveDate::from_ymd_opt(2026, 12, 24).unwrap()));

        store.clear_all().unwrap();
        assert!(store.load_all().unwrap().is_empty());
    }

    #[test]
    fn skips_corrupted_jsonl_lines_gracefully() {
        let dir = tempdir().unwrap();
        let logs_dir = dir.path().join("execution_logs");
        let store = ExecutionLogStore::with_dir(logs_dir.clone());

        let entry = ExecutionLogEntry::new(
            local_utc(2026, 12, 24, 11, 0, 0),
            "c1".into(),
            "local".into(),
            "app".into(),
            "items".into(),
            "find".into(),
            ExecutionSource::Query,
            "db.items.find({})".into(),
            true,
            5,
            Some(2),
            None,
        );
        store.append(&entry).unwrap();

        let file_path = logs_dir.join("2026-12-24.jsonl");
        let mut f = OpenOptions::new().append(true).open(&file_path).unwrap();
        writeln!(f, "{{not valid json").unwrap();

        let loaded = store.load_all().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, entry.id);
    }

    #[test]
    fn statement_preview_collapses_whitespace_and_truncates_utf8_safely() {
        let entry = ExecutionLogEntry::new(
            Utc::now(),
            "c1".into(),
            "local".into(),
            "db".into(),
            "c".into(),
            "find".into(),
            ExecutionSource::Query,
            "db.users.find({\n  name: '张三你好世界',\n  age: { $gt: 18 }\n})".into(),
            true,
            1,
            None,
            None,
        );
        assert_eq!(
            entry.statement_preview(200),
            "db.users.find({ name: '张三你好世界', age: { $gt: 18 } })"
        );
        let short = entry.statement_preview(24);
        assert!(short.ends_with("..."));
        assert!(short.starts_with("db.users.find({ name: '张"));
    }
}

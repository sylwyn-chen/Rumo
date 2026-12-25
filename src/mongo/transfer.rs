use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use mongodb::bson::{doc, Bson, Document};
use mongodb::error::ErrorKind;
use mongodb::Client;

use crate::logging::sanitize_error_message;
use crate::mongo::query::parse_json_object_to_doc;
use crate::mongo::shell::{parse_mongo_doc, parse_mongo_doc_array, strip_comments};

const IMPORT_BATCH_SIZE: usize = 500;
const PROGRESS_EMIT_EVERY: u64 = 200;
const MAX_SHELL_FALLBACK_BYTES: u64 = 64 * 1024 * 1024;

enum StreamReadError {
    Parse(anyhow::Error),
    Callback(anyhow::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Json,
    JsonLines,
    Csv,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Json => "json",
            ExportFormat::JsonLines => "jsonl",
            ExportFormat::Csv => "csv",
        }
    }

    pub fn from_index(idx: usize) -> Self {
        match idx {
            1 => ExportFormat::JsonLines,
            2 => ExportFormat::Csv,
            _ => ExportFormat::Json,
        }
    }

    pub fn to_index(self) -> usize {
        match self {
            ExportFormat::Json => 0,
            ExportFormat::JsonLines => 1,
            ExportFormat::Csv => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    Auto,
    Json,
    JsonLines,
    Csv,
}

impl ImportFormat {
    pub fn from_index(idx: usize) -> Self {
        match idx {
            1 => ImportFormat::Json,
            2 => ImportFormat::JsonLines,
            3 => ImportFormat::Csv,
            _ => ImportFormat::Auto,
        }
    }

    pub fn to_index(self) -> usize {
        match self {
            ImportFormat::Auto => 0,
            ImportFormat::Json => 1,
            ImportFormat::JsonLines => 2,
            ImportFormat::Csv => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictMode {
    SkipDuplicates,
    Upsert,
    StopOnError,
}

impl ConflictMode {
    pub fn from_index(idx: usize) -> Self {
        match idx {
            1 => ConflictMode::Upsert,
            2 => ConflictMode::StopOnError,
            _ => ConflictMode::SkipDuplicates,
        }
    }

    pub fn to_index(self) -> usize {
        match self {
            ConflictMode::SkipDuplicates => 0,
            ConflictMode::Upsert => 1,
            ConflictMode::StopOnError => 2,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub database: String,
    pub collection: String,
    pub file_path: PathBuf,
    pub format: ExportFormat,
    pub pretty_json: bool,
    pub canonical_extjson: bool,
    pub filter_json: String,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ImportOptions {
    pub database: String,
    pub collection: String,
    pub file_path: PathBuf,
    pub format: ImportFormat,
    pub conflict_mode: ConflictMode,
    pub csv_infer_types: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TransferProgress {
    pub processed: u64,
    pub inserted: u64,
    pub updated: u64,
    pub skipped: u64,
    pub failed: u64,
}

#[derive(Debug, Clone)]
pub struct ExportReport {
    pub exported_count: u64,
    pub bytes_written: u64,
    pub elapsed_ms: u128,
    pub file_path: PathBuf,
    pub cancelled: bool,
}

#[derive(Debug, Clone)]
pub struct ImportReport {
    pub total_read: u64,
    pub inserted: u64,
    pub updated: u64,
    pub skipped_duplicates: u64,
    pub failed: u64,
    pub first_error: Option<String>,
    pub elapsed_ms: u128,
    pub cancelled: bool,
}


fn doc_to_extjson_value(doc: &Document, canonical: bool) -> serde_json::Value {
    let bson = Bson::Document(doc.clone());
    if canonical {
        bson.into_canonical_extjson()
    } else {
        bson.into_relaxed_extjson()
    }
}

fn write_json_array_doc<W: Write>(
    writer: &mut W,
    doc: &Document,
    is_first: bool,
    pretty: bool,
    canonical: bool,
) -> Result<()> {
    let val = doc_to_extjson_value(doc, canonical);
    if !is_first {
        if pretty {
            writer.write_all(b",\n")?;
        } else {
            writer.write_all(b",")?;
        }
    } else if pretty {
        writer.write_all(b"\n")?;
    }

    if pretty {
        let s = serde_json::to_string_pretty(&val)?;
        for (i, line) in s.lines().enumerate() {
            if i > 0 {
                writer.write_all(b"\n")?;
            }
            writer.write_all(b"  ")?;
            writer.write_all(line.as_bytes())?;
        }
    } else {
        serde_json::to_writer(writer, &val)?;
    }
    Ok(())
}

fn write_jsonl_doc<W: Write>(writer: &mut W, doc: &Document, canonical: bool) -> Result<()> {
    let val = doc_to_extjson_value(doc, canonical);
    serde_json::to_writer(&mut *writer, &val)?;
    writer.write_all(b"\n")?;
    Ok(())
}

fn format_bson_for_csv(val: &Bson) -> String {
    match val {
        Bson::Null | Bson::Undefined => String::new(),
        Bson::String(s) | Bson::Symbol(s) => s.clone(),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => n.to_string(),
        Bson::Double(v) => v.to_string(),
        Bson::Boolean(b) => b.to_string(),
        Bson::ObjectId(oid) => oid.to_hex(),
        Bson::DateTime(dt) => dt
            .try_to_rfc3339_string()
            .unwrap_or_else(|_| dt.to_string()),
        Bson::Decimal128(d) => d.to_string(),
        Bson::RegularExpression(re) => format!("/{}/{}", re.pattern, re.options),
        Bson::Document(_) | Bson::Array(_) => {
            let ext = val.clone().into_relaxed_extjson();
            serde_json::to_string(&ext).unwrap_or_default()
        }
        other => {
            let ext = other.clone().into_relaxed_extjson();
            serde_json::to_string(&ext).unwrap_or_default()
        }
    }
}

fn write_csv_field<W: Write>(writer: &mut W, field: &str) -> Result<()> {
    let needs_quotes =
        field.contains(',') || field.contains('"') || field.contains('\n') || field.contains('\r');
    if needs_quotes {
        writer.write_all(b"\"")?;
        for b in field.as_bytes() {
            if *b == b'"' {
                writer.write_all(b"\"\"")?;
            } else {
                writer.write_all(&[*b])?;
            }
        }
        writer.write_all(b"\"")?;
    } else {
        writer.write_all(field.as_bytes())?;
    }
    Ok(())
}

fn write_csv_row<W: Write>(writer: &mut W, cells: &[String]) -> Result<()> {
    for (idx, cell) in cells.iter().enumerate() {
        if idx > 0 {
            writer.write_all(b",")?;
        }
        write_csv_field(writer, cell)?;
    }
    writer.write_all(b"\n")?;
    Ok(())
}

#[cfg(test)]
pub fn export_documents_to_writer<W: Write>(
    docs: &[Document],
    writer: &mut W,
    format: ExportFormat,
    pretty_json: bool,
    canonical_extjson: bool,
) -> Result<()> {
    match format {
        ExportFormat::Json => {
            writer.write_all(b"[")?;
            for (idx, d) in docs.iter().enumerate() {
                write_json_array_doc(writer, d, idx == 0, pretty_json, canonical_extjson)?;
            }
            if pretty_json && !docs.is_empty() {
                writer.write_all(b"\n")?;
            }
            writer.write_all(b"]\n")?;
        }
        ExportFormat::JsonLines => {
            for d in docs {
                write_jsonl_doc(writer, d, canonical_extjson)?;
            }
        }
        ExportFormat::Csv => {
            let mut columns: Vec<String> = Vec::new();
            if docs.iter().any(|d| d.contains_key("_id")) {
                columns.push("_id".to_string());
            }
            for d in docs {
                for key in d.keys() {
                    if !columns.iter().any(|c| c == key) {
                        columns.push(key.clone());
                    }
                }
            }
            if !columns.is_empty() {
                write_csv_row(writer, &columns)?;
                for d in docs {
                    let row: Vec<String> = columns
                        .iter()
                        .map(|col| d.get(col).map(format_bson_for_csv).unwrap_or_default())
                        .collect();
                    write_csv_row(writer, &row)?;
                }
            }
        }
    }
    writer.flush()?;
    Ok(())
}

pub fn resolve_import_format(path: &Path, explicit: ImportFormat) -> ImportFormat {
    if explicit != ImportFormat::Auto {
        return explicit;
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("csv") => ImportFormat::Csv,
        Some("jsonl") | Some("ndjson") => ImportFormat::JsonLines,
        _ => ImportFormat::Json,
    }
}

pub fn parse_csv_rows(input: &str) -> Result<Vec<Vec<String>>> {
    let text = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;
    let mut field_started = false;

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }

        match c {
            '"' if !field_started => {
                in_quotes = true;
                field_started = true;
            }
            ',' => {
                row.push(std::mem::take(&mut field));
                field_started = false;
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
                field_started = false;
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
                field_started = false;
            }
            other => {
                field.push(other);
                field_started = true;
            }
        }
    }

    if in_quotes {
        bail!("CSV 中存在未闭合的双引号字段");
    }

    if field_started || !row.is_empty() {
        row.push(field);
        if !(row.len() == 1 && row[0].is_empty()) {
            rows.push(row);
        }
    }

    Ok(rows)
}

fn infer_csv_cell_bson(raw: &str, infer_types: bool) -> Bson {
    if !infer_types {
        return Bson::String(raw.to_string());
    }
    let t = raw.trim();
    if t == "true" {
        return Bson::Boolean(true);
    }
    if t == "false" {
        return Bson::Boolean(false);
    }
    let looks_plus_or_leading_zero = t.starts_with('+')
        || (t.starts_with('0') && t.len() > 1 && !t.starts_with("0."))
        || (t.starts_with("-0") && t.len() > 2 && !t.starts_with("-0."));
    if !looks_plus_or_leading_zero {
        if let Ok(n32) = t.parse::<i32>() {
            return Bson::Int32(n32);
        }
        if let Ok(n64) = t.parse::<i64>() {
            return Bson::Int64(n64);
        }
        if t.contains('.')
            && !t.eq_ignore_ascii_case("nan")
            && !t.eq_ignore_ascii_case("inf")
            && !t.eq_ignore_ascii_case("infinity")
        {
            if let Ok(f) = t.parse::<f64>() {
                if f.is_finite() {
                    return Bson::Double(f);
                }
            }
        }
    }
    if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) {
        if let Ok(b) = serde_json::from_str::<Bson>(t) {
            return b;
        }
    }
    Bson::String(raw.to_string())
}

fn read_next_csv_record<R: BufRead>(
    reader: &mut R,
    strip_bom: bool,
) -> Result<Option<Vec<String>>> {
    let mut record_buf = String::new();
    let mut in_quotes = false;
    let mut is_first_line = true;

    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            if record_buf.is_empty() {
                return Ok(None);
            }
            if in_quotes {
                bail!("CSV 中存在未闭合的双引号字段");
            }
            break;
        }
        let slice = if is_first_line && strip_bom {
            line.strip_prefix('\u{FEFF}').unwrap_or(&line)
        } else {
            line.as_str()
        };
        is_first_line = false;

        let mut chars = slice.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '"' {
                if in_quotes && chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
        }
        record_buf.push_str(slice);
        if !in_quotes {
            break;
        }
    }

    let mut rows = parse_csv_rows(&record_buf)?;
    if rows.is_empty() {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(rows.remove(0)))
}

fn csv_row_to_document(header: &[String], cells: &[String], infer_types: bool) -> Option<Document> {
    let mut doc = Document::new();
    for (i, col_name) in header.iter().enumerate() {
        let key = col_name.trim();
        if key.is_empty() {
            continue;
        }
        if let Some(cell) = cells.get(i) {
            if !cell.is_empty() {
                doc.insert(key.to_string(), infer_csv_cell_bson(cell, infer_types));
            }
        }
    }
    if doc.is_empty() {
        None
    } else {
        Some(doc)
    }
}

#[cfg(test)]
fn parse_csv_documents(input: &str, infer_types: bool) -> Result<Vec<Document>> {
    let rows = parse_csv_rows(input)?;
    let Some((header, data_rows)) = rows.split_first() else {
        return Ok(Vec::new());
    };
    if header.iter().all(|h| h.trim().is_empty()) {
        bail!("CSV 首行表头为空");
    }

    let mut docs = Vec::with_capacity(data_rows.len());
    for cells in data_rows {
        if let Some(doc) = csv_row_to_document(header, cells, infer_types) {
            docs.push(doc);
        }
    }
    Ok(docs)
}

pub fn read_documents_in_batches<F>(
    path: &Path,
    format: ImportFormat,
    csv_infer_types: bool,
    batch_size: usize,
    cancel: &AtomicBool,
    mut on_batch: F,
) -> Result<()>
where
    F: FnMut(Vec<Document>) -> Result<()>,
{
    let effective = resolve_import_format(path, format);
    let batch_size = batch_size.max(1);

    match effective {
        ImportFormat::Csv => {
            let file = File::open(path)
                .with_context(|| format!("打开 CSV 文件失败: {}", path.display()))?;
            let mut reader = BufReader::new(file);
            let mut header: Option<Vec<String>> = None;
            let mut first = true;
            while let Some(row) = read_next_csv_record(&mut reader, first)? {
                first = false;
                if row.is_empty() {
                    continue;
                }
                if row.iter().all(|h| h.trim().is_empty()) {
                    bail!("CSV 首行表头为空");
                }
                header = Some(row);
                break;
            }
            let Some(header) = header else {
                return Ok(());
            };

            let mut batch = Vec::with_capacity(batch_size);
            while let Some(row) = read_next_csv_record(&mut reader, false)? {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                if row.is_empty() {
                    continue;
                }
                if let Some(doc) = csv_row_to_document(&header, &row, csv_infer_types) {
                    batch.push(doc);
                    if batch.len() >= batch_size {
                        on_batch(std::mem::take(&mut batch))?;
                    }
                }
            }
            if !batch.is_empty() {
                on_batch(batch)?;
            }
            Ok(())
        }
        ImportFormat::JsonLines => {
            let file = File::open(path)
                .with_context(|| format!("打开 JSONL 文件失败: {}", path.display()))?;
            let reader = BufReader::new(file);
            let mut batch = Vec::with_capacity(batch_size);
            for (idx, line_res) in reader.lines().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let line_raw = line_res.with_context(|| format!("读取第 {} 行失败", idx + 1))?;
                let line = if idx == 0 {
                    line_raw.strip_prefix('\u{FEFF}').unwrap_or(&line_raw)
                } else {
                    line_raw.as_str()
                }
                .trim();
                if line.is_empty() {
                    continue;
                }
                let doc: Document = match serde_json::from_str(line) {
                    Ok(d) => d,
                    Err(json_err) => parse_mongo_doc(&strip_comments(line), "JSONL")
                        .map_err(|_| anyhow::anyhow!("第 {} 行 JSON 解析失败: {json_err}", idx + 1))?,
                };
                batch.push(doc);
                if batch.len() >= batch_size {
                    on_batch(std::mem::take(&mut batch))?;
                }
            }
            if !batch.is_empty() {
                on_batch(batch)?;
            }
            Ok(())
        }
        ImportFormat::Json | ImportFormat::Auto => {
            let first_non_ws = peek_first_non_ws_byte(path)?;
            let Some(first_byte) = first_non_ws else {
                return Ok(());
            };

            if first_byte == b'[' {
                let mut emitted_any = false;
                match stream_json_array_docs(path, batch_size, cancel, &mut emitted_any, &mut on_batch)
                {
                    Ok(()) => Ok(()),
                    Err(StreamReadError::Callback(cb_err)) => Err(cb_err),
                    Err(StreamReadError::Parse(stream_err)) => {
                        if emitted_any || cancel.load(Ordering::Relaxed) {
                            return Err(stream_err);
                        }
                        let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX);
                        if file_len > MAX_SHELL_FALLBACK_BYTES {
                            return Err(stream_err);
                        }
                        let content = std::fs::read_to_string(path)
                            .with_context(|| format!("读取文件失败: {}", path.display()))?;
                        let stripped = strip_comments(
                            content.strip_prefix('\u{FEFF}').unwrap_or(&content),
                        );
                        let docs = parse_mongo_doc_array(&stripped, "JSON")
                            .map_err(|_| stream_err)?;
                        let mut batch = Vec::with_capacity(batch_size.min(docs.len()));
                        for d in docs {
                            if cancel.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            batch.push(d);
                            if batch.len() >= batch_size {
                                on_batch(std::mem::take(&mut batch))?;
                            }
                        }
                        if !batch.is_empty() {
                            on_batch(batch)?;
                        }
                        Ok(())
                    }
                }
            } else if first_byte == b'{' {
                let mut emitted_any = false;
                match stream_json_objects(path, batch_size, cancel, &mut emitted_any, &mut on_batch)
                {
                    Ok(()) => Ok(()),
                    Err(StreamReadError::Callback(cb_err)) => Err(cb_err),
                    Err(StreamReadError::Parse(stream_err)) => {
                        if emitted_any || cancel.load(Ordering::Relaxed) {
                            return Err(stream_err);
                        }
                        let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX);
                        if file_len > MAX_SHELL_FALLBACK_BYTES {
                            return Err(stream_err);
                        }
                        let content = std::fs::read_to_string(path)
                            .with_context(|| format!("读取文件失败: {}", path.display()))?;
                        let stripped = strip_comments(
                            content.strip_prefix('\u{FEFF}').unwrap_or(&content),
                        );
                        if let Ok(doc) = parse_mongo_doc(stripped.trim(), "JSON") {
                            on_batch(vec![doc])?;
                            return Ok(());
                        }
                        let mut batch = Vec::with_capacity(batch_size);
                        let mut parsed_any = false;
                        for line in stripped.lines() {
                            if cancel.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            let doc = parse_mongo_doc(trimmed, "JSON")
                                .map_err(|_| anyhow::anyhow!("{stream_err}"))?;
                            parsed_any = true;
                            batch.push(doc);
                            if batch.len() >= batch_size {
                                on_batch(std::mem::take(&mut batch))?;
                            }
                        }
                        if !parsed_any {
                            return Err(stream_err);
                        }
                        if !batch.is_empty() {
                            on_batch(batch)?;
                        }
                        Ok(())
                    }
                }
            } else {
                bail!("无法识别的 JSON 内容：文件需以 `[`（文档数组）或 `{{`（文档对象 / JSONL）开头");
            }
        }
    }
}

fn peek_first_non_ws_byte(path: &Path) -> Result<Option<u8>> {
    let file = File::open(path).with_context(|| format!("打开文件失败: {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut buf = [0u8; 4096];
    let mut checked_bom = false;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        let mut slice = &buf[..n];
        if !checked_bom {
            checked_bom = true;
            if slice.starts_with(&[0xEF, 0xBB, 0xBF]) {
                slice = &slice[3..];
            }
        }
        for &b in slice {
            if !b.is_ascii_whitespace() {
                return Ok(Some(b));
            }
        }
    }
}

fn stream_json_array_docs<F>(
    path: &Path,
    batch_size: usize,
    cancel: &AtomicBool,
    emitted_any: &mut bool,
    on_batch: &mut F,
) -> std::result::Result<(), StreamReadError>
where
    F: FnMut(Vec<Document>) -> Result<()>,
{
    let file = File::open(path)
        .with_context(|| format!("打开 JSON 文件失败: {}", path.display()))
        .map_err(StreamReadError::Parse)?;
    let mut reader = BufReader::new(file);

    skip_bom(&mut reader).map_err(StreamReadError::Parse)?;
    skip_ascii_ws(&mut reader).map_err(StreamReadError::Parse)?;
    let mut open = [0u8; 1];
    reader
        .read_exact(&mut open)
        .map_err(|e| StreamReadError::Parse(e.into()))?;
    if open[0] != b'[' {
        return Err(StreamReadError::Parse(anyhow::anyhow!(
            "JSON 数组必须以 `[` 开头"
        )));
    }

    let mut batch = Vec::with_capacity(batch_size);
    let mut index = 0usize;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        skip_ascii_ws(&mut reader).map_err(StreamReadError::Parse)?;
        let Some(next_b) = peek_byte(&mut reader).map_err(StreamReadError::Parse)? else {
            return Err(StreamReadError::Parse(anyhow::anyhow!(
                "JSON 数组缺少闭合 `]`"
            )));
        };
        if next_b == b']' {
            let mut close = [0u8; 1];
            reader
                .read_exact(&mut close)
                .map_err(|e| StreamReadError::Parse(e.into()))?;
            break;
        }
        if index > 0 {
            if next_b != b',' {
                return Err(StreamReadError::Parse(anyhow::anyhow!(
                    "JSON 数组第 {} 个元素前缺少 `,`",
                    index + 1
                )));
            }
            let mut comma = [0u8; 1];
            reader
                .read_exact(&mut comma)
                .map_err(|e| StreamReadError::Parse(e.into()))?;
            skip_ascii_ws(&mut reader).map_err(StreamReadError::Parse)?;
            if peek_byte(&mut reader).map_err(StreamReadError::Parse)? == Some(b']') {
                let mut close = [0u8; 1];
                reader
                    .read_exact(&mut close)
                    .map_err(|e| StreamReadError::Parse(e.into()))?;
                break;
            }
        }

        let mut de = serde_json::Deserializer::from_reader(&mut reader);
        let doc: Document = serde::Deserialize::deserialize(&mut de)
            .with_context(|| format!("解析第 {} 条文档失败", index + 1))
            .map_err(StreamReadError::Parse)?;
        batch.push(doc);
        index += 1;

        if batch.len() >= batch_size {
            *emitted_any = true;
            on_batch(std::mem::take(&mut batch)).map_err(StreamReadError::Callback)?;
        }
    }

    if !batch.is_empty() {
        *emitted_any = true;
        on_batch(batch).map_err(StreamReadError::Callback)?;
    }
    Ok(())
}

fn stream_json_objects<F>(
    path: &Path,
    batch_size: usize,
    cancel: &AtomicBool,
    emitted_any: &mut bool,
    on_batch: &mut F,
) -> std::result::Result<(), StreamReadError>
where
    F: FnMut(Vec<Document>) -> Result<()>,
{
    let file = File::open(path)
        .with_context(|| format!("打开 JSON 文件失败: {}", path.display()))
        .map_err(StreamReadError::Parse)?;
    let mut reader = BufReader::new(file);
    skip_bom(&mut reader).map_err(StreamReadError::Parse)?;

    let stream = serde_json::Deserializer::from_reader(&mut reader).into_iter::<Document>();
    let mut batch = Vec::with_capacity(batch_size);
    for (idx, item) in stream.enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let doc = item
            .with_context(|| format!("解析第 {} 条 JSON 文档失败", idx + 1))
            .map_err(StreamReadError::Parse)?;
        batch.push(doc);
        if batch.len() >= batch_size {
            *emitted_any = true;
            on_batch(std::mem::take(&mut batch)).map_err(StreamReadError::Callback)?;
        }
    }
    if !batch.is_empty() {
        *emitted_any = true;
        on_batch(batch).map_err(StreamReadError::Callback)?;
    }
    Ok(())
}

fn skip_bom<R: BufRead>(reader: &mut R) -> Result<()> {
    let buf = reader.fill_buf()?;
    if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
        reader.consume(3);
    }
    Ok(())
}

fn skip_ascii_ws<R: BufRead>(reader: &mut R) -> Result<()> {
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(());
        }
        let ws_len = buf.iter().take_while(|b| b.is_ascii_whitespace()).count();
        if ws_len == 0 {
            return Ok(());
        }
        reader.consume(ws_len);
    }
}

fn peek_byte<R: BufRead>(reader: &mut R) -> Result<Option<u8>> {
    let buf = reader.fill_buf()?;
    Ok(buf.first().copied())
}


pub async fn export_collection<F>(
    client: &Client,
    opts: ExportOptions,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<ExportReport>
where
    F: FnMut(TransferProgress),
{
    let start = Instant::now();
    let filter = parse_json_object_to_doc(&opts.filter_json, "Filter", true)?.unwrap_or_default();
    let effective_limit = opts.limit.filter(|&n| n > 0);

    if let Some(parent) = opts.file_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建导出目录失败: {}", parent.display()))?;
        }
    }

    let coll = client
        .database(&opts.database)
        .collection::<Document>(&opts.collection);

    let file = File::create(&opts.file_path)
        .with_context(|| format!("创建导出文件失败: {}", opts.file_path.display()))?;
    let mut writer = BufWriter::new(file);

    let mut exported_count: u64 = 0;
    let mut cancelled = false;

    match opts.format {
        ExportFormat::Json => {
            writer.write_all(b"[")?;
            let mut action = coll.find(filter);
            if let Some(lim) = effective_limit {
                action = action.limit(lim);
            }
            let mut cursor = action.await.map_err(|e| {
                anyhow::anyhow!(
                    "查询 `{}.{}` 失败: {}",
                    opts.database,
                    opts.collection,
                    sanitize_error_message(&e.to_string())
                )
            })?;

            while cursor.advance().await.map_err(|e| {
                anyhow::anyhow!(
                    "读取导出游标失败: {}",
                    sanitize_error_message(&e.to_string())
                )
            })? {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let doc = cursor
                    .deserialize_current()
                    .map_err(|e| anyhow::anyhow!("反序列化文档失败: {e}"))?;
                write_json_array_doc(
                    &mut writer,
                    &doc,
                    exported_count == 0,
                    opts.pretty_json,
                    opts.canonical_extjson,
                )?;
                exported_count += 1;
                if exported_count.is_multiple_of(PROGRESS_EMIT_EVERY) {
                    on_progress(TransferProgress {
                        processed: exported_count,
                        ..Default::default()
                    });
                }
            }

            if opts.pretty_json && exported_count > 0 {
                writer.write_all(b"\n")?;
            }
            writer.write_all(b"]\n")?;
        }
        ExportFormat::JsonLines => {
            let mut action = coll.find(filter);
            if let Some(lim) = effective_limit {
                action = action.limit(lim);
            }
            let mut cursor = action.await.map_err(|e| {
                anyhow::anyhow!(
                    "查询 `{}.{}` 失败: {}",
                    opts.database,
                    opts.collection,
                    sanitize_error_message(&e.to_string())
                )
            })?;

            while cursor.advance().await.map_err(|e| {
                anyhow::anyhow!(
                    "读取导出游标失败: {}",
                    sanitize_error_message(&e.to_string())
                )
            })? {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let doc = cursor
                    .deserialize_current()
                    .map_err(|e| anyhow::anyhow!("反序列化文档失败: {e}"))?;
                write_jsonl_doc(&mut writer, &doc, opts.canonical_extjson)?;
                exported_count += 1;
                if exported_count.is_multiple_of(PROGRESS_EMIT_EVERY) {
                    on_progress(TransferProgress {
                        processed: exported_count,
                        ..Default::default()
                    });
                }
            }
        }
        ExportFormat::Csv => {
            let mut columns: Vec<String> = Vec::new();
            let mut has_id = false;
            {
                let mut scan_action = coll.find(filter.clone());
                if let Some(lim) = effective_limit {
                    scan_action = scan_action.limit(lim);
                }
                let mut scan_cursor = scan_action.await.map_err(|e| {
                    anyhow::anyhow!(
                        "扫描集合列头失败: {}",
                        sanitize_error_message(&e.to_string())
                    )
                })?;
                while scan_cursor.advance().await.map_err(|e| {
                    anyhow::anyhow!(
                        "读取列头游标失败: {}",
                        sanitize_error_message(&e.to_string())
                    )
                })? {
                    if cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        break;
                    }
                    let doc = scan_cursor
                        .deserialize_current()
                        .map_err(|e| anyhow::anyhow!("反序列化文档失败: {e}"))?;
                    for key in doc.keys() {
                        if key == "_id" {
                            has_id = true;
                        } else if !columns.iter().any(|c| c == key) {
                            columns.push(key.clone());
                        }
                    }
                }
            }

            if !cancelled {
                if has_id {
                    columns.insert(0, "_id".to_string());
                }
                if !columns.is_empty() {
                    write_csv_row(&mut writer, &columns)?;
                    let mut action = coll.find(filter);
                    if let Some(lim) = effective_limit {
                        action = action.limit(lim);
                    }
                    let mut cursor = action.await.map_err(|e| {
                        anyhow::anyhow!(
                            "查询 `{}.{}` 失败: {}",
                            opts.database,
                            opts.collection,
                            sanitize_error_message(&e.to_string())
                        )
                    })?;

                    while cursor.advance().await.map_err(|e| {
                        anyhow::anyhow!(
                            "读取导出游标失败: {}",
                            sanitize_error_message(&e.to_string())
                        )
                    })? {
                        if cancel.load(Ordering::Relaxed) {
                            cancelled = true;
                            break;
                        }
                        let doc = cursor
                            .deserialize_current()
                            .map_err(|e| anyhow::anyhow!("反序列化文档失败: {e}"))?;
                        let row: Vec<String> = columns
                            .iter()
                            .map(|col| doc.get(col).map(format_bson_for_csv).unwrap_or_default())
                            .collect();
                        write_csv_row(&mut writer, &row)?;
                        exported_count += 1;
                        if exported_count.is_multiple_of(PROGRESS_EMIT_EVERY) {
                            on_progress(TransferProgress {
                                processed: exported_count,
                                ..Default::default()
                            });
                        }
                    }
                }
            }
        }
    }

    writer.flush()?;
    drop(writer);

    let bytes_written = std::fs::metadata(&opts.file_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let elapsed_ms = start.elapsed().as_millis();

    tracing::info!(
        db = %opts.database,
        coll = %opts.collection,
        exported_count,
        bytes_written,
        elapsed_ms,
        cancelled,
        "集合导出结束"
    );

    Ok(ExportReport {
        exported_count,
        bytes_written,
        elapsed_ms,
        file_path: opts.file_path,
        cancelled,
    })
}

pub async fn import_collection<F>(
    client: &Client,
    opts: ImportOptions,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<ImportReport>
where
    F: FnMut(TransferProgress),
{
    let start = Instant::now();
    if !opts.file_path.exists() {
        bail!("导入文件不存在: {}", opts.file_path.display());
    }

    let coll = client
        .database(&opts.database)
        .collection::<Document>(&opts.collection);

    let (batch_tx, mut batch_rx) = tokio::sync::mpsc::channel::<Result<Vec<Document>>>(4);
    let path_clone = opts.file_path.clone();
    let format = opts.format;
    let csv_infer = opts.csv_infer_types;
    let cancel_reader = Arc::clone(&cancel);

    let reader_handle = tokio::task::spawn_blocking(move || {
        let res = read_documents_in_batches(
            &path_clone,
            format,
            csv_infer,
            IMPORT_BATCH_SIZE,
            &cancel_reader,
            |batch| {
                batch_tx
                    .blocking_send(Ok(batch))
                    .map_err(|_| anyhow::anyhow!("导入通道已关闭"))
            },
        );
        if let Err(e) = res {
            let _ = batch_tx.blocking_send(Err(e));
        }
    });

    let mut total_read: u64 = 0;
    let mut inserted: u64 = 0;
    let mut updated: u64 = 0;
    let mut skipped_duplicates: u64 = 0;
    let mut failed: u64 = 0;
    let mut first_error: Option<String> = None;
    let mut cancelled = false;

    while let Some(msg) = batch_rx.recv().await {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let batch = msg?;
        if batch.is_empty() {
            continue;
        }
        let batch_len = batch.len() as u64;
        total_read += batch_len;

        match opts.conflict_mode {
            ConflictMode::StopOnError => {
                match coll.insert_many(batch).ordered(true).await {
                    Ok(res) => {
                        inserted += res.inserted_ids.len() as u64;
                    }
                    Err(e) => {
                        let msg = sanitize_error_message(&e.to_string());
                        cancel.store(true, Ordering::Relaxed);
                        drop(batch_rx);
                        let _ = reader_handle.await;
                        bail!("导入中止（已成功插入 {inserted} 条）：{msg}");
                    }
                }
            }
            ConflictMode::SkipDuplicates => {
                match coll.insert_many(batch).ordered(false).await {
                    Ok(res) => {
                        inserted += res.inserted_ids.len() as u64;
                    }
                    Err(e) => {
                        if let ErrorKind::InsertMany(ref failure) = *e.kind {
                            let mut dup_count = 0u64;
                            let mut other_err_count = 0u64;
                            if let Some(ref write_errors) = failure.write_errors {
                                for we in write_errors {
                                    if we.code == 11000 {
                                        dup_count += 1;
                                    } else {
                                        other_err_count += 1;
                                        if first_error.is_none() {
                                            first_error = Some(sanitize_error_message(&we.message));
                                        }
                                    }
                                }
                            }
                            if let Some(ref wc_err) = failure.write_concern_error {
                                if first_error.is_none() {
                                    first_error = Some(sanitize_error_message(&wc_err.message));
                                }
                                if dup_count == 0 && other_err_count == 0 {
                                    other_err_count = batch_len;
                                }
                            }
                            let batch_failed = dup_count + other_err_count;
                            skipped_duplicates += dup_count;
                            failed += other_err_count;
                            inserted += batch_len.saturating_sub(batch_failed);
                        } else {
                            let msg = sanitize_error_message(&e.to_string());
                            cancel.store(true, Ordering::Relaxed);
                            drop(batch_rx);
                            let _ = reader_handle.await;
                            bail!("批量写入失败：{msg}");
                        }
                    }
                }
            }
            ConflictMode::Upsert => {
                let mut no_id_docs = Vec::new();
                for doc in batch {
                    if cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        break;
                    }
                    if let Some(id) = doc.get("_id").cloned() {
                        match coll
                            .replace_one(doc! { "_id": id }, doc)
                            .upsert(true)
                            .await
                        {
                            Ok(res) => {
                                if res.upserted_id.is_some() {
                                    inserted += 1;
                                } else {
                                    updated += 1;
                                }
                            }
                            Err(e) => {
                                failed += 1;
                                if first_error.is_none() {
                                    first_error = Some(sanitize_error_message(&e.to_string()));
                                }
                            }
                        }
                    } else {
                        no_id_docs.push(doc);
                    }
                }
                if !cancelled && !no_id_docs.is_empty() {
                    let n = no_id_docs.len() as u64;
                    match coll.insert_many(no_id_docs).ordered(false).await {
                        Ok(res) => inserted += res.inserted_ids.len() as u64,
                        Err(e) => {
                            if let ErrorKind::InsertMany(ref failure) = *e.kind {
                                let err_cnt = failure
                                    .write_errors
                                    .as_ref()
                                    .map(|v| v.len() as u64)
                                    .unwrap_or(0);
                                if first_error.is_none() {
                                    first_error = failure
                                        .write_errors
                                        .as_ref()
                                        .and_then(|v| v.first())
                                        .map(|we| sanitize_error_message(&we.message))
                                        .or_else(|| {
                                            failure
                                                .write_concern_error
                                                .as_ref()
                                                .map(|wc| sanitize_error_message(&wc.message))
                                        })
                                        .or_else(|| Some(sanitize_error_message(&e.to_string())));
                                }
                                let batch_failed = if err_cnt > 0 { err_cnt } else { n };
                                failed += batch_failed;
                                inserted += n.saturating_sub(batch_failed);
                            } else {
                                failed += n;
                                if first_error.is_none() {
                                    first_error = Some(sanitize_error_message(&e.to_string()));
                                }
                            }
                        }
                    }
                }
            }
        }

        on_progress(TransferProgress {
            processed: total_read,
            inserted,
            updated,
            skipped: skipped_duplicates,
            failed,
        });
    }

    drop(batch_rx);
    let _ = reader_handle.await;

    let elapsed_ms = start.elapsed().as_millis();
    tracing::info!(
        db = %opts.database,
        coll = %opts.collection,
        total_read,
        inserted,
        updated,
        skipped_duplicates,
        failed,
        elapsed_ms,
        cancelled,
        "集合导入结束"
    );

    Ok(ImportReport {
        total_read,
        inserted,
        updated,
        skipped_duplicates,
        failed,
        first_error,
        elapsed_ms,
        cancelled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::oid::ObjectId;
    use tempfile::tempdir;

    fn sample_docs() -> Vec<Document> {
        vec![
            doc! {
                "_id": ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap(),
                "name": "Alice, \"Jr\"",
                "age": 30_i32,
                "visits": 9_007_199_254_740_993_i64,
                "active": true,
                "nested": { "city": "北京" },
                "tags": ["rust", "mongo"],
            },
            doc! {
                "_id": ObjectId::parse_str("507f1f77bcf86cd799439012").unwrap(),
                "name": "Bob",
                "score": 98.5_f64,
                "note": "line1\nline2",
            },
        ]
    }

    #[test]
    fn json_array_and_jsonl_round_trip_preserve_bson_types() {
        let dir = tempdir().unwrap();
        let docs = sample_docs();

        let json_path = dir.path().join("users.json");
        {
            let mut f = File::create(&json_path).unwrap();
            export_documents_to_writer(&docs, &mut f, ExportFormat::Json, true, true).unwrap();
        }
        let mut read_back = Vec::new();
        read_documents_in_batches(
            &json_path,
            ImportFormat::Auto,
            true,
            1,
            &AtomicBool::new(false),
            |b| {
                read_back.extend(b);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(read_back, docs);

        let jsonl_path = dir.path().join("users.jsonl");
        {
            let mut f = File::create(&jsonl_path).unwrap();
            export_documents_to_writer(&docs, &mut f, ExportFormat::JsonLines, false, true)
                .unwrap();
        }
        let mut read_jsonl = Vec::new();
        read_documents_in_batches(
            &jsonl_path,
            ImportFormat::Auto,
            true,
            10,
            &AtomicBool::new(false),
            |b| {
                read_jsonl.extend(b);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(read_jsonl, docs);
    }

    #[test]
    fn auto_detects_jsonl_saved_with_json_extension_and_shell_constructors() {
        let dir = tempdir().unwrap();

        let p1 = dir.path().join("export.json");
        std::fs::write(
            &p1,
            "{\"_id\":{\"$oid\":\"507f1f77bcf86cd799439011\"},\"name\":\"A\"}\n\
             {\"_id\":{\"$oid\":\"507f1f77bcf86cd799439012\"},\"name\":\"B\"}\n",
        )
        .unwrap();
        let mut out1 = Vec::new();
        read_documents_in_batches(&p1, ImportFormat::Auto, true, 50, &AtomicBool::new(false), |b| {
            out1.extend(b);
            Ok(())
        })
        .unwrap();
        assert_eq!(out1.len(), 2);
        assert_eq!(out1[0].get_str("name").unwrap(), "A");
        assert_eq!(out1[1].get_str("name").unwrap(), "B");

        let p2 = dir.path().join("shell.json");
        std::fs::write(
            &p2,
            "[\n  { _id: ObjectId(\"507f1f77bcf86cd799439011\"), count: NumberLong(42) }\n]\n",
        )
        .unwrap();
        let mut out2 = Vec::new();
        read_documents_in_batches(&p2, ImportFormat::Auto, true, 50, &AtomicBool::new(false), |b| {
            out2.extend(b);
            Ok(())
        })
        .unwrap();
        assert_eq!(out2.len(), 1);
        assert_eq!(out2[0].get_i64("count").unwrap(), 42);
    }

    #[test]
    fn csv_export_and_import_handle_quotes_commas_newlines_and_type_inference() {
        let dir = tempdir().unwrap();
        let docs = sample_docs();
        let csv_path = dir.path().join("users.csv");

        {
            let mut f = File::create(&csv_path).unwrap();
            export_documents_to_writer(&docs, &mut f, ExportFormat::Csv, false, false).unwrap();
        }

        let mut imported = Vec::new();
        read_documents_in_batches(
            &csv_path,
            ImportFormat::Auto,
            true,
            10,
            &AtomicBool::new(false),
            |b| {
                imported.extend(b);
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(imported.len(), 2);
        assert_eq!(imported[0].get_str("name").unwrap(), "Alice, \"Jr\"");
        assert_eq!(imported[0].get_i32("age").unwrap(), 30);
        assert!(imported[0].get_bool("active").unwrap());
        assert_eq!(
            imported[0].get_document("nested").unwrap().get_str("city").unwrap(),
            "北京"
        );
        assert_eq!(imported[1].get_f64("score").unwrap(), 98.5);
        assert_eq!(imported[1].get_str("note").unwrap(), "line1\nline2");
    }

    #[test]
    fn csv_preserves_leading_zero_codes_as_strings() {
        let csv = "\u{FEFF}code,zip,qty,phone,sku,oid_like\n007,01001,12,+14155551234,507e12,1234567890123456789012e2\n";
        let docs = parse_csv_documents(csv, true).unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].get_str("code").unwrap(), "007");
        assert_eq!(docs[0].get_str("zip").unwrap(), "01001");
        assert_eq!(docs[0].get_i32("qty").unwrap(), 12);
        assert_eq!(docs[0].get_str("phone").unwrap(), "+14155551234");
        assert_eq!(docs[0].get_str("sku").unwrap(), "507e12");
        assert_eq!(
            docs[0].get_str("oid_like").unwrap(),
            "1234567890123456789012e2"
        );
    }

    #[test]
    fn streaming_fallback_never_replays_already_emitted_batches_or_callback_errors() {
        let dir = tempdir().unwrap();

        let p_later_shell = dir.path().join("later_shell.json");
        std::fs::write(
            &p_later_shell,
            "[\n  {\"name\":\"a\"},\n  {\"name\":\"b\"},\n  {\"_id\": ObjectId(\"507f1f77bcf86cd799439011\")}\n]\n",
        )
        .unwrap();
        let mut emitted = Vec::new();
        let res = read_documents_in_batches(
            &p_later_shell,
            ImportFormat::Json,
            true,
            2,
            &AtomicBool::new(false),
            |b| {
                emitted.extend(b);
                Ok(())
            },
        );
        assert!(res.is_err(), "later batch parse error must fail instead of replaying");
        assert_eq!(
            emitted.len(),
            2,
            "first batch must not be re-emitted on fallback"
        );

        let p_valid = dir.path().join("valid.json");
        std::fs::write(&p_valid, "[{\"n\":1},{\"n\":2},{\"n\":3},{\"n\":4}]\n").unwrap();
        let mut calls = 0usize;
        let res_cb = read_documents_in_batches(
            &p_valid,
            ImportFormat::Json,
            true,
            2,
            &AtomicBool::new(false),
            |_| {
                calls += 1;
                bail!("simulated write abort")
            },
        );
        assert!(res_cb.is_err());
        assert_eq!(calls, 1, "callback error must propagate immediately without fallback");

        let p_shell_jsonl = dir.path().join("shell_lines.json");
        std::fs::write(
            &p_shell_jsonl,
            "{ _id: ObjectId(\"507f1f77bcf86cd799439011\"), v: 1 }\n\
             { _id: ObjectId(\"507f1f77bcf86cd799439012\"), v: 2 }\n",
        )
        .unwrap();
        let mut shell_docs = Vec::new();
        read_documents_in_batches(
            &p_shell_jsonl,
            ImportFormat::Auto,
            true,
            10,
            &AtomicBool::new(false),
            |b| {
                shell_docs.extend(b);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(shell_docs.len(), 2);
        assert_eq!(shell_docs[1].get_i32("v").unwrap(), 2);
    }

    #[tokio::test]
    async fn dropping_bounded_rx_unblocks_reader_immediately_on_abort() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("many.jsonl");
        let mut content = String::new();
        for i in 0..3000 {
            content.push_str(&format!("{{\"n\":{i}}}\n"));
        }
        std::fs::write(&path, content).unwrap();

        let (batch_tx, mut batch_rx) = tokio::sync::mpsc::channel::<Result<Vec<Document>>>(4);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_reader = Arc::clone(&cancel);
        let path_clone = path.clone();

        let reader_handle = tokio::task::spawn_blocking(move || {
            let res = read_documents_in_batches(
                &path_clone,
                ImportFormat::JsonLines,
                true,
                100,
                &cancel_reader,
                |batch| {
                    batch_tx
                        .blocking_send(Ok(batch))
                        .map_err(|_| anyhow::anyhow!("导入通道已关闭"))
                },
            );
            if let Err(e) = res {
                let _ = batch_tx.blocking_send(Err(e));
            }
        });

        let first = batch_rx.recv().await.unwrap().unwrap();
        assert_eq!(first.len(), 100);
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        cancel.store(true, Ordering::Relaxed);
        drop(batch_rx);
        tokio::time::timeout(std::time::Duration::from_secs(2), reader_handle)
            .await
            .expect("reader must not deadlock once batch_rx is dropped")
            .unwrap();
    }
}

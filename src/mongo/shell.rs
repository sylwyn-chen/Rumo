use anyhow::{bail, Result};
use chrono::{NaiveDate, TimeZone, Utc};
use mongodb::bson::{Bson, Document};

#[derive(Debug, Clone, PartialEq)]
pub enum ShellCommand {
    Find {
        collection: String,
        filter: Document,
        projection: Option<Document>,
        sort: Option<Document>,
        limit: Option<i64>,
        skip: Option<u64>,
        count_only: bool,
        is_find_one: bool,
    },
    Aggregate {
        collection: String,
        pipeline: Vec<Document>,
        allow_disk_use: bool,
    },
    CountDocuments {
        collection: String,
        filter: Document,
    },
    EstimatedDocumentCount {
        collection: String,
    },
    Distinct {
        collection: String,
        field: String,
        filter: Document,
    },
    InsertOne {
        collection: String,
        document: Document,
    },
    InsertMany {
        collection: String,
        documents: Vec<Document>,
        ordered: bool,
    },
    UpdateOne {
        collection: String,
        filter: Document,
        update: Document,
        upsert: bool,
    },
    UpdateMany {
        collection: String,
        filter: Document,
        update: Document,
        upsert: bool,
    },
    ReplaceOne {
        collection: String,
        filter: Document,
        replacement: Document,
        upsert: bool,
    },
    DeleteOne {
        collection: String,
        filter: Document,
    },
    DeleteMany {
        collection: String,
        filter: Document,
    },
    CreateCollection {
        collection: String,
        options: Option<Document>,
    },
    CreateUser {
        user: String,
        spec: Document,
        write_concern: Option<Document>,
    },
    GetUsers {
        options: Option<Document>,
    },
    DropUser {
        user: String,
        write_concern: Option<Document>,
    },
}

pub fn default_find_statement(collection: &str) -> String {
    let escaped = collection.replace('\\', "\\\\").replace('\'', "\\'");
    format!("db.getCollection('{escaped}').find({{}})")
}

#[allow(dead_code)]
pub fn default_aggregate_statement(collection: &str) -> String {
    let escaped = collection.replace('\\', "\\\\").replace('\'', "\\'");
    format!(
        "db.getCollection('{escaped}').aggregate([\n  {{ $match: {{}} }},\n  {{ $limit: 50 }}\n])"
    )
}

pub fn parse_shell_statement(input: &str, default_collection: &str) -> Result<ShellCommand> {
    let stripped = strip_comments(input);
    let trimmed = stripped.trim().trim_end_matches(';').trim();

    if trimmed.is_empty() {
        return Ok(ShellCommand::Find {
            collection: default_collection.to_string(),
            filter: Document::new(),
            projection: None,
            sort: None,
            limit: None,
            skip: None,
            count_only: false,
            is_find_one: false,
        });
    }

    if trimmed.starts_with('{') {
        let filter = parse_mongo_doc(trimmed, "Filter")?;
        return Ok(ShellCommand::Find {
            collection: default_collection.to_string(),
            filter,
            projection: None,
            sort: None,
            limit: None,
            skip: None,
            count_only: false,
            is_find_one: false,
        });
    }

    if trimmed.starts_with('[') {
        let pipeline = parse_mongo_doc_array(trimmed, "Pipeline")?;
        return Ok(ShellCommand::Aggregate {
            collection: default_collection.to_string(),
            pipeline,
            allow_disk_use: false,
        });
    }

    if let Some(db_cmd) = try_parse_db_command(trimmed)? {
        return Ok(db_cmd);
    }

    let (collection, rest) = parse_collection_target(trimmed, default_collection)?;
    let calls = parse_method_chain(rest)?;
    if calls.is_empty() {
        bail!("缺少方法调用，例如 .find({{}}) 或 .aggregate([...])");
    }

    let primary = &calls[0];
    match primary.name.as_str() {
        "find" | "findOne" => {
            let is_find_one = primary.name == "findOne";
            let filter = match primary.args.first() {
                Some(arg) if !arg.trim().is_empty() => parse_mongo_doc(arg, "Filter")?,
                _ => Document::new(),
            };
            let mut projection = match primary.args.get(1) {
                Some(arg) if !arg.trim().is_empty() => Some(parse_mongo_doc(arg, "Projection")?),
                _ => None,
            };
            let mut sort: Option<Document> = None;
            let mut limit: Option<i64> = if is_find_one { Some(1) } else { None };
            let mut skip: Option<u64> = None;
            let mut count_only = false;

            if is_find_one && !calls[1..].is_empty() {
                bail!("findOne() 返回单条文档而非游标，不支持链式方法 `.{}()`", calls[1].name);
            }

            for chained in &calls[1..] {
                match chained.name.as_str() {
                    "sort" => {
                        let arg = chained
                            .args
                            .first()
                            .ok_or_else(|| anyhow::anyhow!(".sort() 需要排序对象参数"))?;
                        sort = Some(parse_mongo_doc(arg, "Sort")?);
                    }
                    "projection" | "project" => {
                        let arg = chained
                            .args
                            .first()
                            .ok_or_else(|| anyhow::anyhow!(".projection() 需要投影对象参数"))?;
                        projection = Some(parse_mongo_doc(arg, "Projection")?);
                    }
                    "limit" => {
                        let arg = chained
                            .args
                            .first()
                            .ok_or_else(|| anyhow::anyhow!(".limit() 需要整数参数"))?;
                        let n: i64 = arg
                            .trim()
                            .parse()
                            .map_err(|_| anyhow::anyhow!(".limit() 参数必须是整数: {arg}"))?;
                        if n < 0 {
                            bail!(".limit() 参数不能为负数: {n}");
                        }
                        limit = Some(n);
                    }
                    "skip" => {
                        let arg = chained
                            .args
                            .first()
                            .ok_or_else(|| anyhow::anyhow!(".skip() 需要非负整数参数"))?;
                        let n: u64 = arg
                            .trim()
                            .parse()
                            .map_err(|_| anyhow::anyhow!(".skip() 参数必须是非负整数: {arg}"))?;
                        skip = Some(n);
                    }
                    "count" => {
                        count_only = true;
                    }
                    "pretty" | "toArray" | "noCursorTimeout" => {
                    }
                    other => {
                        bail!("不支持的链式方法: .{other}()");
                    }
                }
            }

            Ok(ShellCommand::Find {
                collection,
                filter,
                projection,
                sort,
                limit,
                skip,
                count_only,
                is_find_one,
            })
        }
        "aggregate" => {
            let pipeline_arg = primary
                .args
                .first()
                .ok_or_else(|| anyhow::anyhow!(".aggregate() 需要管道数组参数，例如 [{{ $match: {{}} }}]"))?;
            let pipeline = parse_mongo_doc_array(pipeline_arg, "Pipeline")?;
            let mut allow_disk_use = false;
            if let Some(opts_arg) = primary.args.get(1) {
                if !opts_arg.trim().is_empty() {
                    let opts = parse_mongo_doc(opts_arg, "Aggregate Options")?;
                    if let Ok(v) = opts.get_bool("allowDiskUse") {
                        allow_disk_use = v;
                    }
                }
            }
            for chained in &calls[1..] {
                match chained.name.as_str() {
                    "pretty" | "toArray" => {}
                    "allowDiskUse" => {
                        allow_disk_use = chained
                            .args
                            .first()
                            .map(|s| s.trim() != "false")
                            .unwrap_or(true);
                    }
                    other => bail!("aggregate 后不支持链式方法: .{other}()"),
                }
            }
            Ok(ShellCommand::Aggregate {
                collection,
                pipeline,
                allow_disk_use,
            })
        }
        "countDocuments" | "count" => {
            reject_trailing_chain(primary.name.as_str(), &calls[1..])?;
            reject_unsupported_options(primary.name.as_str(), primary.args.get(1), &[])?;
            let filter = match primary.args.first() {
                Some(arg) if !arg.trim().is_empty() => parse_mongo_doc(arg, "Filter")?,
                _ => Document::new(),
            };
            Ok(ShellCommand::CountDocuments { collection, filter })
        }
        "estimatedDocumentCount" => {
            reject_trailing_chain("estimatedDocumentCount", &calls[1..])?;
            Ok(ShellCommand::EstimatedDocumentCount { collection })
        }
        "distinct" => {
            reject_trailing_chain("distinct", &calls[1..])?;
            reject_unsupported_options("distinct", primary.args.get(2), &[])?;
            let field_arg = primary
                .args
                .first()
                .ok_or_else(|| anyhow::anyhow!(".distinct() 需要字段名字符串参数"))?;
            let field = parse_js_string_literal(field_arg)?;
            let filter = match primary.args.get(1) {
                Some(arg) if !arg.trim().is_empty() => parse_mongo_doc(arg, "Filter")?,
                _ => Document::new(),
            };
            Ok(ShellCommand::Distinct {
                collection,
                field,
                filter,
            })
        }
        "insertOne" | "insert" => {
            reject_trailing_chain(primary.name.as_str(), &calls[1..])?;
            let doc_arg = primary
                .args
                .first()
                .ok_or_else(|| anyhow::anyhow!(".insertOne() 需要文档参数"))?;
            if doc_arg.trim().starts_with('[') {
                let ordered = parse_ordered_option(primary.args.get(1))?;
                let documents = parse_mongo_doc_array(doc_arg, "Documents")?;
                Ok(ShellCommand::InsertMany {
                    collection,
                    documents,
                    ordered,
                })
            } else {
                reject_unsupported_options(primary.name.as_str(), primary.args.get(1), &[])?;
                let document = parse_mongo_doc(doc_arg, "Document")?;
                Ok(ShellCommand::InsertOne {
                    collection,
                    document,
                })
            }
        }
        "insertMany" => {
            reject_trailing_chain("insertMany", &calls[1..])?;
            let arr_arg = primary
                .args
                .first()
                .ok_or_else(|| anyhow::anyhow!(".insertMany() 需要文档数组参数"))?;
            let ordered = parse_ordered_option(primary.args.get(1))?;
            let documents = parse_mongo_doc_array(arr_arg, "Documents")?;
            Ok(ShellCommand::InsertMany {
                collection,
                documents,
                ordered,
            })
        }
        "updateOne" | "updateMany" => {
            reject_trailing_chain(primary.name.as_str(), &calls[1..])?;
            let filter_arg = primary
                .args
                .first()
                .ok_or_else(|| anyhow::anyhow!(".{}() 需要 filter 和 update 参数", primary.name))?;
            let update_arg = primary
                .args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!(".{}() 缺少第二个 update 参数", primary.name))?;
            let filter = parse_mongo_doc(filter_arg, "Filter")?;
            let update = parse_mongo_doc(update_arg, "Update")?;
            let upsert = parse_upsert_option(primary.name.as_str(), primary.args.get(2))?;
            if primary.name == "updateOne" {
                Ok(ShellCommand::UpdateOne {
                    collection,
                    filter,
                    update,
                    upsert,
                })
            } else {
                Ok(ShellCommand::UpdateMany {
                    collection,
                    filter,
                    update,
                    upsert,
                })
            }
        }
        "replaceOne" => {
            reject_trailing_chain("replaceOne", &calls[1..])?;
            let filter_arg = primary
                .args
                .first()
                .ok_or_else(|| anyhow::anyhow!(".replaceOne() 需要 filter 和 replacement 参数"))?;
            let repl_arg = primary
                .args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!(".replaceOne() 缺少 replacement 参数"))?;
            let filter = parse_mongo_doc(filter_arg, "Filter")?;
            let replacement = parse_mongo_doc(repl_arg, "Replacement")?;
            let upsert = parse_upsert_option("replaceOne", primary.args.get(2))?;
            Ok(ShellCommand::ReplaceOne {
                collection,
                filter,
                replacement,
                upsert,
            })
        }
        "deleteOne" => {
            reject_trailing_chain("deleteOne", &calls[1..])?;
            reject_unsupported_options("deleteOne", primary.args.get(1), &[])?;
            let filter_arg = primary
                .args
                .first()
                .ok_or_else(|| anyhow::anyhow!(".deleteOne() 需要 filter 参数"))?;
            let filter = parse_mongo_doc(filter_arg, "Filter")?;
            Ok(ShellCommand::DeleteOne { collection, filter })
        }
        "deleteMany" => {
            reject_trailing_chain("deleteMany", &calls[1..])?;
            reject_unsupported_options("deleteMany", primary.args.get(1), &[])?;
            let filter_arg = primary
                .args
                .first()
                .ok_or_else(|| anyhow::anyhow!(".deleteMany() 需要 filter 参数"))?;
            let filter = parse_mongo_doc(filter_arg, "Filter")?;
            Ok(ShellCommand::DeleteMany { collection, filter })
        }
        other => {
            bail!(
                "暂不支持方法 `.{other}()`。支持：find / findOne / aggregate / countDocuments / distinct / insertOne / insertMany / updateOne / updateMany / replaceOne / deleteOne / deleteMany"
            );
        }
    }
}

fn reject_trailing_chain(method: &str, trailing: &[MethodCall]) -> Result<()> {
    if let Some(first) = trailing.first() {
        bail!(".{method}() 后不支持链式方法 `.{}()`", first.name);
    }
    Ok(())
}

fn reject_unsupported_options(
    method: &str,
    opt_arg: Option<&String>,
    allowed: &[&str],
) -> Result<Option<Document>> {
    let Some(raw) = opt_arg else {
        return Ok(None);
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let doc = parse_mongo_doc(raw, "Options")?;
    for key in doc.keys() {
        if !allowed.iter().any(|k| k == key) {
            bail!(".{method}() 暂不支持选项 `{key}`，为避免语义偏差已中止执行");
        }
    }
    Ok(Some(doc))
}

fn parse_upsert_option(method: &str, opt_arg: Option<&String>) -> Result<bool> {
    let Some(doc) = reject_unsupported_options(method, opt_arg, &["upsert"])? else {
        return Ok(false);
    };
    Ok(doc.get_bool("upsert").unwrap_or(false))
}

fn parse_ordered_option(opt_arg: Option<&String>) -> Result<bool> {
    let Some(doc) = reject_unsupported_options("insertMany", opt_arg, &["ordered"])? else {
        return Ok(true);
    };
    Ok(doc.get_bool("ordered").unwrap_or(true))
}

#[derive(Debug)]
struct MethodCall {
    name: String,
    args: Vec<String>,
}

fn try_parse_db_command(input: &str) -> Result<Option<ShellCommand>> {
    let Some(after_db) = input.strip_prefix("db") else {
        return Ok(None);
    };
    let rest = after_db.trim_start();
    let Some(after_dot) = rest.strip_prefix('.') else {
        return Ok(None);
    };
    let after_dot = after_dot.trim_start();
    let name_end = after_dot
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(after_dot.len());
    if name_end == 0 {
        return Ok(None);
    }
    let method = &after_dot[..name_end];
    if !matches!(method, "createCollection" | "createUser" | "getUsers" | "dropUser") {
        return Ok(None);
    }
    let after_ws = after_dot[name_end..].trim_start();
    let Some(after_open) = after_ws.strip_prefix('(') else {
        return Ok(None);
    };

    let close = find_matching_delimiter(after_open, '(', ')')
        .ok_or_else(|| anyhow::anyhow!("{method}( 缺少匹配的 `)`"))?;
    let args_str = &after_open[..close];
    let trailing = after_open[close + 1..].trim();
    if !trailing.is_empty() {
        let trailing_calls = parse_method_chain(trailing)?;
        reject_trailing_chain(method, &trailing_calls)?;
        bail!("{method}() 后存在多余内容: `{trailing}`");
    }

    let args = split_top_level_args(args_str);

    match method {
        "createCollection" => {
            if args.is_empty() || args[0].trim().is_empty() {
                bail!("db.createCollection() 需要集合名称字符串参数，例如 db.createCollection('users')");
            }
            if args.len() > 2 {
                bail!("db.createCollection() 最多接受 2 个参数（name, options）");
            }

            let collection = parse_js_string_literal(&args[0])?;
            crate::mongo::connection::validate_collection_name(&collection)
                .map_err(|e| anyhow::anyhow!("{e}"))?;

            let options = match args.get(1) {
                Some(raw) if !raw.trim().is_empty() => {
                    let opts = parse_mongo_doc(raw, "CreateCollection Options")?;
                    if opts.contains_key("create") {
                        bail!("db.createCollection() 选项中不能包含保留键 `create`");
                    }
                    Some(opts)
                }
                _ => None,
            };

            Ok(Some(ShellCommand::CreateCollection {
                collection,
                options,
            }))
        }
        "createUser" => {
            if args.is_empty() || args[0].trim().is_empty() {
                bail!(
                    "db.createUser() 需要用户配置对象，例如 db.createUser({{ user: 'app', pwd: '...', roles: [{{ role: 'readWrite', db: 'mydb' }}] }})"
                );
            }
            if args.len() > 2 {
                bail!("db.createUser() 最多接受 2 个参数（userDoc, writeConcern）");
            }
            let spec = parse_mongo_doc(&args[0], "User")?;
            if spec.contains_key("createUser") {
                bail!("db.createUser() 参数中不能包含保留键 `createUser`");
            }
            let user = spec
                .get_str("user")
                .map_err(|_| anyhow::anyhow!("db.createUser() 参数必须包含字符串类型的 `user` 字段"))?
                .trim()
                .to_string();
            if user.is_empty() {
                bail!("db.createUser() 中的 `user` 不能为空");
            }
            if let Some(pwd_val) = spec.get("pwd") {
                match pwd_val.as_str() {
                    Some(s) if !s.is_empty() => {}
                    _ => bail!("db.createUser() 中的 `pwd` 必须是非空字符串"),
                }
            }
            if spec.get_array("roles").is_err() {
                bail!("db.createUser() 参数必须包含数组类型的 `roles` 字段");
            }
            let write_concern = match args.get(1) {
                Some(raw) if !raw.trim().is_empty() => {
                    Some(parse_mongo_doc(raw, "WriteConcern")?)
                }
                _ => None,
            };
            Ok(Some(ShellCommand::CreateUser {
                user,
                spec,
                write_concern,
            }))
        }
        "getUsers" => {
            if args.len() > 1 {
                bail!("db.getUsers() 最多接受 1 个选项参数");
            }
            let options = match args.first() {
                Some(raw) if !raw.trim().is_empty() => {
                    let opts = parse_mongo_doc(raw, "GetUsers Options")?;
                    if opts.contains_key("usersInfo") {
                        bail!("db.getUsers() 选项中不能包含保留键 `usersInfo`");
                    }
                    Some(opts)
                }
                _ => None,
            };
            Ok(Some(ShellCommand::GetUsers { options }))
        }
        "dropUser" => {
            if args.is_empty() || args[0].trim().is_empty() {
                bail!("db.dropUser() 需要用户名字符串参数，例如 db.dropUser('app_user')");
            }
            if args.len() > 2 {
                bail!("db.dropUser() 最多接受 2 个参数（username, writeConcern）");
            }
            let user = parse_js_string_literal(&args[0])?;
            if user.trim().is_empty() {
                bail!("db.dropUser() 中的用户名不能为空");
            }
            let write_concern = match args.get(1) {
                Some(raw) if !raw.trim().is_empty() => {
                    Some(parse_mongo_doc(raw, "WriteConcern")?)
                }
                _ => None,
            };
            Ok(Some(ShellCommand::DropUser {
                user,
                write_concern,
            }))
        }
        _ => Ok(None),
    }
}

fn parse_collection_target<'a>(input: &'a str, default_collection: &str) -> Result<(String, &'a str)> {
    let rest = input
        .strip_prefix("db")
        .ok_or_else(|| {
            anyhow::anyhow!("语句需以 `db.` 开头（例如 db.getCollection('{default_collection}').find({{}})）")
        })?
        .trim_start();

    if let Some(after_bracket) = rest.strip_prefix('[') {
        let close = find_matching_delimiter(after_bracket, '[', ']')
            .ok_or_else(|| anyhow::anyhow!("缺少匹配的 `]`"))?;
        let inner = &after_bracket[..close];
        let coll = parse_js_string_literal(inner)?;
        return Ok((coll, after_bracket[close + 1..].trim_start()));
    }

    let after_dot = rest
        .strip_prefix('.')
        .ok_or_else(|| anyhow::anyhow!("`db` 后缺少 `.` 或 `[`"))?
        .trim_start();

    if let Some(after_get) = after_dot.strip_prefix("getCollection") {
        let after_ws = after_get.trim_start();
        if let Some(after_paren) = after_ws.strip_prefix('(') {
            let close = find_matching_delimiter(after_paren, '(', ')')
                .ok_or_else(|| anyhow::anyhow!("getCollection( 缺少匹配的 `)`"))?;
            let inner = &after_paren[..close];
            let coll = parse_js_string_literal(inner)?;
            return Ok((coll, after_paren[close + 1..].trim_start()));
        }
    }

    let ident_end = after_dot
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(after_dot.len());
    if ident_end == 0 {
        bail!("无法识别集合名");
    }
    let coll = after_dot[..ident_end].to_string();
    Ok((coll, after_dot[ident_end..].trim_start()))
}

fn parse_method_chain(mut rest: &str) -> Result<Vec<MethodCall>> {
    let mut calls = Vec::new();
    while !rest.is_empty() {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let after_dot = rest
            .strip_prefix('.')
            .ok_or_else(|| anyhow::anyhow!("预期 `.method(...)`，但遇到: `{rest}`"))?
            .trim_start();

        let name_end = after_dot
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(after_dot.len());
        if name_end == 0 {
            bail!("`.` 后缺少方法名");
        }
        let name = after_dot[..name_end].to_string();
        let after_name = after_dot[name_end..].trim_start();
        let after_open = after_name
            .strip_prefix('(')
            .ok_or_else(|| anyhow::anyhow!("方法 `.{name}` 后缺少 `(`"))?;

        let close = find_matching_delimiter(after_open, '(', ')')
            .ok_or_else(|| anyhow::anyhow!("方法 `.{name}(` 缺少匹配的 `)`"))?;
        let args_str = &after_open[..close];
        let args = split_top_level_args(args_str);
        calls.push(MethodCall { name, args });
        rest = after_open[close + 1..].trim_start();
    }
    Ok(calls)
}

fn try_skip_regex_literal(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&b'/') {
        return None;
    }
    if matches!(bytes.get(start + 1), Some(b'/') | Some(b'*') | None) {
        return None;
    }
    let mut i = start + 1;
    let mut in_class = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' || b == b'\r' {
            return None;
        }
        if b == b'\\' {
            i += 1;
            if i < bytes.len() {
                i = next_char_boundary(s, i);
            }
            continue;
        }
        if b == b'[' {
            in_class = true;
        } else if b == b']' {
            in_class = false;
        } else if b == b'/' && !in_class {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            return Some(i);
        }
        i = next_char_boundary(s, i);
    }
    None
}

fn find_matching_delimiter(s: &str, open: char, close: char) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut depth = 1usize;
    let mut in_string: Option<u8> = None;
    let mut prev_allows_regex = true;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_string {
            if b == b'\\' {
                i += 1;
                if i < bytes.len() {
                    i = next_char_boundary(s, i);
                }
                continue;
            }
            if b == q {
                in_string = None;
            }
            i = next_char_boundary(s, i);
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            in_string = Some(b);
            prev_allows_regex = false;
            i += 1;
            continue;
        }
        if b == b'/' && prev_allows_regex {
            if let Some(end_re) = try_skip_regex_literal(s, i) {
                i = end_re;
                prev_allows_regex = false;
                continue;
            }
        }
        if b == open as u8 {
            depth += 1;
            prev_allows_regex = true;
        } else if b == close as u8 {
            depth -= 1;
            prev_allows_regex = false;
            if depth == 0 {
                return Some(i);
            }
        } else {
            prev_allows_regex = matches!(b, b'(' | b'[' | b'{' | b',' | b':' | b'=' | b'!');
        }
        i = next_char_boundary(s, i);
    }
    None
}

fn split_top_level_args(s: &str) -> Vec<String> {
    if s.trim().is_empty() {
        return Vec::new();
    }
    let bytes = s.as_bytes();
    let mut args = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut paren = 0usize;
    let mut brace = 0usize;
    let mut bracket = 0usize;
    let mut in_string: Option<u8> = None;
    let mut prev_allows_regex = true;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_string {
            if b == b'\\' {
                i += 1;
                if i < bytes.len() {
                    i = next_char_boundary(s, i);
                }
                continue;
            }
            if b == q {
                in_string = None;
            }
            i = next_char_boundary(s, i);
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && prev_allows_regex {
            if let Some(end_re) = try_skip_regex_literal(s, i) {
                i = end_re;
                prev_allows_regex = false;
                continue;
            }
        }
        match b {
            b'\'' | b'"' => {
                in_string = Some(b);
                prev_allows_regex = false;
            }
            b'(' => {
                paren += 1;
                prev_allows_regex = true;
            }
            b')' => {
                paren = paren.saturating_sub(1);
                prev_allows_regex = false;
            }
            b'{' => {
                brace += 1;
                prev_allows_regex = true;
            }
            b'}' => {
                brace = brace.saturating_sub(1);
                prev_allows_regex = false;
            }
            b'[' => {
                bracket += 1;
                prev_allows_regex = true;
            }
            b']' => {
                bracket = bracket.saturating_sub(1);
                prev_allows_regex = false;
            }
            b',' if paren == 0 && brace == 0 && bracket == 0 => {
                args.push(s[start..i].trim().to_string());
                start = i + 1;
                prev_allows_regex = true;
            }
            _ => {
                prev_allows_regex = matches!(b, b':' | b',' | b'=' | b'!');
            }
        }
        i = next_char_boundary(s, i);
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        args.push(tail.to_string());
    }
    args
}

pub fn strip_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string: Option<u8> = None;
    let mut prev_allows_regex = true;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_string {
            if b == b'\\' && i + 1 < bytes.len() {
                let ch_end = next_char_boundary(input, i + 1);
                out.push_str(&input[i..ch_end]);
                i = ch_end;
                continue;
            }
            if b == q {
                in_string = None;
            }
            let ch_end = next_char_boundary(input, i);
            out.push_str(&input[i..ch_end]);
            i = ch_end;
            continue;
        }

        if b.is_ascii_whitespace() {
            out.push(b as char);
            i += 1;
            continue;
        }

        if b == b'\'' || b == b'"' {
            in_string = Some(b);
            prev_allows_regex = false;
            out.push(b as char);
            i += 1;
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            if !closed {
                if i < bytes.len() && bytes[i] == b'\n' {
                    out.push('\n');
                }
                i = bytes.len();
            }
            continue;
        }

        if b == b'/' && prev_allows_regex {
            if let Some(end_re) = try_skip_regex_literal(input, i) {
                out.push_str(&input[i..end_re]);
                i = end_re;
                prev_allows_regex = false;
                continue;
            }
        }

        prev_allows_regex = matches!(b, b'(' | b'[' | b'{' | b',' | b':' | b'=' | b'!');
        let ch_end = next_char_boundary(input, i);
        out.push_str(&input[i..ch_end]);
        i = ch_end;
    }

    out
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut next = idx + 1;
    while next < s.len() && !s.is_char_boundary(next) {
        next += 1;
    }
    next
}

fn parse_js_string_literal(raw: &str) -> Result<String> {
    let t = raw.trim();
    if t.len() < 2 {
        bail!("无效字符串字面量: {t}");
    }
    let quote = t.as_bytes()[0];
    if (quote != b'\'' && quote != b'"') || t.as_bytes()[t.len() - 1] != quote {
        bail!("字符串需用单引号或双引号包裹: {t}");
    }
    let json_str = js_string_to_json_string(t)?;
    let parsed: String = serde_json::from_str(&json_str)
        .map_err(|e| anyhow::anyhow!("解析字符串失败: {e}"))?;
    Ok(parsed)
}

fn js_string_to_json_string(lit: &str) -> Result<String> {
    let quote = lit.as_bytes()[0];
    if quote == b'"' {
        return Ok(lit.to_string());
    }
    let inner = &lit[1..lit.len() - 1];
    let mut out = String::with_capacity(lit.len() + 2);
    out.push('"');
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('\'') => out.push('\''),
                Some('"') => out.push_str("\\\""),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => bail!("字符串末尾存在孤立转义符 `\\`"),
            },
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out.push('"');
    Ok(out)
}


#[derive(Debug, Clone, PartialEq)]
enum JsToken {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Colon,
    Comma,
    StringLit(String),
    Number(String),
    Ident(String),
    Regex(String, String),
}

fn tokenize_js(input: &str) -> Result<Vec<JsToken>> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'{' => {
                tokens.push(JsToken::LBrace);
                i += 1;
            }
            b'}' => {
                tokens.push(JsToken::RBrace);
                i += 1;
            }
            b'[' => {
                tokens.push(JsToken::LBracket);
                i += 1;
            }
            b']' => {
                tokens.push(JsToken::RBracket);
                i += 1;
            }
            b'(' => {
                tokens.push(JsToken::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(JsToken::RParen);
                i += 1;
            }
            b':' => {
                tokens.push(JsToken::Colon);
                i += 1;
            }
            b',' => {
                tokens.push(JsToken::Comma);
                i += 1;
            }
            b'"' | b'\'' => {
                let start = i;
                let q = b;
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 1;
                        if i < bytes.len() {
                            i = next_char_boundary(input, i);
                        }
                        continue;
                    }
                    if bytes[i] == q {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    bail!("存在未闭合的字符串字面量");
                }
                let normalized = js_string_to_json_string(&input[start..i])?;
                tokens.push(JsToken::StringLit(normalized));
            }
            b'/' => {
                i += 1;
                let pat_start = i;
                let mut closed = false;
                let mut in_class = false;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'[' {
                        in_class = true;
                    } else if bytes[i] == b']' {
                        in_class = false;
                    } else if bytes[i] == b'/' && !in_class {
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    bail!("存在未闭合的正则表达式字面量");
                }
                let pattern = input[pat_start..i].to_string();
                i += 1;
                let flag_start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let flags = input[flag_start..i].to_string();
                tokens.push(JsToken::Regex(pattern, flags));
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                if b == b'-' {
                    i += 1;
                }
                while i < bytes.len()
                    && (bytes[i].is_ascii_digit()
                        || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
                {
                    if matches!(bytes[i], b'+' | b'-')
                        && !matches!(bytes[i - 1], b'e' | b'E')
                    {
                        break;
                    }
                    i += 1;
                }
                tokens.push(JsToken::Number(input[start..i].to_string()));
            }
            _ => {
                let ch = input[i..].chars().next().unwrap();
                if ch.is_alphabetic() || ch == '_' || ch == '$' {
                    let start = i;
                    i += ch.len_utf8();
                    while i < bytes.len() {
                        let c2 = input[i..].chars().next().unwrap();
                        if c2.is_alphanumeric() || c2 == '_' || c2 == '$' {
                            i += c2.len_utf8();
                        } else {
                            break;
                        }
                    }
                    tokens.push(JsToken::Ident(input[start..i].to_string()));
                } else {
                    bail!("无法识别的字符 `{ch}`");
                }
            }
        }
    }

    Ok(tokens)
}

const MAX_PARSE_DEPTH: usize = 128;

struct JsToExtJson {
    tokens: Vec<JsToken>,
    pos: usize,
    out: String,
    in_ctor_args: bool,
    depth: usize,
}

impl JsToExtJson {
    fn convert(input: &str) -> Result<String> {
        let tokens = tokenize_js(input)?;
        let mut conv = Self {
            tokens,
            pos: 0,
            out: String::with_capacity(input.len() + 32),
            in_ctor_args: false,
            depth: 0,
        };
        conv.parse_value()?;
        if conv.pos != conv.tokens.len() {
            bail!("表达式末尾存在多余内容");
        }
        Ok(conv.out)
    }

    fn enter_nested(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            bail!("表达式嵌套层级超过上限（最多 {MAX_PARSE_DEPTH} 层）");
        }
        Ok(())
    }

    fn exit_nested(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn peek(&self) -> Option<&JsToken> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<JsToken> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn parse_value(&mut self) -> Result<()> {
        let Some(tok) = self.next() else {
            bail!("预期一个值，但表达式已结束");
        };
        match tok {
            JsToken::LBrace => {
                self.enter_nested()?;
                let res = self.parse_object();
                self.exit_nested();
                res
            }
            JsToken::LBracket => {
                self.enter_nested()?;
                let res = self.parse_array();
                self.exit_nested();
                res
            }
            JsToken::StringLit(s) => {
                self.out.push_str(&s);
                Ok(())
            }
            JsToken::Number(n) => {
                if !self.in_ctor_args
                    && n.starts_with('-')
                    && !n.contains('.')
                    && !n.contains('e')
                    && !n.contains('E')
                {
                    if let Ok(v) = n.parse::<i32>() {
                        self.out.push_str("{\"$numberInt\":\"");
                        self.out.push_str(&v.to_string());
                        self.out.push_str("\"}");
                        return Ok(());
                    }
                }
                self.out.push_str(&n);
                Ok(())
            }
            JsToken::Regex(pattern, options) => {
                let obj = serde_json::json!({
                    "$regularExpression": {
                        "pattern": pattern,
                        "options": options
                    }
                });
                self.out.push_str(&obj.to_string());
                Ok(())
            }
            JsToken::Ident(ident) => {
                if ident == "new" {
                    let Some(JsToken::Ident(ctor)) = self.next() else {
                        bail!("`new` 后缺少构造函数名（例如 new Date(...) / new ObjectId(...)）");
                    };
                    self.enter_nested()?;
                    let res = self.parse_bson_constructor(&ctor);
                    self.exit_nested();
                    return res;
                }
                match ident.as_str() {
                    "true" | "false" | "null" => {
                        self.out.push_str(&ident);
                        Ok(())
                    }
                    "undefined" => {
                        self.out.push_str("null");
                        Ok(())
                    }
                    _ => {
                        if matches!(self.peek(), Some(JsToken::LParen)) {
                            self.enter_nested()?;
                            let res = self.parse_bson_constructor(&ident);
                            self.exit_nested();
                            res
                        } else {
                            bail!("未知标识符 `{ident}`（字符串请用引号包裹）");
                        }
                    }
                }
            }
            other => bail!("语法错误，意外的符号: {other:?}"),
        }
    }

    fn parse_object(&mut self) -> Result<()> {
        self.out.push('{');
        let mut first = true;
        loop {
            if matches!(self.peek(), Some(JsToken::RBrace)) {
                self.next();
                break;
            }
            if !first {
                match self.next() {
                    Some(JsToken::Comma) => {
                        if matches!(self.peek(), Some(JsToken::RBrace)) {
                            self.next();
                            break;
                        }
                    }
                    Some(other) => bail!("对象字段间缺少 `,`，遇到: {other:?}"),
                    None => bail!("对象缺少闭合 `}}`"),
                }
                self.out.push(',');
            }
            first = false;

            match self.next() {
                Some(JsToken::StringLit(s)) => self.out.push_str(&s),
                Some(JsToken::Ident(id)) => {
                    let quoted = serde_json::to_string(&id)?;
                    self.out.push_str(&quoted);
                }
                Some(JsToken::Number(n)) => {
                    let quoted = serde_json::to_string(&n)?;
                    self.out.push_str(&quoted);
                }
                Some(other) => bail!("对象键名无效: {other:?}"),
                None => bail!("对象缺少键名或闭合 `}}`"),
            }

            if !matches!(self.next(), Some(JsToken::Colon)) {
                bail!("对象键名后缺少 `:`");
            }
            self.out.push(':');
            self.parse_value()?;
        }
        self.out.push('}');
        Ok(())
    }

    fn parse_array(&mut self) -> Result<()> {
        self.out.push('[');
        let mut first = true;
        loop {
            if matches!(self.peek(), Some(JsToken::RBracket)) {
                self.next();
                break;
            }
            if !first {
                match self.next() {
                    Some(JsToken::Comma) => {
                        if matches!(self.peek(), Some(JsToken::RBracket)) {
                            self.next();
                            break;
                        }
                    }
                    Some(other) => bail!("数组元素间缺少 `,`，遇到: {other:?}"),
                    None => bail!("数组缺少闭合 `]`"),
                }
                self.out.push(',');
            }
            first = false;
            self.parse_value()?;
        }
        self.out.push(']');
        Ok(())
    }

    fn parse_constructor_args(&mut self) -> Result<Vec<serde_json::Value>> {
        if !matches!(self.next(), Some(JsToken::LParen)) {
            bail!("构造函数缺少 `(`");
        }
        let mut args = Vec::new();
        loop {
            if matches!(self.peek(), Some(JsToken::RParen)) {
                self.next();
                break;
            }
            if !args.is_empty() {
                if !matches!(self.next(), Some(JsToken::Comma)) {
                    bail!("构造函数参数间缺少 `,`");
                }
                if matches!(self.peek(), Some(JsToken::RParen)) {
                    self.next();
                    break;
                }
            }
            let saved = std::mem::take(&mut self.out);
            let prev_in_ctor = self.in_ctor_args;
            self.in_ctor_args = true;
            let parse_res = self.parse_value();
            self.in_ctor_args = prev_in_ctor;
            parse_res?;
            let arg_json = std::mem::replace(&mut self.out, saved);
            let val: serde_json::Value = serde_json::from_str(&arg_json)
                .map_err(|e| anyhow::anyhow!("解析构造函数参数失败: {e}"))?;
            args.push(val);
        }
        Ok(args)
    }

    fn parse_bson_constructor(&mut self, name: &str) -> Result<()> {
        let args = self.parse_constructor_args()?;
        let ext = match name {
            "ObjectId" => {
                let hex = match args.first() {
                    Some(serde_json::Value::String(s)) => s.clone(),
                    None => mongodb::bson::oid::ObjectId::new().to_hex(),
                    _ => bail!("ObjectId(...) 需要 24 位十六进制字符串参数"),
                };
                serde_json::json!({ "$oid": hex })
            }
            "ISODate" | "Date" => {
                if args.len() > 1 {
                    let get_i64 = |idx: usize, default: i64| -> Result<i64> {
                        match args.get(idx) {
                            Some(v) => v
                                .as_i64()
                                .ok_or_else(|| anyhow::anyhow!("{name}(...) 的日期参数需为整数")),
                            None => Ok(default),
                        }
                    };
                    if args.len() > 7 {
                        bail!("{name}(...) 参数过多");
                    }
                    let year = i32::try_from(get_i64(0, 1970)?)
                        .map_err(|_| anyhow::anyhow!("{name}(...) 年份超出范围"))?;
                    let month_0 = get_i64(1, 0)?;
                    let day = u32::try_from(get_i64(2, 1)?)
                        .map_err(|_| anyhow::anyhow!("{name}(...) 日期超出范围"))?;
                    let hour = u32::try_from(get_i64(3, 0)?)
                        .map_err(|_| anyhow::anyhow!("{name}(...) 小时超出范围"))?;
                    let min = u32::try_from(get_i64(4, 0)?)
                        .map_err(|_| anyhow::anyhow!("{name}(...) 分钟超出范围"))?;
                    let sec = u32::try_from(get_i64(5, 0)?)
                        .map_err(|_| anyhow::anyhow!("{name}(...) 秒数超出范围"))?;
                    let ms = u32::try_from(get_i64(6, 0)?)
                        .map_err(|_| anyhow::anyhow!("{name}(...) 毫秒超出范围"))?;
                    if !(0..=11).contains(&month_0) {
                        bail!("{name}(...) 月份索引需在 0..=11 之间，收到: {month_0}");
                    }
                    let nd = NaiveDate::from_ymd_opt(year, (month_0 + 1) as u32, day)
                        .ok_or_else(|| anyhow::anyhow!("{name}(...) 无效的年月日"))?;
                    let ndt = nd
                        .and_hms_milli_opt(hour, min, sec, ms)
                        .ok_or_else(|| anyhow::anyhow!("{name}(...) 无效的时分秒毫秒"))?;
                    let millis = Utc.from_utc_datetime(&ndt).timestamp_millis();
                    let obj = serde_json::json!({
                        "$date": { "$numberLong": millis.to_string() }
                    });
                    self.out.push_str(&obj.to_string());
                    return Ok(());
                }

                let iso = match args.first() {
                    Some(serde_json::Value::String(s)) => normalize_iso_date_str(s),
                    Some(serde_json::Value::Number(n)) => {
                        let ms = n
                            .as_i64()
                            .ok_or_else(|| anyhow::anyhow!("Date(ms) 时间戳需为整数"))?;
                        let obj = serde_json::json!({
                            "$date": { "$numberLong": ms.to_string() }
                        });
                        self.out.push_str(&obj.to_string());
                        return Ok(());
                    }
                    None => Utc::now().to_rfc3339(),
                    _ => bail!("{name}(...) 需要 ISO 日期字符串或毫秒时间戳"),
                };
                serde_json::json!({ "$date": iso })
            }
            "NumberLong" | "Long" => {
                let s = match args.first() {
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(serde_json::Value::Number(n)) => n.to_string(),
                    _ => bail!("{name}(...) 需要整数或数字字符串参数"),
                };
                serde_json::json!({ "$numberLong": s })
            }
            "NumberInt" | "Int32" => {
                let n = match args.first() {
                    Some(serde_json::Value::Number(n)) => n.as_i64(),
                    Some(serde_json::Value::String(s)) => s.parse::<i64>().ok(),
                    _ => None,
                }
                .ok_or_else(|| anyhow::anyhow!("{name}(...) 需要整数参数"))?;
                let n32 = i32::try_from(n)
                    .map_err(|_| anyhow::anyhow!("{name}({n}) 超出 32 位整数范围"))?;
                serde_json::json!({ "$numberInt": n32.to_string() })
            }
            "NumberDecimal" | "Decimal128" => {
                let s = match args.first() {
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(serde_json::Value::Number(n)) => n.to_string(),
                    _ => bail!("{name}(...) 需要数字字符串参数"),
                };
                serde_json::json!({ "$numberDecimal": s })
            }
            "RegExp" => {
                let pattern = args
                    .first()
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("RegExp(pattern, flags?) 需要字符串 pattern"))?;
                let options = args.get(1).and_then(|v| v.as_str()).unwrap_or("");
                serde_json::json!({
                    "$regularExpression": {
                        "pattern": pattern,
                        "options": options
                    }
                })
            }
            other => bail!("不支持的构造函数 `{other}(...)`"),
        };
        self.out.push_str(&ext.to_string());
        Ok(())
    }
}

fn normalize_iso_date_str(raw: &str) -> String {
    let t = raw.trim();
    if t.len() == 10
        && t.as_bytes()[4] == b'-'
        && t.as_bytes()[7] == b'-'
        && t.bytes().enumerate().all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return format!("{t}T00:00:00Z");
    }
    if let Some((date_part, time_part)) = t.split_once('T') {
        let has_tz = time_part.ends_with('Z')
            || time_part.ends_with('z')
            || time_part.contains('+')
            || time_part.contains('-');
        if !has_tz && date_part.len() == 10 {
            return format!("{t}Z");
        }
    }
    t.to_string()
}

pub fn parse_mongo_doc(input: &str, field_name: &str) -> Result<Document> {
    let ext_json = JsToExtJson::convert(input)
        .map_err(|e| anyhow::anyhow!("{field_name} 解析失败: {e}"))?;
    let val: serde_json::Value = serde_json::from_str(&ext_json)
        .map_err(|e| anyhow::anyhow!("{field_name} JSON 语法错误: {e}"))?;
    if !val.is_object() {
        bail!("{field_name} 必须是文档对象（例如 {{ status: 'active' }}）");
    }
    let doc: Document = serde_json::from_str(&ext_json)
        .map_err(|e| anyhow::anyhow!("{field_name} 转换为 BSON 文档失败: {e}"))?;
    Ok(doc)
}

pub fn parse_mongo_doc_array(input: &str, field_name: &str) -> Result<Vec<Document>> {
    let ext_json = JsToExtJson::convert(input)
        .map_err(|e| anyhow::anyhow!("{field_name} 解析失败: {e}"))?;
    if !ext_json.trim_start().starts_with('[') {
        bail!("{field_name} 必须是数组（例如 [{{ $match: {{}} }}]）");
    }
    let docs: Vec<Document> = serde_json::from_str(&ext_json)
        .map_err(|e| anyhow::anyhow!("{field_name} 转换为 BSON 文档数组失败: {e}"))?;
    Ok(docs)
}

#[allow(dead_code)]
pub fn bson_to_display_doc(key: &str, value: Bson) -> Document {
    let mut doc = Document::new();
    doc.insert(key, value);
    doc
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::{doc, oid::ObjectId};

    #[test]
    fn parse_default_get_collection_find() {
        let stmt = default_find_statement("orders");
        assert_eq!(stmt, "db.getCollection('orders').find({})");
        let cmd = parse_shell_statement(&stmt, "fallback").unwrap();
        assert_eq!(
            cmd,
            ShellCommand::Find {
                collection: "orders".to_string(),
                filter: Document::new(),
                projection: None,
                sort: None,
                limit: None,
                skip: None,
                count_only: false,
                is_find_one: false,
            }
        );
    }

    #[test]
    fn parse_chained_find_with_js_syntax_and_bson_constructors() {
        let stmt = r#"
            // 查询活跃用户
            db.getCollection('users').find(
                {
                    _id: ObjectId('507f1f77bcf86cd799439011'),
                    status: 'active',
                    createdAt: { $gte: ISODate("2026-01-01T00:00:00Z") },
                    name: /^alice/i,
                    visits: NumberLong("9007199254740993"),
                },
                { name: 1, status: 1 }
            ).sort({ createdAt: -1 }).skip(10).limit(25);
        "#;
        let cmd = parse_shell_statement(stmt, "ignored").unwrap();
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
                assert!(!is_find_one);
                assert_eq!(collection, "users");
                assert_eq!(
                    filter.get("_id"),
                    Some(&Bson::ObjectId(
                        ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap()
                    ))
                );
                assert_eq!(filter.get_str("status").unwrap(), "active");
                assert!(matches!(filter.get("name"), Some(Bson::RegularExpression(_))));
                assert_eq!(filter.get_i64("visits").unwrap(), 9007199254740993);
                assert_eq!(projection, Some(doc! { "name": 1, "status": 1 }));
                assert_eq!(sort, Some(doc! { "createdAt": -1_i32 }));
                assert_eq!(limit, Some(25));
                assert_eq!(skip, Some(10));
                assert!(!count_only);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn parse_aggregate_pipeline() {
        let stmt = r#"
            db.getCollection('orders').aggregate([
                { $match: { status: 'paid' } },
                { $group: { _id: '$userId', total: { $sum: '$amount' } } },
                { $sort: { total: -1 } },
                { $limit: 20 }
            ], { allowDiskUse: true })
        "#;
        let cmd = parse_shell_statement(stmt, "orders").unwrap();
        match cmd {
            ShellCommand::Aggregate {
                collection,
                pipeline,
                allow_disk_use,
            } => {
                assert_eq!(collection, "orders");
                assert_eq!(pipeline.len(), 4);
                assert!(allow_disk_use);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn parse_dot_notation_and_crud_commands() {
        let cmd = parse_shell_statement("db.items.countDocuments({ ok: true })", "x").unwrap();
        assert!(matches!(cmd, ShellCommand::CountDocuments { collection, .. } if collection == "items"));

        let cmd = parse_shell_statement(
            "db['my.coll'].updateOne({ _id: 1 }, { $set: { a: 2 } }, { upsert: true })",
            "x",
        )
        .unwrap();
        assert!(matches!(cmd, ShellCommand::UpdateOne { collection, upsert: true, .. } if collection == "my.coll"));

        let cmd = parse_shell_statement("db.users.distinct('role', { active: true })", "x").unwrap();
        assert!(matches!(cmd, ShellCommand::Distinct { field, .. } if field == "role"));
    }

    #[test]
    fn parse_bare_filter_and_bare_pipeline_shortcuts() {
        let cmd = parse_shell_statement("{ status: 'ok' }", "users").unwrap();
        assert!(matches!(cmd, ShellCommand::Find { collection, .. } if collection == "users"));

        let cmd = parse_shell_statement("[{ $match: { ok: 1 } }]", "users").unwrap();
        assert!(matches!(cmd, ShellCommand::Aggregate { collection, pipeline, .. } if collection == "users" && pipeline.len() == 1));
    }

    #[test]
    fn strip_comments_handles_unclosed_block_comment_with_utf8_without_panicking() {
        assert_eq!(strip_comments("/*中文"), "");
        assert_eq!(strip_comments("{ a: 1 } /*未闭合中文"), "{ a: 1 } ");
        assert_eq!(strip_comments("/*abc"), "");
        assert_eq!(strip_comments("/*/"), "");
        assert_eq!(strip_comments("/*第一行\n"), "\n");
    }

    #[test]
    fn parse_mongo_doc_rejects_excessive_nesting_instead_of_stack_overflow() {
        let deep_obj = format!("{}{{}}{}", "{\"a\":".repeat(200), "}".repeat(200));
        let err = parse_mongo_doc(&deep_obj, "Filter").unwrap_err();
        assert!(
            err.to_string().contains("嵌套层级"),
            "expected nesting depth error, got: {err}"
        );

        let deep_arr = format!("{}{}", "[".repeat(200), "]".repeat(200));
        assert!(parse_mongo_doc_array(&deep_arr, "Pipeline").is_err());
    }

    #[test]
    fn regex_with_quotes_delimiters_and_slashes_parses_cleanly() {
        let stmt = r#"db.users.find({ name: /don't/, paren: /\)/, url: /[a//b]/ }, { name: 1 }) // tail"#;
        let cmd = parse_shell_statement(stmt, "users").unwrap();
        match cmd {
            ShellCommand::Find { filter, projection, .. } => {
                assert!(matches!(filter.get("name"), Some(Bson::RegularExpression(_))));
                assert!(matches!(filter.get("paren"), Some(Bson::RegularExpression(_))));
                assert!(matches!(filter.get("url"), Some(Bson::RegularExpression(_))));
                assert_eq!(projection, Some(doc! { "name": 1 }));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn date_constructors_and_option_validation_work_correctly() {
        let d = parse_mongo_doc("{ a: new Date(2026, 0, 1), b: ISODate('2026-03-15') }", "Filter").unwrap();
        let a_dt = d.get_datetime("a").unwrap().try_to_rfc3339_string().unwrap();
        let b_dt = d.get_datetime("b").unwrap().try_to_rfc3339_string().unwrap();
        assert!(a_dt.starts_with("2026-01-01T00:00:00"));
        assert!(b_dt.starts_with("2026-03-15T00:00:00"));

        assert!(parse_shell_statement("db.users.findOne({}).limit(10)", "users").is_err());
        assert!(parse_shell_statement("db.users.deleteOne({ a: 1 }).limit(1)", "users").is_err());
        assert!(parse_shell_statement(
            "db.users.updateOne({ a: 1 }, { $set: { b: 2 } }, { collation: { locale: 'en' } })",
            "users"
        )
        .is_err());
        let ins_many = parse_shell_statement(
            "db.users.insertMany([{ a: 1 }], { ordered: false })",
            "users",
        )
        .unwrap();
        assert!(matches!(ins_many, ShellCommand::InsertMany { ordered: false, .. }));
    }

    #[test]
    fn parses_create_collection_statements_and_rejects_invalid_forms() {
        let simple = parse_shell_statement("db.createCollection('orders');", "users").unwrap();
        assert_eq!(
            simple,
            ShellCommand::CreateCollection {
                collection: "orders".into(),
                options: None,
            }
        );

        let with_opts = parse_shell_statement(
            "// create capped log\ndb.createCollection(\"logs\", { capped: true, size: 1048576, max: 500 })",
            "users",
        )
        .unwrap();
        assert_eq!(
            with_opts,
            ShellCommand::CreateCollection {
                collection: "logs".into(),
                options: Some(doc! { "capped": true, "size": 1_048_576_i32, "max": 500_i32 }),
            }
        );

        // Collection literally named `createCollection` still works when accessed via dot.
        let as_coll = parse_shell_statement("db.createCollection.find({ ok: 1 })", "users").unwrap();
        assert!(matches!(
            as_coll,
            ShellCommand::Find { ref collection, .. } if collection == "createCollection"
        ));

        assert!(parse_shell_statement("db.createCollection()", "users").is_err());
        assert!(parse_shell_statement("db.createCollection('')", "users").is_err());
        assert!(parse_shell_statement("db.createCollection('system.bad')", "users").is_err());
        assert!(parse_shell_statement("db.createCollection('a$b')", "users").is_err());
        assert!(parse_shell_statement("db.createCollection('a').find({})", "users").is_err());
        assert!(parse_shell_statement("db.createCollection('a', { create: 'b' })", "users").is_err());
        assert!(parse_shell_statement("db.createCollection('a', {}, {})", "users").is_err());
    }

    #[test]
    fn parses_user_management_statements_and_rejects_invalid_forms() {
        let cu = parse_shell_statement(
            "db.createUser({ user: 'app_user', pwd: 'secret', roles: [{ role: 'readWrite', db: 'my_app' }] });",
            "users",
        )
        .unwrap();
        match cu {
            ShellCommand::CreateUser {
                user,
                spec,
                write_concern,
            } => {
                assert_eq!(user, "app_user");
                assert_eq!(spec.get_str("pwd").unwrap(), "secret");
                assert_eq!(spec.get_array("roles").unwrap().len(), 1);
                assert!(write_concern.is_none());
            }
            other => panic!("unexpected: {other:?}"),
        }

        let cu_wc = parse_shell_statement(
            "db.createUser({ user: 'ro', pwd: 'p', roles: ['read'] }, { w: 'majority' })",
            "users",
        )
        .unwrap();
        assert!(matches!(
            cu_wc,
            ShellCommand::CreateUser {
                write_concern: Some(_),
                ..
            }
        ));

        assert_eq!(
            parse_shell_statement("db.getUsers()", "users").unwrap(),
            ShellCommand::GetUsers { options: None }
        );
        assert_eq!(
            parse_shell_statement("db.getUsers({ showPrivileges: true })", "users").unwrap(),
            ShellCommand::GetUsers {
                options: Some(doc! { "showPrivileges": true })
            }
        );

        assert_eq!(
            parse_shell_statement("db.dropUser('app_user')", "users").unwrap(),
            ShellCommand::DropUser {
                user: "app_user".into(),
                write_concern: None,
            }
        );
        assert_eq!(
            parse_shell_statement("db.dropUser('app_user', { w: 1 })", "users").unwrap(),
            ShellCommand::DropUser {
                user: "app_user".into(),
                write_concern: Some(doc! { "w": 1_i32 }),
            }
        );

        // Collections literally named after db user methods still work with dot-chaining.
        assert!(matches!(
            parse_shell_statement("db.createUser.find({})", "users").unwrap(),
            ShellCommand::Find { ref collection, .. } if collection == "createUser"
        ));
        assert!(matches!(
            parse_shell_statement("db.getUsers.find({})", "users").unwrap(),
            ShellCommand::Find { ref collection, .. } if collection == "getUsers"
        ));
        assert!(matches!(
            parse_shell_statement("db.dropUser.find({})", "users").unwrap(),
            ShellCommand::Find { ref collection, .. } if collection == "dropUser"
        ));

        assert!(parse_shell_statement("db.createUser()", "users").is_err());
        assert!(parse_shell_statement("db.createUser({ user: 'a', pwd: 'p' })", "users").is_err());
        assert!(parse_shell_statement("db.createUser({ user: '', pwd: 'p', roles: [] })", "users").is_err());
        assert!(parse_shell_statement("db.createUser({ user: 'a', pwd: '', roles: [] })", "users").is_err());
        assert!(parse_shell_statement("db.createUser({ user: 'a', roles: [] }).limit(1)", "users").is_err());
        assert!(parse_shell_statement("db.getUsers({}, {})", "users").is_err());
        assert!(parse_shell_statement("db.getUsers({ usersInfo: 1 })", "users").is_err());
        assert!(parse_shell_statement("db.dropUser()", "users").is_err());
        assert!(parse_shell_statement("db.dropUser('')", "users").is_err());
        assert!(parse_shell_statement("db.dropUser('a').find({})", "users").is_err());
    }
}

use chrono::{Duration, Local, SecondsFormat, TimeZone, Utc};
use mongodb::bson::{Bson, Document};

use crate::i18n::Language;
use crate::mongo::autocomplete::is_valid_unquoted_js_ident;
use crate::mongo::formatter::format_shell_statement;
use crate::mongo::model::truncate_chars;
use crate::mongo::shell::default_find_statement;

#[derive(Debug, Clone)]
pub struct FieldConditionContext {
    pub field_path: String,
    pub value: Option<Bson>,
    pub array_element_of: Option<String>,
    pub elem_match_parent: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterEntry {
    KeyValue { key: String, value_expr: String },
    TopLevelExpr(String),
}

impl FilterEntry {
    pub fn key_name(&self) -> &str {
        match self {
            FilterEntry::KeyValue { key, .. } => key.as_str(),
            FilterEntry::TopLevelExpr(_) => "$expr",
        }
    }

    pub fn format_pair(&self) -> String {
        match self {
            FilterEntry::KeyValue { key, value_expr } => {
                format!("{}: {value_expr}", format_js_key(key))
            }
            FilterEntry::TopLevelExpr(expr) => format!("$expr: {expr}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionMenuItem {
    pub label_zh: String,
    pub label_en: String,
    pub entry: FilterEntry,
}

impl ConditionMenuItem {
    pub fn label(&self, lang: Language) -> &str {
        match lang {
            Language::Zh => &self.label_zh,
            Language::En => &self.label_en,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionMenuEntry {
    Item(ConditionMenuItem),
    Submenu {
        label_zh: String,
        label_en: String,
        entries: Vec<ConditionMenuEntry>,
    },
    Separator,
}

fn item(zh: impl Into<String>, en: impl Into<String>, entry: FilterEntry) -> ConditionMenuEntry {
    ConditionMenuEntry::Item(ConditionMenuItem {
        label_zh: zh.into(),
        label_en: en.into(),
        entry,
    })
}

fn kv(key: impl Into<String>, value_expr: impl Into<String>) -> FilterEntry {
    FilterEntry::KeyValue {
        key: key.into(),
        value_expr: value_expr.into(),
    }
}

pub fn format_js_key(key: &str) -> String {
    if is_valid_unquoted_js_ident(key) {
        key.to_string()
    } else {
        serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""))
    }
}

pub fn bson_type_alias(val: &Bson) -> &'static str {
    match val {
        Bson::Double(_) => "double",
        Bson::String(_) => "string",
        Bson::Document(_) => "object",
        Bson::Array(_) => "array",
        Bson::Binary(_) => "binData",
        Bson::Undefined => "undefined",
        Bson::ObjectId(_) => "objectId",
        Bson::Boolean(_) => "bool",
        Bson::DateTime(_) => "date",
        Bson::Null => "null",
        Bson::RegularExpression(_) => "regex",
        Bson::DbPointer(_) => "dbPointer",
        Bson::JavaScriptCode(_) => "javascript",
        Bson::Symbol(_) => "symbol",
        Bson::JavaScriptCodeWithScope(_) => "javascriptWithScope",
        Bson::Int32(_) => "int",
        Bson::Timestamp(_) => "timestamp",
        Bson::Int64(_) => "long",
        Bson::Decimal128(_) => "decimal",
        Bson::MinKey => "minKey",
        Bson::MaxKey => "maxKey",
    }
}

pub fn escape_regex_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn format_bson_query_literal(val: &Bson) -> String {
    match val {
        Bson::String(s) | Bson::Symbol(s) => {
            serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
        }
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => {
            const JS_MAX_SAFE_INT: i64 = 9_007_199_254_740_991;
            if *n >= -JS_MAX_SAFE_INT && *n <= JS_MAX_SAFE_INT {
                format!("NumberLong({n})")
            } else {
                format!("NumberLong(\"{n}\")")
            }
        }
        Bson::Double(v) => {
            if v.is_finite() {
                if *v == 0.0 && v.is_sign_negative() {
                    "{ \"$numberDouble\": \"-0.0\" }".to_string()
                } else {
                    serde_json::to_string(v).unwrap_or_else(|_| "0.0".to_string())
                }
            } else {
                serde_json::to_string(&Bson::Double(*v).into_canonical_extjson())
                    .unwrap_or_else(|_| "0.0".to_string())
            }
        }
        Bson::Decimal128(d) => format!("NumberDecimal(\"{d}\")"),
        Bson::Boolean(b) => b.to_string(),
        Bson::Null => "null".to_string(),
        Bson::ObjectId(oid) => format!("ObjectId(\"{}\")", oid.to_hex()),
        Bson::DateTime(dt) => match dt.try_to_rfc3339_string() {
            Ok(rfc) => format!("ISODate(\"{rfc}\")"),
            Err(_) => format!("new Date({})", dt.timestamp_millis()),
        },
        Bson::RegularExpression(re) => {
            let pat = serde_json::to_string(&re.pattern).unwrap_or_else(|_| "\"\"".to_string());
            let opt = serde_json::to_string(&re.options).unwrap_or_else(|_| "\"\"".to_string());
            if re.options.is_empty() {
                format!("RegExp({pat})")
            } else {
                format!("RegExp({pat}, {opt})")
            }
        }
        Bson::Timestamp(ts) => {
            format!("{{ \"$timestamp\": {{ \"t\": {}, \"i\": {} }} }}", ts.time, ts.increment)
        }
        Bson::Document(doc) => format_doc_query_literal(doc),
        Bson::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(format_bson_query_literal).collect();
            format!("[{}]", parts.join(", "))
        }
        other => serde_json::to_string(&other.clone().into_relaxed_extjson())
            .unwrap_or_else(|_| "null".to_string()),
    }
}

fn format_doc_query_literal(doc: &Document) -> String {
    if doc.is_empty() {
        return "{}".to_string();
    }
    let pairs: Vec<String> = doc
        .iter()
        .map(|(k, v)| format!("{}: {}", format_js_key(k), format_bson_query_literal(v)))
        .collect();
    format!("{{ {} }}", pairs.join(", "))
}

fn format_elem_match_template(doc: &Document) -> String {
    let mut pairs = Vec::new();
    for (k, v) in doc {
        if !matches!(v, Bson::Document(_) | Bson::Array(_)) {
            pairs.push(format!("{}: {}", format_js_key(k), format_bson_query_literal(v)));
            if pairs.len() >= 2 {
                break;
            }
        }
    }
    if pairs.is_empty() {
        if let Some((k, v)) = doc.iter().next() {
            pairs.push(format!("{}: {}", format_js_key(k), format_bson_query_literal(v)));
        }
    }
    if pairs.is_empty() {
        "{}".to_string()
    } else {
        format!("{{ {} }}", pairs.join(", "))
    }
}

fn is_scalar_bson(v: &Bson) -> bool {
    !matches!(v, Bson::Document(_) | Bson::Array(_))
}

fn common_submenu(field: &str, type_alias: Option<&'static str>) -> ConditionMenuEntry {
    let mut entries = vec![
        item(
            "字段存在 ($exists: true)",
            "Field exists ($exists: true)",
            kv(field, "{ $exists: true }"),
        ),
        item(
            "字段不存在 ($exists: false)",
            "Field missing ($exists: false)",
            kv(field, "{ $exists: false }"),
        ),
        ConditionMenuEntry::Separator,
        item("为 null 或不存在", "Is null or missing", kv(field, "null")),
        item("不为 null ($ne: null)", "Is not null ($ne: null)", kv(field, "{ $ne: null }")),
    ];
    if let Some(alias) = type_alias {
        entries.push(ConditionMenuEntry::Separator);
        entries.push(item(
            format!("类型为 {alias} ($type)"),
            format!("Type is {alias} ($type)"),
            kv(field, format!("{{ $type: \"{alias}\" }}")),
        ));
    }
    ConditionMenuEntry::Submenu {
        label_zh: "通用条件".to_string(),
        label_en: "Common".to_string(),
        entries,
    }
}

fn field_ref_literal(field: &str) -> String {
    serde_json::to_string(&format!("${field}")).unwrap_or_else(|_| format!("\"${field}\""))
}

fn preview_string(s: &str) -> String {
    let one_line: String = s
        .chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            other => other,
        })
        .collect();
    truncate_chars(&one_line, 18)
}

pub fn build_field_condition_menu(ctx: &FieldConditionContext) -> Vec<ConditionMenuEntry> {
    let field = ctx.field_path.as_str();
    if field.is_empty() {
        return Vec::new();
    }

    let Some(val) = ctx.value.as_ref() else {
        return vec![
            item(
                "字段不存在 ($exists: false)",
                "Field missing ($exists: false)",
                kv(field, "{ $exists: false }"),
            ),
            item(
                "字段存在 ($exists: true)",
                "Field exists ($exists: true)",
                kv(field, "{ $exists: true }"),
            ),
            ConditionMenuEntry::Separator,
            item("为 null 或不存在", "Is null or missing", kv(field, "null")),
            item("不为 null ($ne: null)", "Is not null ($ne: null)", kv(field, "{ $ne: null }")),
        ];
    };

    if let (Some(arr_path), Bson::Document(doc)) = (ctx.array_element_of.as_deref(), val) {
        let tmpl = format_elem_match_template(doc);
        return vec![
            item(
                "数组元素匹配 ($elemMatch)",
                "Array element matches ($elemMatch)",
                kv(arr_path, format!("{{ $elemMatch: {tmpl} }}")),
            ),
            ConditionMenuEntry::Separator,
            common_submenu(arr_path, Some("array")),
        ];
    }

    let mut entries = Vec::new();

    if let Some(arr_path) = ctx.array_element_of.as_deref() {
        let lit = format_bson_query_literal(val);
        let disp = preview_string(&match val {
            Bson::String(s) | Bson::Symbol(s) => format!("\"{s}\""),
            _ => lit.clone(),
        });
        entries.push(item(
            format!("数组包含 {disp}"),
            format!("Array contains {disp}"),
            kv(arr_path, lit.clone()),
        ));
        entries.push(item(
            format!("数组不包含 {disp} ($nin)"),
            format!("Array excludes {disp} ($nin)"),
            kv(arr_path, format!("{{ $nin: [{lit}] }}")),
        ));
        entries.push(item(
            "数组同时包含 ($all)",
            "Array contains all ($all)",
            kv(arr_path, format!("{{ $all: [{lit}] }}")),
        ));
        entries.push(ConditionMenuEntry::Separator);
    }

    if let Some((arr_path, sub_path)) = ctx.elem_match_parent.as_ref() {
        let lit = format_bson_query_literal(val);
        entries.push(item(
            format!("同元素匹配 ($elemMatch: {sub_path})"),
            format!("Element match ($elemMatch: {sub_path})"),
            kv(
                arr_path,
                format!("{{ $elemMatch: {{ {}: {lit} }} }}", format_js_key(sub_path)),
            ),
        ));
        entries.push(ConditionMenuEntry::Separator);
    }

    match val {
        Bson::String(s) | Bson::Symbol(s) => {
            let lit = format_bson_query_literal(val);
            let prev = preview_string(s);
            let esc = escape_regex_literal(s);
            let esc_json = serde_json::to_string(&esc).unwrap_or_else(|_| "\"\"".to_string());
            let prefix_json =
                serde_json::to_string(&format!("^{esc}")).unwrap_or_else(|_| "\"^\"".to_string());
            let suffix_json =
                serde_json::to_string(&format!("{esc}$")).unwrap_or_else(|_| "\"$\"".to_string());
            let char_len = s.chars().count();
            let fref = field_ref_literal(field);

            if ctx.array_element_of.is_none() {
                entries.push(item(
                    format!("等于 \"{prev}\""),
                    format!("Equals \"{prev}\""),
                    kv(field, lit.clone()),
                ));
                entries.push(item(
                    format!("不等于 \"{prev}\" ($ne)"),
                    format!("Not equals \"{prev}\" ($ne)"),
                    kv(field, format!("{{ $ne: {lit} }}")),
                ));
                entries.push(ConditionMenuEntry::Separator);
            }

            entries.push(item(
                format!("包含 \"{prev}\" (忽略大小写)"),
                format!("Contains \"{prev}\" (case-insensitive)"),
                kv(field, format!("{{ $regex: {esc_json}, $options: \"i\" }}")),
            ));
            entries.push(item(
                format!("包含 \"{prev}\" (区分大小写)"),
                format!("Contains \"{prev}\" (case-sensitive)"),
                kv(field, format!("{{ $regex: {esc_json} }}")),
            ));
            entries.push(item(
                format!("以 \"{prev}\" 开头"),
                format!("Starts with \"{prev}\""),
                kv(field, format!("{{ $regex: {prefix_json} }}")),
            ));
            entries.push(item(
                format!("以 \"{prev}\" 结尾"),
                format!("Ends with \"{prev}\""),
                kv(field, format!("{{ $regex: {suffix_json} }}")),
            ));
            entries.push(item(
                format!("不包含 \"{prev}\""),
                format!("Does not contain \"{prev}\""),
                kv(field, format!("{{ $not: RegExp({esc_json}, \"i\") }}")),
            ));

            entries.push(ConditionMenuEntry::Separator);
            entries.push(item(
                "在列表中 ($in)",
                "In list ($in)",
                kv(field, format!("{{ $in: [{lit}] }}")),
            ));
            entries.push(item(
                "不在列表中 ($nin)",
                "Not in list ($nin)",
                kv(field, format!("{{ $nin: [{lit}] }}")),
            ));
            entries.push(item(
                "为空字符串 (\"\")",
                "Is empty string (\"\")",
                kv(field, "\"\""),
            ));
            entries.push(item(
                "非空字符串",
                "Is non-empty string",
                kv(field, "{ $nin: [\"\", null] }"),
            ));

            if ctx.array_element_of.is_none() {
                entries.push(ConditionMenuEntry::Submenu {
                    label_zh: "字符串长度".to_string(),
                    label_en: "String Length".to_string(),
                    entries: vec![
                        item(
                            format!("长度等于 {char_len}"),
                            format!("Length equals {char_len}"),
                            FilterEntry::TopLevelExpr(format!(
                                "{{ $eq: [{{ $strLenCP: {{ $ifNull: [{fref}, \"\"] }} }}, {char_len}] }}"
                            )),
                        ),
                        item(
                            format!("长度大于 {char_len}"),
                            format!("Length > {char_len}"),
                            FilterEntry::TopLevelExpr(format!(
                                "{{ $gt: [{{ $strLenCP: {{ $ifNull: [{fref}, \"\"] }} }}, {char_len}] }}"
                            )),
                        ),
                        item(
                            format!("长度小于 {}", char_len.max(1)),
                            format!("Length < {}", char_len.max(1)),
                            FilterEntry::TopLevelExpr(format!(
                                "{{ $lt: [{{ $strLenCP: {{ $ifNull: [{fref}, \"\"] }} }}, {}] }}",
                                char_len.max(1)
                            )),
                        ),
                    ],
                });
            }

            entries.push(ConditionMenuEntry::Separator);
            entries.push(common_submenu(field, Some(bson_type_alias(val))));
        }

        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            let lit = format_bson_query_literal(val);
            let disp = match val {
                Bson::Int32(n) => n.to_string(),
                Bson::Int64(n) => n.to_string(),
                Bson::Double(v) => v.to_string(),
                Bson::Decimal128(d) => d.to_string(),
                _ => lit.clone(),
            };

            if ctx.array_element_of.is_none() {
                entries.push(item(
                    format!("等于 {disp}"),
                    format!("Equals {disp}"),
                    kv(field, lit.clone()),
                ));
                entries.push(item(
                    format!("不等于 {disp} ($ne)"),
                    format!("Not equals {disp} ($ne)"),
                    kv(field, format!("{{ $ne: {lit} }}")),
                ));
                entries.push(ConditionMenuEntry::Separator);
            }

            entries.push(item(
                format!("大于 {disp} ($gt)"),
                format!("Greater than {disp} ($gt)"),
                kv(field, format!("{{ $gt: {lit} }}")),
            ));
            entries.push(item(
                format!("大于等于 {disp} ($gte)"),
                format!("Greater or equal {disp} ($gte)"),
                kv(field, format!("{{ $gte: {lit} }}")),
            ));
            entries.push(item(
                format!("小于 {disp} ($lt)"),
                format!("Less than {disp} ($lt)"),
                kv(field, format!("{{ $lt: {lit} }}")),
            ));
            entries.push(item(
                format!("小于等于 {disp} ($lte)"),
                format!("Less or equal {disp} ($lte)"),
                kv(field, format!("{{ $lte: {lit} }}")),
            ));
            entries.push(item(
                "介于区间 ($gte ~ $lte)",
                "Between ($gte ~ $lte)",
                kv(field, format!("{{ $gte: {lit}, $lte: {lit} }}")),
            ));

            entries.push(ConditionMenuEntry::Separator);
            entries.push(item(
                "在列表中 ($in)",
                "In list ($in)",
                kv(field, format!("{{ $in: [{lit}] }}")),
            ));
            entries.push(item(
                "不在列表中 ($nin)",
                "Not in list ($nin)",
                kv(field, format!("{{ $nin: [{lit}] }}")),
            ));
            entries.push(item(
                "大于 0 ($gt: 0)",
                "Greater than 0 ($gt: 0)",
                kv(field, "{ $gt: 0 }"),
            ));
            entries.push(item("等于 0", "Equals 0", kv(field, "0")));

            entries.push(ConditionMenuEntry::Separator);
            entries.push(common_submenu(field, Some(bson_type_alias(val))));
        }

        Bson::DateTime(dt) => {
            let lit = format_bson_query_literal(val);
            if ctx.array_element_of.is_none() {
                entries.push(item(
                    "等于当前时间",
                    "Equals this date",
                    kv(field, lit.clone()),
                ));
            }
            entries.push(item(
                "晚于当前时间 ($gt)",
                "After this date ($gt)",
                kv(field, format!("{{ $gt: {lit} }}")),
            ));
            entries.push(item(
                "晚于等于 ($gte)",
                "On or after ($gte)",
                kv(field, format!("{{ $gte: {lit} }}")),
            ));
            entries.push(item(
                "早于当前时间 ($lt)",
                "Before this date ($lt)",
                kv(field, format!("{{ $lt: {lit} }}")),
            ));
            entries.push(item(
                "早于等于 ($lte)",
                "On or before ($lte)",
                kv(field, format!("{{ $lte: {lit} }}")),
            ));

            if let Some(utc_dt) = Utc.timestamp_millis_opt(dt.timestamp_millis()).single() {
                if let Some(start) = utc_dt
                    .date_naive()
                    .and_hms_opt(0, 0, 0)
                    .map(|ndt| ndt.and_utc())
                {
                    if let Some(next_day) = start.checked_add_signed(Duration::days(1)) {
                        let start_lit = format_bson_query_literal(&Bson::DateTime(
                            mongodb::bson::DateTime::from_millis(start.timestamp_millis()),
                        ));
                        let next_lit = format_bson_query_literal(&Bson::DateTime(
                            mongodb::bson::DateTime::from_millis(next_day.timestamp_millis()),
                        ));
                        entries.push(item(
                            "当前值所在当天范围",
                            "Same UTC day range",
                            kv(field, format!("{{ $gte: {start_lit}, $lt: {next_lit} }}")),
                        ));
                    }
                }
            }

            let now_utc = Utc::now();
            let local_today_utc = Local::now()
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .and_then(|ndt| Local.from_local_datetime(&ndt).earliest())
                .map(|ldt| ldt.with_timezone(&Utc))
                .unwrap_or_else(|| {
                    now_utc
                        .date_naive()
                        .and_hms_opt(0, 0, 0)
                        .unwrap()
                        .and_utc()
                });
            let iso_of = |d: chrono::DateTime<Utc>| d.to_rfc3339_opts(SecondsFormat::Secs, true);

            entries.push(ConditionMenuEntry::Separator);
            entries.push(ConditionMenuEntry::Submenu {
                label_zh: "快捷时间段".to_string(),
                label_en: "Quick Ranges".to_string(),
                entries: vec![
                    item(
                        "今天",
                        "Today",
                        kv(
                            field,
                            format!("{{ $gte: ISODate(\"{}\") }}", iso_of(local_today_utc)),
                        ),
                    ),
                    item(
                        "最近 1 小时",
                        "Last 1 hour",
                        kv(
                            field,
                            format!(
                                "{{ $gte: ISODate(\"{}\") }}",
                                iso_of(now_utc - Duration::hours(1))
                            ),
                        ),
                    ),
                    item(
                        "最近 24 小时",
                        "Last 24 hours",
                        kv(
                            field,
                            format!(
                                "{{ $gte: ISODate(\"{}\") }}",
                                iso_of(now_utc - Duration::hours(24))
                            ),
                        ),
                    ),
                    item(
                        "最近 7 天",
                        "Last 7 days",
                        kv(
                            field,
                            format!(
                                "{{ $gte: ISODate(\"{}\") }}",
                                iso_of(now_utc - Duration::days(7))
                            ),
                        ),
                    ),
                    item(
                        "最近 30 天",
                        "Last 30 days",
                        kv(
                            field,
                            format!(
                                "{{ $gte: ISODate(\"{}\") }}",
                                iso_of(now_utc - Duration::days(30))
                            ),
                        ),
                    ),
                ],
            });

            entries.push(ConditionMenuEntry::Separator);
            entries.push(common_submenu(field, Some("date")));
        }

        Bson::ObjectId(_) => {
            let lit = format_bson_query_literal(val);
            if ctx.array_element_of.is_none() {
                entries.push(item(
                    "等于当前 ObjectId",
                    "Equals this ObjectId",
                    kv(field, lit.clone()),
                ));
                entries.push(item(
                    "不等于当前 ObjectId ($ne)",
                    "Not equals ($ne)",
                    kv(field, format!("{{ $ne: {lit} }}")),
                ));
                entries.push(ConditionMenuEntry::Separator);
            }
            entries.push(item(
                "在列表中 ($in)",
                "In list ($in)",
                kv(field, format!("{{ $in: [{lit}] }}")),
            ));
            entries.push(item(
                "不在列表中 ($nin)",
                "Not in list ($nin)",
                kv(field, format!("{{ $nin: [{lit}] }}")),
            ));
            entries.push(ConditionMenuEntry::Separator);
            entries.push(item(
                "晚于当前 ObjectId ($gt)",
                "Greater than ($gt)",
                kv(field, format!("{{ $gt: {lit} }}")),
            ));
            entries.push(item(
                "早于当前 ObjectId ($lt)",
                "Less than ($lt)",
                kv(field, format!("{{ $lt: {lit} }}")),
            ));
            entries.push(ConditionMenuEntry::Separator);
            entries.push(common_submenu(field, Some("objectId")));
        }

        Bson::Boolean(b) => {
            entries.push(item("为 true", "Is true", kv(field, "true")));
            entries.push(item("为 false", "Is false", kv(field, "false")));
            entries.push(item(
                format!("不为 {b} ($ne)"),
                format!("Not {b} ($ne)"),
                kv(field, format!("{{ $ne: {b} }}")),
            ));
            entries.push(ConditionMenuEntry::Separator);
            entries.push(common_submenu(field, Some("bool")));
        }

        Bson::Array(arr) => {
            let n = arr.len();
            let fref = field_ref_literal(field);
            let size_expr = format!("{{ $size: {{ $ifNull: [{fref}, []] }} }}");
            let ge_n = n.max(1);
            let lt_n = n.max(1);
            let min_n = if n > 0 { 1 } else { 0 };
            let max_n = n.max(5);

            let mut size_entries = Vec::new();
            if n > 0 {
                size_entries.push(item(
                    format!("个数等于 {n} ($size: {n})"),
                    format!("Size equals {n} ($size: {n})"),
                    kv(field, format!("{{ $size: {n} }}")),
                ));
            }
            size_entries.push(item(
                "为空数组 ($size: 0)",
                "Is empty ($size: 0)",
                kv(field, "{ $size: 0 }"),
            ));
            size_entries.push(item(
                "非空数组 (> 0)",
                "Is non-empty (> 0)",
                kv(format!("{field}.0"), "{ $exists: true }"),
            ));
            size_entries.push(ConditionMenuEntry::Separator);
            size_entries.push(item(
                format!("个数大于 {n} (> {n})"),
                format!("Size > {n}"),
                FilterEntry::TopLevelExpr(format!("{{ $gt: [{size_expr}, {n}] }}")),
            ));
            size_entries.push(item(
                format!("个数大于等于 {ge_n} (>= {ge_n})"),
                format!("Size >= {ge_n}"),
                FilterEntry::TopLevelExpr(format!("{{ $gte: [{size_expr}, {ge_n}] }}")),
            ));
            size_entries.push(item(
                format!("个数小于 {lt_n} (< {lt_n})"),
                format!("Size < {lt_n}"),
                FilterEntry::TopLevelExpr(format!("{{ $lt: [{size_expr}, {lt_n}] }}")),
            ));
            size_entries.push(item(
                format!("个数小于等于 {n} (<= {n})"),
                format!("Size <= {n}"),
                FilterEntry::TopLevelExpr(format!("{{ $lte: [{size_expr}, {n}] }}")),
            ));
            size_entries.push(item(
                format!("个数在区间内 ({min_n} ~ {max_n})"),
                format!("Size between ({min_n} ~ {max_n})"),
                FilterEntry::TopLevelExpr(format!(
                    "{{ $and: [{{ $gte: [{size_expr}, {min_n}] }}, {{ $lte: [{size_expr}, {max_n}] }}] }}"
                )),
            ));

            entries.push(ConditionMenuEntry::Submenu {
                label_zh: "数组个数".to_string(),
                label_en: "Array Size".to_string(),
                entries: size_entries,
            });
            entries.push(ConditionMenuEntry::Separator);

            let scalar_lits: Vec<String> = arr
                .iter()
                .filter(|v| is_scalar_bson(v))
                .map(format_bson_query_literal)
                .take(2)
                .collect();
            let first_scalar = scalar_lits
                .first()
                .cloned()
                .unwrap_or_else(|| "\"value\"".to_string());
            let all_pair = if scalar_lits.len() >= 2 {
                format!("{}, {}", scalar_lits[0], scalar_lits[1])
            } else {
                first_scalar.clone()
            };
            let first_doc = arr.iter().find_map(|v| match v {
                Bson::Document(d) => Some(d),
                _ => None,
            });

            entries.push(item(
                "包含元素",
                "Contains element",
                kv(field, first_scalar.clone()),
            ));
            entries.push(item(
                "包含任一 ($in)",
                "Contains any ($in)",
                kv(field, format!("{{ $in: [{first_scalar}] }}")),
            ));
            entries.push(item(
                "不包含 ($nin)",
                "Does not contain ($nin)",
                kv(field, format!("{{ $nin: [{first_scalar}] }}")),
            ));
            entries.push(item(
                "同时包含全部 ($all)",
                "Contains all ($all)",
                kv(field, format!("{{ $all: [{all_pair}] }}")),
            ));

            let elem_match_tmpl = first_doc
                .map(format_elem_match_template)
                .unwrap_or_else(|| "{}".to_string());
            entries.push(item(
                "元素满足多条件 ($elemMatch)",
                "Element matches ($elemMatch)",
                kv(field, format!("{{ $elemMatch: {elem_match_tmpl} }}")),
            ));

            entries.push(ConditionMenuEntry::Separator);
            entries.push(common_submenu(field, Some("array")));
        }

        Bson::Document(doc) => {
            let fref = field_ref_literal(field);
            let kcount = doc.len();
            entries.push(item("为空对象 ({})", "Is empty object ({})", kv(field, "{}")));
            entries.push(item(
                "非空对象 ($ne: {})",
                "Is non-empty object ($ne: {})",
                kv(field, "{ $ne: {} }"),
            ));
            if let Some((first_key, _)) = doc.iter().next() {
                let prev_key = preview_string(first_key);
                entries.push(item(
                    format!("包含子字段 \"{prev_key}\" ($exists)"),
                    format!("Has sub-field \"{prev_key}\" ($exists)"),
                    kv(format!("{field}.{first_key}"), "{ $exists: true }"),
                ));
            }
            entries.push(item(
                format!("字段个数大于 {kcount}"),
                format!("Field count > {kcount}"),
                FilterEntry::TopLevelExpr(format!(
                    "{{ $gt: [{{ $size: {{ $objectToArray: {{ $ifNull: [{fref}, {{}}] }} }} }}, {kcount}] }}"
                )),
            ));
            entries.push(item(
                "精确等于当前对象",
                "Equals this object",
                kv(field, format_doc_query_literal(doc)),
            ));
            entries.push(ConditionMenuEntry::Separator);
            entries.push(common_submenu(field, Some("object")));
        }

        Bson::Null | Bson::Undefined => {
            entries.push(item(
                "为 null 或不存在",
                "Is null or missing",
                kv(field, "null"),
            ));
            entries.push(item(
                "严格为 null ($type: \"null\")",
                "Strictly null ($type: \"null\")",
                kv(field, "{ $type: \"null\" }"),
            ));
            entries.push(item(
                "不为 null ($ne: null)",
                "Is not null ($ne: null)",
                kv(field, "{ $ne: null }"),
            ));
            entries.push(ConditionMenuEntry::Separator);
            entries.push(item(
                "字段存在 ($exists: true)",
                "Field exists ($exists: true)",
                kv(field, "{ $exists: true }"),
            ));
            entries.push(item(
                "字段不存在 ($exists: false)",
                "Field missing ($exists: false)",
                kv(field, "{ $exists: false }"),
            ));
        }

        Bson::Timestamp(_) => {
            let lit = format_bson_query_literal(val);
            entries.push(item("等于当前值", "Equals current value", kv(field, lit.clone())));
            entries.push(item(
                "不等于当前值 ($ne)",
                "Not equals ($ne)",
                kv(field, format!("{{ $ne: {lit} }}")),
            ));
            entries.push(item(
                "晚于当前值 ($gt)",
                "Greater than ($gt)",
                kv(field, format!("{{ $gt: {lit} }}")),
            ));
            entries.push(item(
                "早于当前值 ($lt)",
                "Less than ($lt)",
                kv(field, format!("{{ $lt: {lit} }}")),
            ));
            entries.push(ConditionMenuEntry::Separator);
            entries.push(common_submenu(field, Some("timestamp")));
        }

        other => {
            let lit = format_bson_query_literal(other);
            entries.push(item("等于当前值", "Equals current value", kv(field, lit.clone())));
            entries.push(item(
                "不等于当前值 ($ne)",
                "Not equals ($ne)",
                kv(field, format!("{{ $ne: {lit} }}")),
            ));
            entries.push(ConditionMenuEntry::Separator);
            entries.push(common_submenu(field, Some(bson_type_alias(other))));
        }
    }

    entries
}


pub fn merge_condition_into_script(
    script: &str,
    default_collection: &str,
    entry: &FilterEntry,
) -> String {
    let raw = try_merge_into_existing(script, entry).unwrap_or_else(|| {
        let target_coll = crate::mongo::autocomplete::extract_collection_target(script, default_collection)
            .map(|d| d.name)
            .unwrap_or_else(|| default_collection.to_string());
        let base = default_find_statement(&target_coll);
        try_merge_into_existing(&base, entry)
            .unwrap_or_else(|| format!("{{ {} }}", entry.format_pair()))
    });
    format_shell_statement(&raw).unwrap_or(raw)
}

fn try_merge_into_existing(script: &str, entry: &FilterEntry) -> Option<String> {
    let bytes = script.as_bytes();
    let start = skip_ws_and_comments(script, 0);
    if start >= bytes.len() {
        return None;
    }

    match bytes[start] {
        b'{' => {
            let end = find_matching_delim(script, start, b'{', b'}')?;
            let merged_obj = merge_into_object_str(&script[start..=end], entry)?;
            let mut out = String::with_capacity(script.len() + merged_obj.len());
            out.push_str(&script[..start]);
            out.push_str(&merged_obj);
            out.push_str(&script[end + 1..]);
            Some(out)
        }
        b'[' => {
            let end = find_matching_delim(script, start, b'[', b']')?;
            let merged_arr = merge_into_pipeline_str(&script[start..=end], entry)?;
            let mut out = String::with_capacity(script.len() + merged_arr.len());
            out.push_str(&script[..start]);
            out.push_str(&merged_arr);
            out.push_str(&script[end + 1..]);
            Some(out)
        }
        _ => merge_into_db_call(script, start, entry),
    }
}

fn merge_into_db_call(script: &str, start: usize, entry: &FilterEntry) -> Option<String> {
    let bytes = script.as_bytes();
    let (ident, mut i) = read_ident(script, start)?;
    if ident != "db" {
        return None;
    }
    i = skip_ws_and_comments(script, i);
    if i >= bytes.len() {
        return None;
    }

    if bytes[i] == b'[' {
        let close = find_matching_delim(script, i, b'[', b']')?;
        i = close + 1;
    } else if bytes[i] == b'.' {
        i = skip_ws_and_comments(script, i + 1);
        let (member, after_member) = read_ident(script, i)?;
        i = skip_ws_and_comments(script, after_member);
        if member == "getCollection" && bytes.get(i) == Some(&b'(') {
            let close = find_matching_delim(script, i, b'(', b')')?;
            i = close + 1;
        }
    } else {
        return None;
    }

    i = skip_ws_and_comments(script, i);
    if bytes.get(i) != Some(&b'.') {
        return None;
    }
    i = skip_ws_and_comments(script, i + 1);
    let (method, after_method) = read_ident(script, i)?;
    let lparen = skip_ws_and_comments(script, after_method);
    if bytes.get(lparen) != Some(&b'(') {
        return None;
    }
    let rparen = find_matching_delim(script, lparen, b'(', b')')?;
    let args = split_top_level_args(script, lparen + 1, rparen);

    match method {
        "find" | "findOne" | "count" | "countDocuments" | "updateOne" | "updateMany"
        | "replaceOne" | "deleteOne" | "deleteMany" => {
            if args.is_empty() {
                let inserted = format!("{{ {} }}", entry.format_pair());
                return Some(replace_span(script, lparen + 1, rparen, &inserted));
            }
            let (a0_s, a0_e) = args[0];
            if bytes.get(a0_s) == Some(&b'{') && bytes.get(a0_e.saturating_sub(1)) == Some(&b'}') {
                let merged_obj = merge_into_object_str(&script[a0_s..a0_e], entry)?;
                return Some(replace_span(script, a0_s, a0_e, &merged_obj));
            }
            let a0_trimmed = script[a0_s..a0_e].trim();
            if a0_trimmed == "null" || a0_trimmed == "undefined" {
                let inserted = format!("{{ {} }}", entry.format_pair());
                return Some(replace_span(script, a0_s, a0_e, &inserted));
            }
            None
        }
        "distinct" => {
            if args.is_empty() {
                return None;
            }
            if args.len() == 1 {
                let (_, a0_e) = args[0];
                let inserted = format!(", {{ {} }}", entry.format_pair());
                return Some(replace_span(script, a0_e, a0_e, &inserted));
            }
            let (a1_s, a1_e) = args[1];
            if bytes.get(a1_s) == Some(&b'{') && bytes.get(a1_e.saturating_sub(1)) == Some(&b'}') {
                let merged_obj = merge_into_object_str(&script[a1_s..a1_e], entry)?;
                return Some(replace_span(script, a1_s, a1_e, &merged_obj));
            }
            None
        }
        "aggregate" => {
            if args.is_empty() {
                let inserted = format!("[{{ $match: {{ {} }} }}]", entry.format_pair());
                return Some(replace_span(script, lparen + 1, rparen, &inserted));
            }
            let (a0_s, a0_e) = args[0];
            if bytes.get(a0_s) == Some(&b'[') && bytes.get(a0_e.saturating_sub(1)) == Some(&b']') {
                let merged_arr = merge_into_pipeline_str(&script[a0_s..a0_e], entry)?;
                return Some(replace_span(script, a0_s, a0_e, &merged_arr));
            }
            None
        }
        _ => None,
    }
}

fn replace_span(src: &str, start: usize, end: usize, replacement: &str) -> String {
    let mut out = String::with_capacity(src.len() + replacement.len());
    out.push_str(&src[..start]);
    out.push_str(replacement);
    out.push_str(&src[end..]);
    out
}

#[derive(Debug)]
struct ObjPropSpan {
    key_unquoted: String,
    val_start: usize,
    val_end: usize,
}

fn merge_into_object_str(obj_src: &str, entry: &FilterEntry) -> Option<String> {
    let bytes = obj_src.as_bytes();
    if bytes.first() != Some(&b'{') || bytes.last() != Some(&b'}') {
        return None;
    }

    let props = parse_object_top_level_props(obj_src, 1, bytes.len() - 1)?;
    let pair_str = entry.format_pair();

    if props.is_empty() {
        return Some(format!("{{ {pair_str} }}"));
    }

    if props.len() == 1 && props[0].key_unquoted == "$and" {
        let p = &props[0];
        if bytes.get(p.val_start) == Some(&b'[')
            && bytes.get(p.val_end.saturating_sub(1)) == Some(&b']')
        {
            let new_arr = append_into_array_str(&obj_src[p.val_start..p.val_end], &format!("{{ {pair_str} }}"))?;
            return Some(replace_span(obj_src, p.val_start, p.val_end, &new_arr));
        }
    }

    let new_key = entry.key_name();
    let has_collision = props.iter().any(|p| p.key_unquoted == new_key);

    if !has_collision {
        let insert_at = props.last().unwrap().val_end;
        let rest_ws = skip_ws_and_comments(obj_src, insert_at);
        let has_trailing_comma = bytes.get(rest_ws) == Some(&b',');
        let insertion = if has_trailing_comma {
            return Some(replace_span(
                obj_src,
                rest_ws + 1,
                rest_ws + 1,
                &format!(" {pair_str}"),
            ));
        } else {
            format!(", {pair_str}")
        };
        return Some(replace_span(obj_src, insert_at, insert_at, &insertion));
    }

    if let Some(and_prop) = props.iter().find(|p| p.key_unquoted == "$and") {
        if bytes.get(and_prop.val_start) == Some(&b'[')
            && bytes.get(and_prop.val_end.saturating_sub(1)) == Some(&b']')
        {
            let new_arr = append_into_array_str(
                &obj_src[and_prop.val_start..and_prop.val_end],
                &format!("{{ {pair_str} }}"),
            )?;
            return Some(replace_span(
                obj_src,
                and_prop.val_start,
                and_prop.val_end,
                &new_arr,
            ));
        }
    }

    Some(format!("{{ $and: [{obj_src}, {{ {pair_str} }}] }}"))
}

fn append_into_array_str(arr_src: &str, elem_str: &str) -> Option<String> {
    let bytes = arr_src.as_bytes();
    if bytes.first() != Some(&b'[') || bytes.last() != Some(&b']') {
        return None;
    }
    let items = split_top_level_args(arr_src, 1, bytes.len() - 1);
    if items.is_empty() {
        return Some(format!("[{elem_str}]"));
    }
    let last_end = items.last().unwrap().1;
    let rest_ws = skip_ws_and_comments(arr_src, last_end);
    if bytes.get(rest_ws) == Some(&b',') {
        Some(replace_span(
            arr_src,
            rest_ws + 1,
            rest_ws + 1,
            &format!(" {elem_str}"),
        ))
    } else {
        Some(replace_span(
            arr_src,
            last_end,
            last_end,
            &format!(", {elem_str}"),
        ))
    }
}

fn merge_into_pipeline_str(arr_src: &str, entry: &FilterEntry) -> Option<String> {
    let bytes = arr_src.as_bytes();
    if bytes.first() != Some(&b'[') || bytes.last() != Some(&b']') {
        return None;
    }
    let stages = split_top_level_args(arr_src, 1, bytes.len() - 1);
    let pair_str = entry.format_pair();
    if stages.is_empty() {
        return Some(format!("[{{ $match: {{ {pair_str} }} }}]"));
    }

    let (s0_s, s0_e) = stages[0];
    let mut must_stay_first = false;
    if bytes.get(s0_s) == Some(&b'{') && bytes.get(s0_e.saturating_sub(1)) == Some(&b'}') {
        let stage0 = &arr_src[s0_s..s0_e];
        if let Some(props) = parse_object_top_level_props(stage0, 1, stage0.len() - 1) {
            if props.len() == 1 && props[0].key_unquoted == "$match" {
                let p = &props[0];
                let s0_bytes = stage0.as_bytes();
                if s0_bytes.get(p.val_start) == Some(&b'{')
                    && s0_bytes.get(p.val_end.saturating_sub(1)) == Some(&b'}')
                {
                    let merged_match =
                        merge_into_object_str(&stage0[p.val_start..p.val_end], entry)?;
                    let new_stage0 = replace_span(stage0, p.val_start, p.val_end, &merged_match);
                    return Some(replace_span(arr_src, s0_s, s0_e, &new_stage0));
                }
            }
            must_stay_first = props.iter().any(|p| {
                matches!(
                    p.key_unquoted.as_str(),
                    "$geoNear" | "$search" | "$searchMeta" | "$collStats" | "$indexStats"
                )
            });
        }
    }

    if must_stay_first {
        if let Some(&(s1_s, s1_e)) = stages.get(1) {
            if bytes.get(s1_s) == Some(&b'{') && bytes.get(s1_e.saturating_sub(1)) == Some(&b'}') {
                let stage1 = &arr_src[s1_s..s1_e];
                if let Some(props) = parse_object_top_level_props(stage1, 1, stage1.len() - 1) {
                    if props.len() == 1 && props[0].key_unquoted == "$match" {
                        let p = &props[0];
                        let s1_bytes = stage1.as_bytes();
                        if s1_bytes.get(p.val_start) == Some(&b'{')
                            && s1_bytes.get(p.val_end.saturating_sub(1)) == Some(&b'}')
                        {
                            let merged_match =
                                merge_into_object_str(&stage1[p.val_start..p.val_end], entry)?;
                            let new_stage1 =
                                replace_span(stage1, p.val_start, p.val_end, &merged_match);
                            return Some(replace_span(arr_src, s1_s, s1_e, &new_stage1));
                        }
                    }
                }
            }
        }
        return Some(replace_span(
            arr_src,
            s0_e,
            s0_e,
            &format!(", {{ $match: {{ {pair_str} }} }}"),
        ));
    }

    Some(replace_span(
        arr_src,
        s0_s,
        s0_s,
        &format!("{{ $match: {{ {pair_str} }} }}, "),
    ))
}


fn skip_ws_and_comments(s: &str, mut i: usize) -> usize {
    let bytes = s.as_bytes();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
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
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        break;
    }
    i
}

fn skip_quoted_string(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let quote = *bytes.get(start)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == quote {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

fn skip_regex_literal(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&b'/') {
        return None;
    }
    let mut i = start + 1;
    let mut in_class = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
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
        } else if b == b'\n' {
            return None;
        }
        i += 1;
    }
    None
}

fn read_ident(s: &str, start: usize) -> Option<(&str, usize)> {
    let first = s.get(start..)?.chars().next()?;
    if !(first.is_alphabetic() || first == '_' || first == '$') {
        return None;
    }
    let mut i = start + first.len_utf8();
    while i < s.len() {
        let Some(c) = s[i..].chars().next() else {
            break;
        };
        if c.is_alphanumeric() || c == '_' || c == '$' {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    Some((&s[start..i], i))
}

fn read_numeric_key(s: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    if !bytes.get(start).is_some_and(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut i = start + 1;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        i += 1;
    }
    Some((&s[start..i], i))
}

fn find_matching_delim(s: &str, start: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&open) {
        return None;
    }
    let mut depth = 0usize;
    let mut i = start;
    let mut prev_allows_regex = true;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*') {
            i = skip_ws_and_comments(s, i);
            continue;
        }
        if b == b'"' || b == b'\'' {
            i = skip_quoted_string(s, i)?;
            prev_allows_regex = false;
            continue;
        }
        if b == b'/' && prev_allows_regex {
            if let Some(end_re) = skip_regex_literal(s, i) {
                i = end_re;
                prev_allows_regex = false;
                continue;
            }
        }
        if b == open {
            depth += 1;
            prev_allows_regex = true;
        } else if b == close {
            depth = depth.saturating_sub(1);
            prev_allows_regex = false;
            if depth == 0 {
                return Some(i);
            }
        } else {
            prev_allows_regex = matches!(b, b'(' | b'[' | b'{' | b',' | b':' | b'=' | b'!');
        }
        i += 1;
    }
    None
}

fn trim_span_ws_and_comments(s: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    let sub = &s[start..end];
    let rel_s = skip_ws_and_comments(sub, 0);
    if rel_s >= sub.len() {
        return None;
    }
    let mut last_end = rel_s;
    let bytes = sub.as_bytes();
    let mut i = rel_s;
    let mut prev_allows_regex = true;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*') {
            i = skip_ws_and_comments(sub, i);
            continue;
        }
        if b == b'"' || b == b'\'' {
            let next_i = skip_quoted_string(sub, i).unwrap_or(bytes.len());
            last_end = next_i;
            i = next_i;
            prev_allows_regex = false;
            continue;
        }
        if b == b'/' && prev_allows_regex {
            if let Some(end_re) = skip_regex_literal(sub, i) {
                last_end = end_re;
                i = end_re;
                prev_allows_regex = false;
                continue;
            }
        }
        prev_allows_regex = matches!(b, b'(' | b'[' | b'{' | b',' | b':' | b'=' | b'!');
        i += 1;
        last_end = i;
    }
    if last_end <= rel_s {
        None
    } else {
        Some((start + rel_s, start + last_end))
    }
}

fn split_top_level_args(s: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut result = Vec::new();
    let mut seg_start = start;
    let mut i = start;
    let mut depth_brace = 0usize;
    let mut depth_bracket = 0usize;
    let mut depth_paren = 0usize;
    let mut prev_allows_regex = true;

    while i < end {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < end && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*') {
            i = skip_ws_and_comments(s, i).min(end);
            continue;
        }
        if b == b'"' || b == b'\'' {
            if let Some(next_i) = skip_quoted_string(s, i) {
                i = next_i.min(end);
                prev_allows_regex = false;
                continue;
            }
            break;
        }
        if b == b'/' && prev_allows_regex {
            if let Some(next_i) = skip_regex_literal(s, i) {
                i = next_i.min(end);
                prev_allows_regex = false;
                continue;
            }
        }
        match b {
            b'{' => {
                depth_brace += 1;
                prev_allows_regex = true;
            }
            b'}' => {
                depth_brace = depth_brace.saturating_sub(1);
                prev_allows_regex = false;
            }
            b'[' => {
                depth_bracket += 1;
                prev_allows_regex = true;
            }
            b']' => {
                depth_bracket = depth_bracket.saturating_sub(1);
                prev_allows_regex = false;
            }
            b'(' => {
                depth_paren += 1;
                prev_allows_regex = true;
            }
            b')' => {
                depth_paren = depth_paren.saturating_sub(1);
                prev_allows_regex = false;
            }
            b',' if depth_brace == 0 && depth_bracket == 0 && depth_paren == 0 => {
                if let Some(span) = trim_span_ws_and_comments(s, seg_start, i) {
                    result.push(span);
                }
                seg_start = i + 1;
                prev_allows_regex = true;
            }
            _ => {
                prev_allows_regex = matches!(b, b':' | b'=' | b'!');
            }
        }
        i += 1;
    }

    if let Some(span) = trim_span_ws_and_comments(s, seg_start, end) {
        result.push(span);
    }
    result
}

fn unquote_js_key(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        serde_json::from_str::<String>(raw).ok()
    } else if bytes.len() >= 2 && bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'' {
        let inner = &raw[1..raw.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(esc) = chars.next() {
                    match esc {
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        other => out.push(other),
                    }
                }
            } else {
                out.push(c);
            }
        }
        Some(out)
    } else {
        Some(raw.to_string())
    }
}

fn parse_object_top_level_props(
    s: &str,
    start: usize,
    end: usize,
) -> Option<Vec<ObjPropSpan>> {
    let bytes = s.as_bytes();
    let entries = split_top_level_args(s, start, end);
    let mut props = Vec::with_capacity(entries.len());

    for (e_s, e_e) in entries {
        let b0 = *bytes.get(e_s)?;
        let (key_unquoted, after_key) = if b0 == b'"' || b0 == b'\'' {
            let key_end = skip_quoted_string(s, e_s)?;
            if key_end > e_e {
                return None;
            }
            (unquote_js_key(&s[e_s..key_end])?, key_end)
        } else if let Some((ident, ident_end)) = read_ident(s, e_s) {
            if ident_end > e_e {
                return None;
            }
            (ident.to_string(), ident_end)
        } else if let Some((num, num_end)) = read_numeric_key(s, e_s) {
            if num_end > e_e {
                return None;
            }
            (num.to_string(), num_end)
        } else {
            return None;
        };

        let colon = skip_ws_and_comments(s, after_key);
        if colon >= e_e || bytes[colon] != b':' {
            return None;
        }
        let (val_start, val_end) = trim_span_ws_and_comments(s, colon + 1, e_e)?;
        props.push(ObjPropSpan {
            key_unquoted,
            val_start,
            val_end,
        });
    }

    Some(props)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mongo::shell::parse_shell_statement;
    use mongodb::bson::{
        doc, oid::ObjectId, spec::BinarySubtype, Binary, DateTime, Decimal128, Regex, Timestamp,
    };

    fn collect_all_items<'a>(
        entries: &'a [ConditionMenuEntry],
        out: &mut Vec<&'a ConditionMenuItem>,
    ) {
        for e in entries {
            match e {
                ConditionMenuEntry::Item(it) => out.push(it),
                ConditionMenuEntry::Submenu { entries, .. } => collect_all_items(entries, out),
                ConditionMenuEntry::Separator => {}
            }
        }
    }

    #[test]
    fn every_generated_condition_for_all_bson_types_parses_and_formats_cleanly() {
        let sample_cases: Vec<(&str, FieldConditionContext)> = vec![
            (
                "string",
                FieldConditionContext {
                    field_path: "email".into(),
                    value: Some(Bson::String("alice+dev(test).com".into())),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "int32",
                FieldConditionContext {
                    field_path: "age".into(),
                    value: Some(Bson::Int32(28)),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "int64",
                FieldConditionContext {
                    field_path: "bigId".into(),
                    value: Some(Bson::Int64(9_007_199_254_740_999)),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "double",
                FieldConditionContext {
                    field_path: "score".into(),
                    value: Some(Bson::Double(98.5)),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "decimal128",
                FieldConditionContext {
                    field_path: "price".into(),
                    value: Some(Bson::Decimal128("19.99".parse::<Decimal128>().unwrap())),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "date",
                FieldConditionContext {
                    field_path: "createdAt".into(),
                    value: Some(Bson::DateTime(DateTime::parse_rfc3339_str("2026-12-24T02:30:00Z").unwrap())),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "object_id",
                FieldConditionContext {
                    field_path: "_id".into(),
                    value: Some(Bson::ObjectId(
                        ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap(),
                    )),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "boolean",
                FieldConditionContext {
                    field_path: "active".into(),
                    value: Some(Bson::Boolean(true)),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "array_scalars",
                FieldConditionContext {
                    field_path: "tags".into(),
                    value: Some(Bson::Array(vec![
                        Bson::String("rust".into()),
                        Bson::String("mongo".into()),
                        Bson::String("gui".into()),
                    ])),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "array_empty",
                FieldConditionContext {
                    field_path: "emptyTags".into(),
                    value: Some(Bson::Array(vec![])),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "array_objects",
                FieldConditionContext {
                    field_path: "items".into(),
                    value: Some(Bson::Array(vec![Bson::Document(
                        doc! { "sku": "A-1", "qty": 2 },
                    )])),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "array_scalar_elem",
                FieldConditionContext {
                    field_path: "tags".into(),
                    value: Some(Bson::String("vip".into())),
                    array_element_of: Some("tags".into()),
                    elem_match_parent: None,
                },
            ),
            (
                "array_object_elem",
                FieldConditionContext {
                    field_path: "items".into(),
                    value: Some(Bson::Document(doc! { "sku": "A-1", "qty": 2 })),
                    array_element_of: Some("items".into()),
                    elem_match_parent: None,
                },
            ),
            (
                "array_object_subfield",
                FieldConditionContext {
                    field_path: "items.qty".into(),
                    value: Some(Bson::Int32(2)),
                    array_element_of: None,
                    elem_match_parent: Some(("items".into(), "qty".into())),
                },
            ),
            (
                "nested_object",
                FieldConditionContext {
                    field_path: "profile".into(),
                    value: Some(Bson::Document(doc! { "city": "Shanghai", "vip": true })),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "null",
                FieldConditionContext {
                    field_path: "deletedAt".into(),
                    value: Some(Bson::Null),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "missing_table_cell",
                FieldConditionContext {
                    field_path: "optionalField".into(),
                    value: None,
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "timestamp",
                FieldConditionContext {
                    field_path: "ts".into(),
                    value: Some(Bson::Timestamp(Timestamp {
                        time: 1700000000,
                        increment: 1,
                    })),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "regex",
                FieldConditionContext {
                    field_path: "pattern".into(),
                    value: Some(Bson::RegularExpression(Regex {
                        pattern: "^abc/def$".into(),
                        options: "i".into(),
                    })),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
            (
                "binary",
                FieldConditionContext {
                    field_path: "bin".into(),
                    value: Some(Bson::Binary(Binary {
                        subtype: BinarySubtype::Generic,
                        bytes: vec![1, 2, 3, 4],
                    })),
                    array_element_of: None,
                    elem_match_parent: None,
                },
            ),
        ];

        for (case_name, ctx) in &sample_cases {
            let menu = build_field_condition_menu(ctx);
            let mut items = Vec::new();
            collect_all_items(&menu, &mut items);
            assert!(
                !items.is_empty(),
                "case `{case_name}` should produce at least one menu item"
            );

            for it in items {
                let merged = merge_condition_into_script(
                    "db.getCollection('users').find({})",
                    "users",
                    &it.entry,
                );
                assert!(
                    parse_shell_statement(&merged, "users").is_ok(),
                    "case `{case_name}` item `{}` produced unparseable script:\n{merged}",
                    it.label_zh
                );
                assert!(
                    format_shell_statement(&merged).is_ok(),
                    "case `{case_name}` item `{}` failed formatting:\n{merged}",
                    it.label_zh
                );
            }
        }
    }

    #[test]
    fn array_size_conditions_cover_exact_empty_nonempty_and_comparisons() {
        let ctx = FieldConditionContext {
            field_path: "tags".into(),
            value: Some(Bson::Array(vec![
                Bson::String("a".into()),
                Bson::String("b".into()),
                Bson::String("c".into()),
            ])),
            array_element_of: None,
            elem_match_parent: None,
        };
        let menu = build_field_condition_menu(&ctx);
        let size_sub = menu
            .iter()
            .find_map(|e| match e {
                ConditionMenuEntry::Submenu {
                    label_zh, entries, ..
                } if label_zh == "数组个数" => Some(entries),
                _ => None,
            })
            .expect("array menu should expose array size submenu");

        let mut items = Vec::new();
        collect_all_items(size_sub, &mut items);
        let pairs: Vec<String> = items.iter().map(|i| i.entry.format_pair()).collect();
        assert!(pairs.iter().any(|p| p == "tags: { $size: 3 }"));
        assert!(pairs.iter().any(|p| p == "tags: { $size: 0 }"));
        assert!(pairs.iter().any(|p| p == "\"tags.0\": { $exists: true }"));
        assert!(pairs
            .iter()
            .any(|p| p.contains("$expr") && p.contains("$gt") && p.contains("$ifNull")));
        assert!(pairs
            .iter()
            .any(|p| p.contains("$expr") && p.contains("$lte") && p.contains("$ifNull")));
    }

    #[test]
    fn merge_appends_new_key_preserves_chain_and_handles_collisions_with_and() {
        let s1 = "db.getCollection('users').find({ status: 'active' }, { name: 1 }).sort({ _id: -1 }).limit(20)";
        let m1 = merge_condition_into_script(s1, "users", &kv("tags", "{ $size: 3 }"));
        assert!(m1.contains("status: 'active'"));
        assert!(m1.contains("tags: { $size: 3 }"));
        assert!(m1.contains(".sort("));
        assert!(m1.contains(".limit(20)"));
        assert!(parse_shell_statement(&m1, "users").is_ok());

        let m2 = merge_condition_into_script(&m1, "users", &kv("tags", "{ $in: [\"rust\"] }"));
        assert!(m2.contains("$and"));
        assert!(m2.contains("$size: 3"));
        assert!(m2.contains("$in: [\"rust\"]"));
        assert!(parse_shell_statement(&m2, "users").is_ok());

        let m3 = merge_condition_into_script(&m2, "users", &kv("age", "{ $gte: 18 }"));
        assert_eq!(m3.matches("$and").count(), 1);
        assert!(m3.contains("age: { $gte: 18 }"));
        assert!(parse_shell_statement(&m3, "users").is_ok());

        let m4 = merge_condition_into_script(
            "db.users.find()",
            "users",
            &kv("active", "true"),
        );
        assert!(m4.contains("active: true"));
        assert!(parse_shell_statement(&m4, "users").is_ok());

        let agg1 = "db.getCollection('orders').aggregate([{ $match: { paid: true } }, { $limit: 10 }])";
        let ma1 = merge_condition_into_script(agg1, "orders", &kv("items.0", "{ $exists: true }"));
        assert_eq!(ma1.matches("$match").count(), 1);
        assert!(ma1.contains("paid: true"));
        assert!(ma1.contains("\"items.0\": { $exists: true }"));
        assert!(parse_shell_statement(&ma1, "orders").is_ok());

        let agg2 = "db.getCollection('orders').aggregate([{ $sort: { _id: -1 } }])";
        let ma2 = merge_condition_into_script(agg2, "orders", &kv("total", "{ $gt: 100 }"));
        assert!(ma2.contains("$match"));
        assert!(ma2.contains("total: { $gt: 100 }"));
        assert!(ma2.contains("$sort"));
        assert!(parse_shell_statement(&ma2, "orders").is_ok());

        let bare = merge_condition_into_script("{}", "users", &kv("name", "\"Alice\""));
        assert!(bare.contains("name: \"Alice\""));
        assert!(parse_shell_statement(&bare, "users").is_ok());

        let dist = merge_condition_into_script(
            "db.users.distinct('role')",
            "users",
            &kv("active", "true"),
        );
        assert!(dist.contains("'role'"));
        assert!(dist.contains("active: true"));
        assert!(parse_shell_statement(&dist, "users").is_ok());
    }

    #[test]
    fn merge_handles_unicode_idents_numeric_keys_null_filter_and_first_stage_pipelines() {
        let cn = "db.用户表.find({ 状态: '正常' }).limit(5)";
        let cn_merged = merge_condition_into_script(cn, "用户表", &kv("年龄", "{ $gte: 18 }"));
        assert!(cn_merged.contains("db.用户表"), "got:\n{cn_merged}");
        assert!(cn_merged.contains(".find("), "got:\n{cn_merged}");
        assert!(cn_merged.contains("状态: '正常'"), "got:\n{cn_merged}");
        assert!(cn_merged.contains("年龄"), "got:\n{cn_merged}");
        assert!(cn_merged.contains("$gte: 18"), "got:\n{cn_merged}");
        assert!(cn_merged.contains(".limit(5)"), "got:\n{cn_merged}");
        assert!(parse_shell_statement(&cn_merged, "用户表").is_ok());

        let num_key = "db.items.find({ 0: 'first' })";
        let num_merged = merge_condition_into_script(num_key, "items", &kv("active", "true"));
        assert!(num_merged.contains("0: 'first'"));
        assert!(num_merged.contains("active: true"));

        let null_q = "db.users.find(null, { name: 1 })";
        let null_merged = merge_condition_into_script(null_q, "users", &kv("age", "20"));
        assert!(null_merged.contains("age: 20"));
        assert!(null_merged.contains("name: 1"));
        assert!(!null_merged.contains("null"));
        assert!(parse_shell_statement(&null_merged, "users").is_ok());

        let undef_q = "db.users.find(undefined, { name: 1 })";
        let undef_merged = merge_condition_into_script(undef_q, "users", &kv("age", "20"));
        assert!(undef_merged.contains("age: 20"));
        assert!(undef_merged.contains("name: 1"));
        assert!(parse_shell_statement(&undef_merged, "users").is_ok());

        let geo = "db.places.aggregate([{ $geoNear: { near: [0, 0], distanceField: 'dist' } }, { $limit: 5 }])";
        let geo1 = merge_condition_into_script(geo, "places", &kv("open", "true"));
        let geo_pos = geo1.find("$geoNear").expect("$geoNear must remain");
        let match_pos = geo1.find("$match").expect("$match must be inserted");
        assert!(geo_pos < match_pos, "$geoNear must stay before $match:\n{geo1}");
        assert!(parse_shell_statement(&geo1, "places").is_ok());

        let geo2 = merge_condition_into_script(&geo1, "places", &kv("rating", "{ $gte: 4 }"));
        assert_eq!(geo2.matches("$match").count(), 1);
        assert!(geo2.contains("open: true"));
        assert!(geo2.contains("rating: { $gte: 4 }"));
        assert!(parse_shell_statement(&geo2, "places").is_ok());
    }

    #[test]
    fn extreme_datetime_conditions_do_not_panic_and_stay_parseable() {
        let extreme_dates = [
            mongodb::bson::DateTime::from_millis(253_402_300_799_999),
            mongodb::bson::DateTime::from_millis(8_640_000_000_000_000),
            mongodb::bson::DateTime::from_millis(i64::MAX),
        ];

        for dt in extreme_dates {
            let ctx = FieldConditionContext {
                field_path: "createdAt".into(),
                value: Some(Bson::DateTime(dt)),
                array_element_of: None,
                elem_match_parent: None,
            };
            let menu = build_field_condition_menu(&ctx);
            let mut items = Vec::new();
            collect_all_items(&menu, &mut items);
            assert!(!items.is_empty());
            for it in items {
                let merged = merge_condition_into_script(
                    "db.getCollection('events').find({})",
                    "events",
                    &it.entry,
                );
                assert!(
                    parse_shell_statement(&merged, "events").is_ok(),
                    "extreme date {:?} item `{}` produced unparseable script:\n{merged}",
                    dt,
                    it.label_zh
                );
            }
        }
    }
}

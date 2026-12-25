use crate::mongo::schema::CollectionSchema;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedCollection {
    pub name: String,
    pub confirmed: bool,
    pub explicit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Field,
    NestedField,
    Operator,
    Collection,
    Method,
    Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub detail: String,
    pub bson_type: Option<&'static str>,
    pub kind: CompletionKind,
    pub insert_text: String,
    pub cursor_offset: usize,
    pub match_indices: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct CompletionResult {
    pub replace_start: usize,
    pub replace_end: usize,
    #[allow(dead_code)]
    pub prefix: String,
    pub items: Vec<CompletionItem>,
    pub auto_trigger: bool,
    pub source_collection: Option<String>,
}

pub fn is_valid_unquoted_js_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

pub fn extract_collection_target(
    script: &str,
    default_collection: &str,
) -> Option<DetectedCollection> {
    let bytes = script.as_bytes();
    let mut i = skip_ws_and_comments(script, 0);
    if i >= bytes.len() {
        return None;
    }

    if bytes[i] == b'{' || bytes[i] == b'[' {
        if !default_collection.is_empty() {
            return Some(DetectedCollection {
                name: default_collection.to_string(),
                confirmed: true,
                explicit: false,
            });
        }
        return None;
    }

    let (ident, next_i) = read_ident(script, i)?;
    if ident != "db" {
        return None;
    }
    i = skip_ws_and_comments(script, next_i);
    if i >= bytes.len() {
        return None;
    }

    if bytes[i] == b'[' {
        i = skip_ws_and_comments(script, i + 1);
        let (coll, after_str) = read_closed_string(script, i)?;
        if coll.is_empty() {
            return None;
        }
        let after_ws = skip_ws_and_comments(script, after_str);
        let confirmed = bytes.get(after_ws) == Some(&b']');
        return Some(DetectedCollection {
            name: coll,
            confirmed,
            explicit: true,
        });
    }

    if bytes[i] != b'.' {
        return None;
    }
    i = skip_ws_and_comments(script, i + 1);
    let (member, after_member) = read_ident(script, i)?;

    if member == "getCollection" || member == "createCollection" {
        let mut p = skip_ws_and_comments(script, after_member);
        if bytes.get(p) != Some(&b'(') {
            return None;
        }
        p = skip_ws_and_comments(script, p + 1);
        let (coll, after_str) = read_closed_string(script, p)?;
        if coll.is_empty() {
            return None;
        }
        let after_ws = skip_ws_and_comments(script, after_str);
        let confirmed = bytes.get(after_ws) == Some(&b')')
            || (member == "createCollection" && bytes.get(after_ws) == Some(&b','));
        return Some(DetectedCollection {
            name: coll,
            confirmed,
            explicit: true,
        });
    }

    let after_ws = skip_ws_and_comments(script, after_member);
    if bytes.get(after_ws) == Some(&b'.') {
        return Some(DetectedCollection {
            name: member.to_string(),
            confirmed: true,
            explicit: true,
        });
    }

    None
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut next = idx + 1;
    while next < s.len() && !s.is_char_boundary(next) {
        next += 1;
    }
    next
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
            if i + 1 < bytes.len() {
                i += 2;
            } else {
                return bytes.len();
            }
            continue;
        }
        break;
    }
    i
}

fn read_ident(s: &str, start: usize) -> Option<(&str, usize)> {
    let ch = s.get(start..)?.chars().next()?;
    if !(ch.is_alphabetic() || ch == '_' || ch == '$') {
        return None;
    }
    let mut i = start + ch.len_utf8();
    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        if c.is_alphanumeric() || c == '_' || c == '$' {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    Some((&s[start..i], i))
}

fn read_closed_string(s: &str, start: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    let quote = *bytes.get(start)?;
    if quote != b'\'' && quote != b'"' {
        return None;
    }
    let mut i = start + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            let next_ch = s[i + 1..].chars().next()?;
            out.push(next_ch);
            i += 1 + next_ch.len_utf8();
            continue;
        }
        if b == quote {
            return Some((out, i + 1));
        }
        let ch = s[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    None
}


#[derive(Debug, Clone, PartialEq, Eq)]
enum ScanTokKind {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Colon,
    Comma,
    Dot,
    Semicolon,
    Ident(String),
    StringLit { raw: String, unquoted: String },
    Other,
}

#[derive(Debug, Clone)]
struct ScanTok {
    kind: ScanTokKind,
    start: usize,
    end: usize,
}

#[derive(Debug)]
enum CursorTail {
    InComment,
    InRegex,
    InString {
        quote: char,
        content_start: usize,
        content: String,
    },
    None,
}

fn scan_prefix(prefix_str: &str) -> (Vec<ScanTok>, CursorTail) {
    let bytes = prefix_str.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut prev_allows_regex = true;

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
            if i == bytes.len() {
                return (tokens, CursorTail::InComment);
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
                i += 1;
            }
            if !closed {
                return (tokens, CursorTail::InComment);
            }
            continue;
        }

        let start = i;
        match b {
            b'{' => {
                i += 1;
                prev_allows_regex = true;
                tokens.push(ScanTok {
                    kind: ScanTokKind::LBrace,
                    start,
                    end: i,
                });
            }
            b'}' => {
                i += 1;
                prev_allows_regex = false;
                tokens.push(ScanTok {
                    kind: ScanTokKind::RBrace,
                    start,
                    end: i,
                });
            }
            b'[' => {
                i += 1;
                prev_allows_regex = true;
                tokens.push(ScanTok {
                    kind: ScanTokKind::LBracket,
                    start,
                    end: i,
                });
            }
            b']' => {
                i += 1;
                prev_allows_regex = false;
                tokens.push(ScanTok {
                    kind: ScanTokKind::RBracket,
                    start,
                    end: i,
                });
            }
            b'(' => {
                i += 1;
                prev_allows_regex = true;
                tokens.push(ScanTok {
                    kind: ScanTokKind::LParen,
                    start,
                    end: i,
                });
            }
            b')' => {
                i += 1;
                prev_allows_regex = false;
                tokens.push(ScanTok {
                    kind: ScanTokKind::RParen,
                    start,
                    end: i,
                });
            }
            b':' => {
                i += 1;
                prev_allows_regex = true;
                tokens.push(ScanTok {
                    kind: ScanTokKind::Colon,
                    start,
                    end: i,
                });
            }
            b',' => {
                i += 1;
                prev_allows_regex = true;
                tokens.push(ScanTok {
                    kind: ScanTokKind::Comma,
                    start,
                    end: i,
                });
            }
            b'.' => {
                i += 1;
                prev_allows_regex = false;
                tokens.push(ScanTok {
                    kind: ScanTokKind::Dot,
                    start,
                    end: i,
                });
            }
            b';' => {
                i += 1;
                prev_allows_regex = true;
                tokens.push(ScanTok {
                    kind: ScanTokKind::Semicolon,
                    start,
                    end: i,
                });
            }
            b'\'' | b'"' => {
                let quote = b as char;
                let content_start = i + 1;
                i += 1;
                let mut unquoted = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        if i + 1 < bytes.len() {
                            let c = prefix_str[i + 1..].chars().next().unwrap();
                            unquoted.push(c);
                            i += 1 + c.len_utf8();
                            continue;
                        } else {
                            i += 1;
                            break;
                        }
                    }
                    if bytes[i] == b {
                        i += 1;
                        closed = true;
                        break;
                    }
                    let c = prefix_str[i..].chars().next().unwrap();
                    unquoted.push(c);
                    i += c.len_utf8();
                }
                if !closed {
                    return (
                        tokens,
                        CursorTail::InString {
                            quote,
                            content_start,
                            content: unquoted,
                        },
                    );
                }
                prev_allows_regex = false;
                tokens.push(ScanTok {
                    kind: ScanTokKind::StringLit {
                        raw: prefix_str[start..i].to_string(),
                        unquoted,
                    },
                    start,
                    end: i,
                });
            }
            b'/' if prev_allows_regex => {
                i += 1;
                let mut in_class = false;
                let mut closed = false;
                while i < bytes.len() && bytes[i] != b'\n' {
                    if bytes[i] == b'\\' {
                        i += 1;
                        if i < bytes.len() {
                            i = next_char_boundary(prefix_str, i);
                        }
                        continue;
                    }
                    if bytes[i] == b'[' {
                        in_class = true;
                    } else if bytes[i] == b']' {
                        in_class = false;
                    } else if bytes[i] == b'/' && !in_class {
                        i += 1;
                        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                            i += 1;
                        }
                        closed = true;
                        break;
                    }
                    i = next_char_boundary(prefix_str, i);
                }
                if !closed && i >= bytes.len() {
                    return (tokens, CursorTail::InRegex);
                }
                prev_allows_regex = false;
                tokens.push(ScanTok {
                    kind: ScanTokKind::Other,
                    start,
                    end: i,
                });
            }
            b'0'..=b'9' => {
                i += 1;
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
                prev_allows_regex = false;
                tokens.push(ScanTok {
                    kind: ScanTokKind::Other,
                    start,
                    end: i,
                });
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() => {
                i += 1;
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
                prev_allows_regex = false;
                tokens.push(ScanTok {
                    kind: ScanTokKind::Other,
                    start,
                    end: i,
                });
            }
            _ => {
                let ch = prefix_str[i..].chars().next().unwrap();
                if ch.is_alphabetic() || ch == '_' || ch == '$' {
                    i += ch.len_utf8();
                    while i < bytes.len() {
                        let c2 = prefix_str[i..].chars().next().unwrap();
                        if c2.is_alphanumeric() || c2 == '_' || c2 == '$' {
                            i += c2.len_utf8();
                        } else {
                            break;
                        }
                    }
                    let ident = &prefix_str[start..i];
                    prev_allows_regex = ident == "new";
                    tokens.push(ScanTok {
                        kind: ScanTokKind::Ident(ident.to_string()),
                        start,
                        end: i,
                    });
                } else {
                    i += ch.len_utf8();
                    prev_allows_regex = matches!(b, b'=' | b'!' | b'/');
                    tokens.push(ScanTok {
                        kind: ScanTokKind::Other,
                        start,
                        end: i,
                    });
                }
            }
        }
    }

    (tokens, CursorTail::None)
}

#[derive(Debug, Clone)]
enum NestFrame {
    Paren {
        method_name: Option<String>,
        is_db_get_collection: bool,
        arg_index: usize,
    },
    Bracket {
        is_db_index: bool,
        is_agg_pipeline: bool,
    },
    Brace {
        expecting_key: bool,
        last_key_candidate: Option<String>,
        current_key: Option<String>,
        parent_key: Option<String>,
        is_agg_stage_top: bool,
        is_update_doc_top: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OperatorScope {
    QueryTop,
    QueryValue,
    AggStage,
    AggAccumulator,
    UpdateTop,
}

fn build_nesting_stack(tokens: &[ScanTok]) -> Vec<NestFrame> {
    let mut stack: Vec<NestFrame> = Vec::new();

    for (idx, tok) in tokens.iter().enumerate() {
        match &tok.kind {
            ScanTokKind::LParen => {
                let prev = idx.checked_sub(1).and_then(|j| tokens.get(j));
                let method_name = match prev.map(|t| &t.kind) {
                    Some(ScanTokKind::Ident(id)) => Some(id.clone()),
                    _ => None,
                };
                let is_db_get_collection = method_name.as_deref() == Some("getCollection")
                    && idx >= 3
                    && matches!(tokens[idx - 2].kind, ScanTokKind::Dot)
                    && matches!(&tokens[idx - 3].kind, ScanTokKind::Ident(id) if id == "db");

                stack.push(NestFrame::Paren {
                    method_name,
                    is_db_get_collection,
                    arg_index: 0,
                });
            }
            ScanTokKind::RParen => {
                if let Some(pos) = stack
                    .iter()
                    .rposition(|f| matches!(f, NestFrame::Paren { .. }))
                {
                    stack.truncate(pos);
                }
            }
            ScanTokKind::LBracket => {
                let is_db_index = idx >= 1
                    && matches!(&tokens[idx - 1].kind, ScanTokKind::Ident(id) if id == "db")
                    && stack.is_empty();
                let is_agg_pipeline = match stack.last() {
                    None => true,
                    Some(NestFrame::Paren {
                        method_name: Some(m),
                        arg_index: 0,
                        ..
                    }) if m == "aggregate" => true,
                    _ => false,
                };
                stack.push(NestFrame::Bracket {
                    is_db_index,
                    is_agg_pipeline,
                });
            }
            ScanTokKind::RBracket => {
                if let Some(pos) = stack
                    .iter()
                    .rposition(|f| matches!(f, NestFrame::Bracket { .. }))
                {
                    stack.truncate(pos);
                }
            }
            ScanTokKind::LBrace => {
                let parent_key = stack.iter().rev().find_map(|f| match f {
                    NestFrame::Brace { current_key, .. } => current_key.clone(),
                    _ => None,
                });
                let is_agg_stage_top = matches!(
                    stack.last(),
                    Some(NestFrame::Bracket {
                        is_agg_pipeline: true,
                        ..
                    })
                );
                let is_update_doc_top = matches!(
                    stack.last(),
                    Some(NestFrame::Paren {
                        method_name: Some(m),
                        arg_index: 1,
                        ..
                    }) if m == "updateOne" || m == "updateMany"
                );
                stack.push(NestFrame::Brace {
                    expecting_key: true,
                    last_key_candidate: None,
                    current_key: None,
                    parent_key,
                    is_agg_stage_top,
                    is_update_doc_top,
                });
            }
            ScanTokKind::RBrace => {
                if let Some(pos) = stack
                    .iter()
                    .rposition(|f| matches!(f, NestFrame::Brace { .. }))
                {
                    stack.truncate(pos);
                }
            }
            ScanTokKind::Colon => {
                if let Some(NestFrame::Brace {
                    expecting_key,
                    last_key_candidate,
                    current_key,
                    ..
                }) = stack.last_mut()
                {
                    *expecting_key = false;
                    *current_key = last_key_candidate.take();
                }
            }
            ScanTokKind::Comma => match stack.last_mut() {
                Some(NestFrame::Brace {
                    expecting_key,
                    last_key_candidate,
                    current_key,
                    ..
                }) => {
                    *expecting_key = true;
                    *last_key_candidate = None;
                    *current_key = None;
                }
                Some(NestFrame::Paren { arg_index, .. }) => {
                    *arg_index += 1;
                }
                _ => {}
            },
            ScanTokKind::Ident(id) => {
                if let Some(NestFrame::Brace {
                    expecting_key: true,
                    last_key_candidate,
                    ..
                }) = stack.last_mut()
                {
                    *last_key_candidate = Some(id.clone());
                }
            }
            ScanTokKind::StringLit { unquoted, .. } => {
                if let Some(NestFrame::Brace {
                    expecting_key: true,
                    last_key_candidate,
                    ..
                }) = stack.last_mut()
                {
                    *last_key_candidate = Some(unquoted.clone());
                }
            }
            _ => {}
        }
    }

    stack
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TopLevelChainContext {
    DbMember,
    CollectionPrimaryMethod,
    ChainedMethod { root_method: Option<String> },
}

fn detect_top_level_dot_context(tokens: &[ScanTok]) -> Option<TopLevelChainContext> {
    if !matches!(tokens.last().map(|t| &t.kind), Some(ScanTokKind::Dot)) {
        return None;
    }
    let before_dot = &tokens[..tokens.len() - 1];
    if before_dot.is_empty() {
        return None;
    }

    if before_dot.len() == 1
        && matches!(&before_dot[0].kind, ScanTokKind::Ident(id) if id == "db")
    {
        return Some(TopLevelChainContext::DbMember);
    }

    if !matches!(&before_dot[0].kind, ScanTokKind::Ident(id) if id == "db") {
        return None;
    }

    let mut i = 1usize;
    if i >= before_dot.len() {
        return None;
    }
    match &before_dot[i].kind {
        ScanTokKind::LBracket => {
            i = skip_balanced(before_dot, i, ScanTokKind::LBracket, ScanTokKind::RBracket)?;
        }
        ScanTokKind::Dot => {
            i += 1;
            let Some(ScanTok {
                kind: ScanTokKind::Ident(member),
                ..
            }) = before_dot.get(i)
            else {
                return None;
            };
            i += 1;
            if member == "getCollection" {
                if matches!(before_dot.get(i).map(|t| &t.kind), Some(ScanTokKind::LParen)) {
                    i = skip_balanced(before_dot, i, ScanTokKind::LParen, ScanTokKind::RParen)?;
                } else {
                    return None;
                }
            } else if matches!(
                member.as_str(),
                "createCollection" | "createUser" | "getUsers" | "dropUser"
            ) && matches!(before_dot.get(i).map(|t| &t.kind), Some(ScanTokKind::LParen))
            {
                return None;
            }
        }
        _ => return None,
    }

    if i == before_dot.len() {
        return Some(TopLevelChainContext::CollectionPrimaryMethod);
    }

    let mut root_method: Option<String> = None;
    while i < before_dot.len() {
        if !matches!(before_dot[i].kind, ScanTokKind::Dot) {
            return None;
        }
        i += 1;
        let Some(ScanTok {
            kind: ScanTokKind::Ident(m),
            ..
        }) = before_dot.get(i)
        else {
            return None;
        };
        if root_method.is_none() {
            root_method = Some(m.clone());
        }
        i += 1;
        if !matches!(before_dot.get(i).map(|t| &t.kind), Some(ScanTokKind::LParen)) {
            return None;
        }
        i = skip_balanced(before_dot, i, ScanTokKind::LParen, ScanTokKind::RParen)?;
    }

    Some(TopLevelChainContext::ChainedMethod { root_method })
}

fn skip_balanced(
    tokens: &[ScanTok],
    open_idx: usize,
    open_kind: ScanTokKind,
    close_kind: ScanTokKind,
) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open_idx;
    while i < tokens.len() {
        if tokens[i].kind == open_kind {
            depth += 1;
        } else if tokens[i].kind == close_kind {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}


pub fn fuzzy_match(candidate: &str, query: &str) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() {
        return Some((0, Vec::new()));
    }

    let cand_chars: Vec<char> = candidate.chars().collect();
    let cand_lower: Vec<char> = cand_chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let query_lower: Vec<char> = query.chars().map(|c| c.to_ascii_lowercase()).collect();

    if query_lower.len() > cand_lower.len() {
        return None;
    }

    let len_diff = (cand_lower.len() - query_lower.len()) as i32;

    if cand_lower == query_lower {
        return Some((1000, (0..cand_lower.len()).collect()));
    }

    if cand_lower.starts_with(&query_lower) {
        return Some((850 - len_diff.min(120), (0..query_lower.len()).collect()));
    }

    let mut segment_starts = Vec::new();
    for (i, &c) in cand_chars.iter().enumerate() {
        let is_sep_boundary = i > 0 && matches!(cand_chars[i - 1], '.' | '_' | '$' | '-');
        let is_camel_boundary =
            i > 0 && c.is_ascii_uppercase() && !cand_chars[i - 1].is_ascii_uppercase();
        if is_sep_boundary || is_camel_boundary {
            segment_starts.push(i);
        }
    }
    for &start in &segment_starts {
        if start + query_lower.len() <= cand_lower.len()
            && cand_lower[start..start + query_lower.len()] == query_lower[..]
        {
            let indices = (start..start + query_lower.len()).collect();
            let is_leaf = !cand_chars[start..].contains(&'.');
            let bonus = if is_leaf { 40 } else { 0 };
            return Some((700 + bonus - (start as i32 * 2).min(80) - len_diff.min(80), indices));
        }
    }

    if let Some(pos) = cand_lower
        .windows(query_lower.len())
        .position(|w| w == query_lower.as_slice())
    {
        let indices = (pos..pos + query_lower.len()).collect();
        return Some((540 - (pos as i32 * 3).min(120) - len_diff.min(80), indices));
    }

    let mut indices = Vec::with_capacity(query_lower.len());
    let mut qi = 0;
    let mut score = 320_i32;
    let mut last_match: Option<usize> = None;

    for (ci, &c) in cand_lower.iter().enumerate() {
        if qi < query_lower.len() && c == query_lower[qi] {
            if ci == 0 || segment_starts.contains(&ci) {
                score += 24;
            }
            if let Some(prev) = last_match {
                if ci == prev + 1 {
                    score += 18;
                } else {
                    score -= ((ci - prev - 1) as i32 * 3).min(30);
                }
            }
            indices.push(ci);
            last_match = Some(ci);
            qi += 1;
        }
    }

    if qi == query_lower.len() {
        Some((score - len_diff.min(80), indices))
    } else {
        None
    }
}


fn detect_preferred_quote(script: &str) -> char {
    if let Some(brace_pos) = script.find('{') {
        let after = &script[brace_pos..];
        let dbl = after.matches('"').count();
        let sgl = after.matches('\'').count();
        if dbl > sgl {
            return '"';
        }
    }
    '\''
}

fn escape_for_quote(s: &str, quote: char) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\\' || c == quote {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn has_colon_immediately_after(script: &str, byte_pos: usize) -> bool {
    script
        .get(byte_pos..)
        .is_some_and(|rest| rest.trim_start().starts_with(':'))
}

fn scan_quoted_string_replace_end(script: &str, cursor_byte: usize, quote: char) -> usize {
    let bytes = script.as_bytes();
    let q_byte = quote as u8;
    let mut i = cursor_byte.min(script.len());
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' || b == b'\r' {
            return cursor_byte;
        }
        if b == b'\\' {
            i += 1;
            if i < bytes.len() {
                i = next_char_boundary(script, i);
            }
            continue;
        }
        if b == q_byte {
            return i + 1;
        }
        i = next_char_boundary(script, i);
    }
    cursor_byte
}

fn scan_unquoted_replace_end(
    script: &str,
    cursor_byte: usize,
    include_dots_and_hyphens: bool,
) -> usize {
    let mut i = cursor_byte.min(script.len());
    while i < script.len() {
        let Some(ch) = script[i..].chars().next() else {
            break;
        };
        let is_part = ch.is_alphanumeric()
            || ch == '_'
            || ch == '$'
            || (include_dots_and_hyphens && matches!(ch, '.' | '-'));
        if !is_part {
            break;
        }
        i += ch.len_utf8();
    }
    i
}

fn format_key_completion(
    label: &str,
    script: &str,
    cursor_byte: usize,
    in_quote: Option<char>,
    preferred_quote: char,
) -> (usize, String, usize) {
    if let Some(q) = in_quote {
        let replace_end = scan_quoted_string_replace_end(script, cursor_byte, q);
        let escaped = escape_for_quote(label, q);
        let colon = if has_colon_immediately_after(script, replace_end) {
            ""
        } else {
            ": "
        };
        let insert_text = format!("{escaped}{q}{colon}");
        let cursor_offset = insert_text.len();
        (replace_end, insert_text, cursor_offset)
    } else {
        let replace_end = scan_unquoted_replace_end(script, cursor_byte, true);
        let key_text = if is_valid_unquoted_js_ident(label) {
            label.to_string()
        } else {
            let escaped = escape_for_quote(label, preferred_quote);
            format!("{preferred_quote}{escaped}{preferred_quote}")
        };
        let colon = if has_colon_immediately_after(script, replace_end) {
            ""
        } else {
            ": "
        };
        let insert_text = format!("{key_text}{colon}");
        let cursor_offset = insert_text.len();
        (replace_end, insert_text, cursor_offset)
    }
}

fn is_field_body_operator(key: &str) -> bool {
    matches!(
        key,
        "$match"
            | "$set"
            | "$unset"
            | "$inc"
            | "$push"
            | "$pull"
            | "$addToSet"
            | "$project"
            | "$sort"
            | "$addFields"
            | "$setOnInsert"
            | "$min"
            | "$max"
            | "$mul"
            | "$rename"
            | "$and"
            | "$or"
            | "$nor"
            | "$elemMatch"
            | "$currentDate"
            | "$pop"
            | "$pullAll"
            | "$bit"
    )
}

fn operator_candidates(scope: OperatorScope) -> &'static [(&'static str, &'static str)] {
    match scope {
        OperatorScope::AggStage => &[
            ("$match", "Stage · Filter"),
            ("$group", "Stage · Group"),
            ("$project", "Stage · Project"),
            ("$sort", "Stage · Sort"),
            ("$limit", "Stage · Limit"),
            ("$skip", "Stage · Skip"),
            ("$unwind", "Stage · Unwind"),
            ("$lookup", "Stage · Join"),
            ("$addFields", "Stage · Fields"),
            ("$set", "Stage · Set"),
            ("$unset", "Stage · Unset"),
            ("$count", "Stage · Count"),
            ("$facet", "Stage · Facet"),
            ("$replaceRoot", "Stage · Root"),
            ("$sample", "Stage · Sample"),
            ("$sortByCount", "Stage · Count"),
            ("$bucket", "Stage · Bucket"),
            ("$out", "Stage · Output"),
            ("$merge", "Stage · Merge"),
        ],
        OperatorScope::UpdateTop => &[
            ("$set", "Update · Set"),
            ("$unset", "Update · Remove"),
            ("$inc", "Update · Increment"),
            ("$push", "Update · Array"),
            ("$pull", "Update · Array"),
            ("$addToSet", "Update · Unique"),
            ("$pop", "Update · Array"),
            ("$rename", "Update · Rename"),
            ("$setOnInsert", "Update · Upsert"),
            ("$min", "Update · Min"),
            ("$max", "Update · Max"),
            ("$mul", "Update · Multiply"),
            ("$currentDate", "Update · Date"),
        ],
        OperatorScope::AggAccumulator => &[
            ("$sum", "Accumulator"),
            ("$avg", "Accumulator"),
            ("$min", "Accumulator"),
            ("$max", "Accumulator"),
            ("$first", "Accumulator"),
            ("$last", "Accumulator"),
            ("$push", "Accumulator"),
            ("$addToSet", "Accumulator"),
            ("$count", "Accumulator"),
        ],
        OperatorScope::QueryTop => &[
            ("$and", "Logical"),
            ("$or", "Logical"),
            ("$nor", "Logical"),
            ("$not", "Logical"),
            ("$expr", "Evaluation"),
            ("$text", "Text Search"),
            ("$jsonSchema", "Evaluation"),
            ("$comment", "Meta"),
        ],
        OperatorScope::QueryValue => &[
            ("$eq", "Comparison"),
            ("$ne", "Comparison"),
            ("$gt", "Comparison"),
            ("$gte", "Comparison"),
            ("$lt", "Comparison"),
            ("$lte", "Comparison"),
            ("$in", "Comparison"),
            ("$nin", "Comparison"),
            ("$exists", "Element"),
            ("$type", "Element"),
            ("$regex", "Evaluation"),
            ("$options", "Regex"),
            ("$not", "Logical"),
            ("$all", "Array"),
            ("$elemMatch", "Array"),
            ("$size", "Array"),
            ("$mod", "Evaluation"),
        ],
    }
}

fn primary_method_candidates() -> &'static [(&'static str, &'static str, &'static str, usize)] {
    &[
        ("find", "Query documents", "find({})", 6),
        ("findOne", "Query single doc", "findOne({})", 9),
        ("aggregate", "Aggregation pipeline", "aggregate([\n  { $match: {} }\n])", 25),
        ("countDocuments", "Count matching docs", "countDocuments({})", 16),
        ("estimatedDocumentCount", "Fast total count", "estimatedDocumentCount()", 24),
        ("distinct", "Distinct field values", "distinct('')", 10),
        ("insertOne", "Insert single doc", "insertOne({})", 11),
        ("insertMany", "Insert multiple docs", "insertMany([{}])", 13),
        ("updateOne", "Update first match", "updateOne({}, { $set: {} })", 11),
        ("updateMany", "Update all matches", "updateMany({}, { $set: {} })", 12),
        ("replaceOne", "Replace single doc", "replaceOne({}, {})", 12),
        ("deleteOne", "Delete first match", "deleteOne({})", 11),
        ("deleteMany", "Delete all matches", "deleteMany({})", 12),
    ]
}

fn chained_method_candidates(
    root_method: Option<&str>,
) -> &'static [(&'static str, &'static str, &'static str, usize)] {
    match root_method {
        Some("aggregate") => &[
            ("allowDiskUse", "Enable disk sort", "allowDiskUse(true)", 18),
            ("toArray", "Materialize cursor", "toArray()", 9),
        ],
        Some("find") => &[
            ("sort", "Sort results", "sort({})", 6),
            ("limit", "Limit count", "limit()", 6),
            ("skip", "Skip count", "skip()", 5),
            ("projection", "Select fields", "projection({})", 12),
            ("count", "Return match count", "count()", 7),
            ("pretty", "Pretty format", "pretty()", 8),
        ],
        _ => &[],
    }
}

fn value_candidates() -> &'static [(&'static str, &'static str, &'static str, usize)] {
    &[
        ("ObjectId", "BSON ObjectId", "ObjectId(\"\")", 10),
        ("ISODate", "BSON Date", "ISODate(\"\")", 9),
        ("Date", "BSON Date", "Date(\"\")", 6),
        ("NumberLong", "BSON Int64", "NumberLong()", 11),
        ("NumberInt", "BSON Int32", "NumberInt()", 10),
        ("NumberDecimal", "BSON Decimal128", "NumberDecimal(\"\")", 15),
        ("RegExp", "BSON Regex", "RegExp(\"\", \"\")", 8),
        ("true", "Boolean", "true", 4),
        ("false", "Boolean", "false", 5),
        ("null", "Null", "null", 4),
    ]
}

pub fn compute_completions(
    script: &str,
    cursor_byte: usize,
    default_collection: &str,
    collections: &[String],
    schema: Option<&CollectionSchema>,
    manual_trigger: bool,
) -> Option<CompletionResult> {
    let cursor_byte = cursor_byte.min(script.len());
    if !script.is_char_boundary(cursor_byte) {
        return None;
    }

    let prefix_str = &script[..cursor_byte];
    let (mut tokens, tail) = scan_prefix(prefix_str);

    if matches!(tail, CursorTail::InComment | CursorTail::InRegex) {
        return None;
    }

    let preferred_quote = detect_preferred_quote(script);
    let detected_coll = extract_collection_target(script, default_collection);
    let source_coll_name = detected_coll.as_ref().map(|d| d.name.clone());

    if let CursorTail::InString {
        quote,
        content_start,
        content,
    } = tail
    {
        let stack = build_nesting_stack(&tokens);
        let replace_end_in_str = scan_quoted_string_replace_end(script, cursor_byte, quote);

        let in_collection_string = matches!(
            stack.last(),
            Some(NestFrame::Paren {
                is_db_get_collection: true,
                arg_index: 0,
                ..
            }) | Some(NestFrame::Bracket {
                is_db_index: true,
                ..
            })
        );
        if in_collection_string {
            let mut scored: Vec<(i32, CompletionItem)> = Vec::new();
            for coll in collections {
                if let Some((score, match_indices)) = fuzzy_match(coll, &content) {
                    let escaped = escape_for_quote(coll, quote);
                    let insert_text = format!("{escaped}{quote}");
                    let cursor_offset = insert_text.len();
                    scored.push((
                        score,
                        CompletionItem {
                            label: coll.clone(),
                            detail: "Collection".to_string(),
                            bson_type: None,
                            kind: CompletionKind::Collection,
                            insert_text,
                            cursor_offset,
                            match_indices,
                        },
                    ));
                }
            }
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
            if scored.is_empty() {
                return None;
            }
            return Some(CompletionResult {
                replace_start: content_start,
                replace_end: replace_end_in_str,
                prefix: content,
                items: scored.into_iter().map(|(_, it)| it).collect(),
                auto_trigger: true,
                source_collection: None,
            });
        }

        let in_distinct_field = matches!(
            stack.last(),
            Some(NestFrame::Paren {
                method_name: Some(m),
                arg_index: 0,
                ..
            }) if m == "distinct"
        );
        if in_distinct_field {
            let schema = schema?;
            let items = match_schema_fields(schema, &content, |field_path| {
                let escaped = escape_for_quote(field_path, quote);
                let insert_text = format!("{escaped}{quote}");
                let offset = insert_text.len();
                (insert_text, offset)
            });
            if items.is_empty() {
                return None;
            }
            return Some(CompletionResult {
                replace_start: content_start,
                replace_end: replace_end_in_str,
                prefix: content,
                items,
                auto_trigger: true,
                source_collection: source_coll_name,
            });
        }

        if let Some(NestFrame::Brace {
            expecting_key: true,
            parent_key,
            is_agg_stage_top,
            is_update_doc_top,
            ..
        }) = stack.last()
        {
            return complete_object_key(
                script,
                cursor_byte,
                content_start,
                &content,
                Some(quote),
                preferred_quote,
                parent_key.as_deref(),
                *is_agg_stage_top,
                *is_update_doc_top,
                &stack,
                schema,
                source_coll_name,
                true,
            );
        }

        let in_agg_or_expr = stack.iter().any(|f| {
            matches!(
                f,
                NestFrame::Bracket {
                    is_agg_pipeline: true,
                    ..
                }
            ) || matches!(
                f,
                NestFrame::Brace {
                    current_key: Some(k),
                    ..
                } if k == "$expr"
            )
        });
        if in_agg_or_expr && content.starts_with('$') {
            let schema = schema?;
            let field_prefix = &content[1..];
            let mut scored: Vec<(i32, usize, usize, CompletionItem)> = Vec::new();
            for field in schema.fields() {
                if let Some((score, raw_indices)) = fuzzy_match(&field.path, field_prefix) {
                    let label = format!("${}", field.path);
                    let mut match_indices = vec![0];
                    match_indices.extend(raw_indices.into_iter().map(|idx| idx + 1));
                    let escaped = escape_for_quote(&label, quote);
                    let insert_text = format!("{escaped}{quote}");
                    let cursor_offset = insert_text.len();
                    let kind = if field.depth > 0 {
                        CompletionKind::NestedField
                    } else {
                        CompletionKind::Field
                    };
                    scored.push((
                        score,
                        field.depth,
                        field.frequency,
                        CompletionItem {
                            label,
                            detail: field.type_summary.clone(),
                            bson_type: Some(field.primary_type),
                            kind,
                            insert_text,
                            cursor_offset,
                            match_indices,
                        },
                    ));
                }
            }
            sort_field_matches(&mut scored);
            if scored.is_empty() {
                return None;
            }
            return Some(CompletionResult {
                replace_start: content_start,
                replace_end: replace_end_in_str,
                prefix: content,
                items: scored.into_iter().map(|(_, _, _, it)| it).collect(),
                auto_trigger: true,
                source_collection: source_coll_name,
            });
        }

        return None;
    }

    let stack_full = build_nesting_stack(&tokens);
    let in_brace_key = matches!(
        stack_full.last(),
        Some(NestFrame::Brace {
            expecting_key: true,
            ..
        })
    );

    if in_brace_key {
        let mut tail_start = cursor_byte;
        let mut prefix_str_acc = String::new();
        let mut pop_count = 0usize;

        let mut expect_ident_or_dot = true;
        let mut cursor_boundary = cursor_byte;
        while pop_count < tokens.len() && expect_ident_or_dot {
            let t = &tokens[tokens.len() - 1 - pop_count];
            if t.end != cursor_boundary {
                break;
            }
            let is_key_part = match &t.kind {
                ScanTokKind::Ident(_) | ScanTokKind::Dot => true,
                ScanTokKind::Other => {
                    let raw = &script[t.start..t.end];
                    raw == "-" || raw.bytes().all(|b| b.is_ascii_digit() || b == b'-')
                }
                _ => false,
            };
            if is_key_part {
                tail_start = t.start;
                cursor_boundary = t.start;
                pop_count += 1;
            } else {
                expect_ident_or_dot = false;
            }
        }
        if pop_count > 0 {
            prefix_str_acc.push_str(&script[tail_start..cursor_byte]);
            tokens.truncate(tokens.len() - pop_count);
        }

        let stack = build_nesting_stack(&tokens);
        if let Some(NestFrame::Brace {
            expecting_key: true,
            parent_key,
            is_agg_stage_top,
            is_update_doc_top,
            ..
        }) = stack.last()
        {
            let auto_trigger = !prefix_str_acc.is_empty();
            if !auto_trigger && !manual_trigger {
                return None;
            }
            return complete_object_key(
                script,
                cursor_byte,
                tail_start,
                &prefix_str_acc,
                None,
                preferred_quote,
                parent_key.as_deref(),
                *is_agg_stage_top,
                *is_update_doc_top,
                &stack,
                schema,
                source_coll_name,
                auto_trigger,
            );
        }
    }

    let (tail_start, prefix) = match tokens.last() {
        Some(t) if t.end == cursor_byte => match &t.kind {
            ScanTokKind::Ident(id) => {
                let s = t.start;
                let p = id.clone();
                tokens.pop();
                (s, p)
            }
            _ => (cursor_byte, String::new()),
        },
        _ => (cursor_byte, String::new()),
    };

    let stack = build_nesting_stack(&tokens);

    let word_replace_end = scan_unquoted_replace_end(script, cursor_byte, false);
    if stack.is_empty() {
        if let Some(chain_ctx) = detect_top_level_dot_context(&tokens) {
            let has_paren_after = script
                .get(word_replace_end..)
                .is_some_and(|r| r.trim_start().starts_with('('));

            match chain_ctx {
                TopLevelChainContext::DbMember => {
                    let mut scored: Vec<(i32, CompletionItem)> = Vec::new();
                    if let Some((score, match_indices)) = fuzzy_match("getCollection", &prefix) {
                        let (insert_text, cursor_offset) = if has_paren_after {
                            ("getCollection".to_string(), 13)
                        } else {
                            ("getCollection('')".to_string(), 15)
                        };
                        scored.push((
                            score + 30,
                            CompletionItem {
                                label: "getCollection".to_string(),
                                detail: "Method".to_string(),
                                bson_type: None,
                                kind: CompletionKind::Method,
                                insert_text,
                                cursor_offset,
                                match_indices,
                            },
                        ));
                    }
                    if let Some((score, match_indices)) = fuzzy_match("createCollection", &prefix) {
                        let (insert_text, cursor_offset) = if has_paren_after {
                            ("createCollection".to_string(), 16)
                        } else {
                            ("createCollection('')".to_string(), 18)
                        };
                        scored.push((
                            score + 28,
                            CompletionItem {
                                label: "createCollection".to_string(),
                                detail: "Method".to_string(),
                                bson_type: None,
                                kind: CompletionKind::Method,
                                insert_text,
                                cursor_offset,
                                match_indices,
                            },
                        ));
                    }
                    if let Some((score, match_indices)) = fuzzy_match("createUser", &prefix) {
                        let (insert_text, cursor_offset) = if has_paren_after {
                            ("createUser".to_string(), 10)
                        } else {
                            let tpl = "createUser({\n  user: '',\n  pwd: '',\n  roles: [{ role: 'readWrite', db: '' }]\n})";
                            let cur = "createUser({\n  user: '".len();
                            (tpl.to_string(), cur)
                        };
                        scored.push((
                            score + 26,
                            CompletionItem {
                                label: "createUser".to_string(),
                                detail: "Method".to_string(),
                                bson_type: None,
                                kind: CompletionKind::Method,
                                insert_text,
                                cursor_offset,
                                match_indices,
                            },
                        ));
                    }
                    if let Some((score, match_indices)) = fuzzy_match("getUsers", &prefix) {
                        let (insert_text, cursor_offset) = if has_paren_after {
                            ("getUsers".to_string(), 8)
                        } else {
                            ("getUsers()".to_string(), 10)
                        };
                        scored.push((
                            score + 26,
                            CompletionItem {
                                label: "getUsers".to_string(),
                                detail: "Method".to_string(),
                                bson_type: None,
                                kind: CompletionKind::Method,
                                insert_text,
                                cursor_offset,
                                match_indices,
                            },
                        ));
                    }
                    if let Some((score, match_indices)) = fuzzy_match("dropUser", &prefix) {
                        let (insert_text, cursor_offset) = if has_paren_after {
                            ("dropUser".to_string(), 8)
                        } else {
                            ("dropUser('')".to_string(), 10)
                        };
                        scored.push((
                            score + 26,
                            CompletionItem {
                                label: "dropUser".to_string(),
                                detail: "Method".to_string(),
                                bson_type: None,
                                kind: CompletionKind::Method,
                                insert_text,
                                cursor_offset,
                                match_indices,
                            },
                        ));
                    }
                    for coll in collections {
                        if let Some((score, match_indices)) = fuzzy_match(coll, &prefix) {
                            let (insert_text, cursor_offset) = if is_valid_unquoted_js_ident(coll) {
                                (coll.clone(), coll.len())
                            } else {
                                let esc = escape_for_quote(coll, '\'');
                                let s = format!("getCollection('{esc}')");
                                let len = s.len();
                                (s, len)
                            };
                            scored.push((
                                score,
                                CompletionItem {
                                    label: coll.clone(),
                                    detail: "Collection".to_string(),
                                    bson_type: None,
                                    kind: CompletionKind::Collection,
                                    insert_text,
                                    cursor_offset,
                                    match_indices,
                                },
                            ));
                        }
                    }
                    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
                    if scored.is_empty() {
                        return None;
                    }
                    return Some(CompletionResult {
                        replace_start: tail_start,
                        replace_end: word_replace_end,
                        prefix,
                        items: scored.into_iter().map(|(_, it)| it).collect(),
                        auto_trigger: true,
                        source_collection: None,
                    });
                }
                TopLevelChainContext::CollectionPrimaryMethod => {
                    return build_method_completions(
                        primary_method_candidates(),
                        &prefix,
                        tail_start,
                        word_replace_end,
                        has_paren_after,
                    );
                }
                TopLevelChainContext::ChainedMethod { root_method } => {
                    return build_method_completions(
                        chained_method_candidates(root_method.as_deref()),
                        &prefix,
                        tail_start,
                        word_replace_end,
                        has_paren_after,
                    );
                }
            }
        }
    }

    let in_value_slot = matches!(
        stack.last(),
        Some(NestFrame::Brace {
            expecting_key: false,
            ..
        }) | Some(NestFrame::Bracket {
            is_db_index: false,
            is_agg_pipeline: false,
        })
    );
    let prev_allows_value = match tokens.last().map(|t| &t.kind) {
        Some(ScanTokKind::Colon | ScanTokKind::LBracket | ScanTokKind::Comma) => true,
        Some(ScanTokKind::Ident(id)) => id == "new",
        _ => false,
    };
    if in_value_slot && prev_allows_value {
        if prefix.is_empty() && !manual_trigger {
            return None;
        }
        let has_paren_after = script
            .get(word_replace_end..)
            .is_some_and(|r| r.trim_start().starts_with('('));
        let mut scored: Vec<(i32, CompletionItem)> = Vec::new();
        for &(name, detail, snippet, offset) in value_candidates() {
            if let Some((score, match_indices)) = fuzzy_match(name, &prefix) {
                let (insert_text, cursor_offset) = if has_paren_after && snippet.contains('(') {
                    (name.to_string(), name.len())
                } else {
                    (snippet.to_string(), offset)
                };
                scored.push((
                    score,
                    CompletionItem {
                        label: name.to_string(),
                        detail: detail.to_string(),
                        bson_type: None,
                        kind: CompletionKind::Value,
                        insert_text,
                        cursor_offset,
                        match_indices,
                    },
                ));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
        if scored.is_empty() {
            return None;
        }
        let auto_trigger = !prefix_is_empty_or_literal_done(&scored, &script[tail_start..cursor_byte]);
        return Some(CompletionResult {
            replace_start: tail_start,
            replace_end: word_replace_end,
            prefix,
            items: scored.into_iter().map(|(_, it)| it).collect(),
            auto_trigger,
            source_collection: None,
        });
    }

    None
}

fn prefix_is_empty_or_literal_done(scored: &[(i32, CompletionItem)], typed: &str) -> bool {
    if typed.is_empty() {
        return true;
    }
    matches!(typed, "true" | "false" | "null")
        && scored.len() == 1
        && scored[0].1.label == typed
}

fn build_method_completions(
    candidates: &[(&'static str, &'static str, &'static str, usize)],
    prefix: &str,
    replace_start: usize,
    cursor_byte: usize,
    has_paren_after: bool,
) -> Option<CompletionResult> {
    let mut scored: Vec<(i32, usize, CompletionItem)> = Vec::new();
    for (order, &(name, detail, snippet, offset)) in candidates.iter().enumerate() {
        if let Some((score, match_indices)) = fuzzy_match(name, prefix) {
            let (insert_text, cursor_offset) = if has_paren_after {
                (name.to_string(), name.len())
            } else {
                (snippet.to_string(), offset)
            };
            scored.push((
                score,
                order,
                CompletionItem {
                    label: name.to_string(),
                    detail: detail.to_string(),
                    bson_type: None,
                    kind: CompletionKind::Method,
                    insert_text,
                    cursor_offset,
                    match_indices,
                },
            ));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    if scored.is_empty() {
        return None;
    }
    Some(CompletionResult {
        replace_start,
        replace_end: cursor_byte,
        prefix: prefix.to_string(),
        items: scored.into_iter().map(|(_, _, it)| it).collect(),
        auto_trigger: true,
        source_collection: None,
    })
}

fn resolve_nested_field_path(stack: &[NestFrame]) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for frame in stack {
        if let NestFrame::Brace {
            current_key: Some(k),
            ..
        } = frame
        {
            if k == "$elemMatch" {
                continue;
            }
            if is_field_body_operator(k) || k.starts_with('$') {
                parts.clear();
            } else {
                parts.push(k.as_str());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("."))
    }
}

#[allow(clippy::too_many_arguments)]
fn complete_object_key(
    script: &str,
    cursor_byte: usize,
    replace_start: usize,
    prefix: &str,
    in_quote: Option<char>,
    preferred_quote: char,
    parent_key: Option<&str>,
    is_agg_stage_top: bool,
    is_update_doc_top: bool,
    stack: &[NestFrame],
    schema: Option<&CollectionSchema>,
    source_collection: Option<String>,
    auto_trigger: bool,
) -> Option<CompletionResult> {
    let in_group = stack.iter().rev().any(|f| {
        matches!(
            f,
            NestFrame::Brace {
                current_key: Some(k),
                ..
            } if k == "$group"
        )
    });
    let nested_field_path = resolve_nested_field_path(stack);

    let op_scope = if is_agg_stage_top {
        OperatorScope::AggStage
    } else if is_update_doc_top {
        OperatorScope::UpdateTop
    } else if in_group && parent_key.is_some() && parent_key != Some("$group") {
        OperatorScope::AggAccumulator
    } else if parent_key == Some("$group") {
        return None;
    } else if let Some(pk) = parent_key {
        if is_field_body_operator(pk) {
            OperatorScope::QueryTop
        } else {
            OperatorScope::QueryValue
        }
    } else {
        OperatorScope::QueryTop
    };

    if prefix.starts_with('$') || is_agg_stage_top || is_update_doc_top {
        let mut items = Vec::new();
        let mut scored: Vec<(i32, usize, CompletionItem)> = Vec::new();
        let mut replace_end = cursor_byte;

        for (order, &(op, detail)) in operator_candidates(op_scope).iter().enumerate() {
            if let Some((score, match_indices)) = fuzzy_match(op, prefix) {
                let (rend, insert_text, cursor_offset) =
                    format_key_completion(op, script, cursor_byte, in_quote, preferred_quote);
                replace_end = rend;
                scored.push((
                    score,
                    order,
                    CompletionItem {
                        label: op.to_string(),
                        detail: detail.to_string(),
                        bson_type: None,
                        kind: CompletionKind::Operator,
                        insert_text,
                        cursor_offset,
                        match_indices,
                    },
                ));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        items.extend(scored.into_iter().map(|(_, _, it)| it));
        if items.is_empty() {
            return None;
        }
        return Some(CompletionResult {
            replace_start,
            replace_end,
            prefix: prefix.to_string(),
            items,
            auto_trigger: auto_trigger || prefix.starts_with('$'),
            source_collection: None,
        });
    }

    if let Some(ref full_parent) = nested_field_path {
        let mut replace_end = cursor_byte;
        let mut scored_fields: Vec<(i32, usize, usize, CompletionItem)> = Vec::new();

        if let Some(schema) = schema {
            let sub_prefix = format!("{full_parent}.");
            for field in schema.fields() {
                if let Some(rel) = field.path.strip_prefix(&sub_prefix) {
                    if !rel.contains('.') {
                        if let Some((score, match_indices)) = fuzzy_match(rel, prefix) {
                            let (rend, insert_text, cursor_offset) = format_key_completion(
                                rel,
                                script,
                                cursor_byte,
                                in_quote,
                                preferred_quote,
                            );
                            replace_end = rend;
                            scored_fields.push((
                                score + 40,
                                0,
                                field.frequency,
                                CompletionItem {
                                    label: rel.to_string(),
                                    detail: field.type_summary.clone(),
                                    bson_type: Some(field.primary_type),
                                    kind: CompletionKind::Field,
                                    insert_text,
                                    cursor_offset,
                                    match_indices,
                                },
                            ));
                        }
                    }
                }
            }
        }
        sort_field_matches(&mut scored_fields);
        let mut items: Vec<CompletionItem> = scored_fields
            .into_iter()
            .map(|(_, _, _, it)| it)
            .collect();

        if parent_key != Some("$elemMatch") {
            let mut scored_ops: Vec<(i32, usize, CompletionItem)> = Vec::new();
            for (order, &(op, detail)) in operator_candidates(op_scope).iter().enumerate() {
                if let Some((score, match_indices)) = fuzzy_match(op, prefix) {
                    let (rend, insert_text, cursor_offset) =
                        format_key_completion(op, script, cursor_byte, in_quote, preferred_quote);
                    replace_end = rend;
                    scored_ops.push((
                        score,
                        order,
                        CompletionItem {
                            label: op.to_string(),
                            detail: detail.to_string(),
                            bson_type: None,
                            kind: CompletionKind::Operator,
                            insert_text,
                            cursor_offset,
                            match_indices,
                        },
                    ));
                }
            }
            scored_ops.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            items.extend(scored_ops.into_iter().map(|(_, _, it)| it));
        }

        if items.is_empty() {
            return None;
        }
        return Some(CompletionResult {
            replace_start,
            replace_end,
            prefix: prefix.to_string(),
            items,
            auto_trigger,
            source_collection,
        });
    }

    let schema = schema?;
    let mut replace_end = cursor_byte;
    let mut scored: Vec<(i32, usize, usize, CompletionItem)> = Vec::new();

    for field in schema.fields() {
        if let Some((score, match_indices)) = fuzzy_match(&field.path, prefix) {
            let (rend, insert_text, cursor_offset) =
                format_key_completion(&field.path, script, cursor_byte, in_quote, preferred_quote);
            replace_end = rend;
            let kind = if field.depth > 0 {
                CompletionKind::NestedField
            } else {
                CompletionKind::Field
            };
            scored.push((
                score,
                field.depth,
                field.frequency,
                CompletionItem {
                    label: field.path.clone(),
                    detail: field.type_summary.clone(),
                    bson_type: Some(field.primary_type),
                    kind,
                    insert_text,
                    cursor_offset,
                    match_indices,
                },
            ));
        }
    }

    sort_field_matches(&mut scored);
    if scored.is_empty() {
        return None;
    }

    Some(CompletionResult {
        replace_start,
        replace_end,
        prefix: prefix.to_string(),
        items: scored.into_iter().map(|(_, _, _, it)| it).collect(),
        auto_trigger,
        source_collection,
    })
}

fn match_schema_fields<F>(
    schema: &CollectionSchema,
    prefix: &str,
    mut make_insert: F,
) -> Vec<CompletionItem>
where
    F: FnMut(&str) -> (String, usize),
{
    let mut scored: Vec<(i32, usize, usize, CompletionItem)> = Vec::new();
    for field in schema.fields() {
        if let Some((score, match_indices)) = fuzzy_match(&field.path, prefix) {
            let (insert_text, cursor_offset) = make_insert(&field.path);
            let kind = if field.depth > 0 {
                CompletionKind::NestedField
            } else {
                CompletionKind::Field
            };
            scored.push((
                score,
                field.depth,
                field.frequency,
                CompletionItem {
                    label: field.path.clone(),
                    detail: field.type_summary.clone(),
                    bson_type: Some(field.primary_type),
                    kind,
                    insert_text,
                    cursor_offset,
                    match_indices,
                },
            ));
        }
    }
    sort_field_matches(&mut scored);
    scored.into_iter().map(|(_, _, _, it)| it).collect()
}

fn sort_field_matches(scored: &mut [(i32, usize, usize, CompletionItem)]) {
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.label.cmp(&b.3.label))
    });
}

pub fn apply_completion(script: &mut String, result: &CompletionResult, item: &CompletionItem) -> usize {
    let mut start = result.replace_start.min(script.len());
    while start > 0 && !script.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = result.replace_end.min(script.len()).max(start);
    while end < script.len() && !script.is_char_boundary(end) {
        end += 1;
    }
    script.replace_range(start..end, &item.insert_text);
    let mut cursor_off = item.cursor_offset.min(item.insert_text.len());
    while cursor_off > 0 && !item.insert_text.is_char_boundary(cursor_off) {
        cursor_off -= 1;
    }
    start + cursor_off
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::{doc, oid::ObjectId};

    fn sample_schema() -> CollectionSchema {
        let mut s = CollectionSchema::new();
        let oid = ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap();
        s.merge_documents(&[
            doc! {
                "_id": oid,
                "status": "active",
                "userId": "u_100",
                "createdAt": "2026-01-01",
                "profile": {
                    "nickname": "alice",
                    "age": 28_i32,
                },
                "first-name": "Alice",
            },
            doc! {
                "_id": oid,
                "status": "pending",
                "userId": "u_101",
                "amount": 99.5_f64,
            },
        ]);
        s.sampled = true;
        s
    }

    #[test]
    fn extracts_collection_from_all_shell_forms() {
        assert_eq!(
            extract_collection_target("db.getCollection('orders').find({})", "fallback"),
            Some(DetectedCollection {
                name: "orders".into(),
                confirmed: true,
                explicit: true,
            })
        );
        assert_eq!(
            extract_collection_target("db[\"my.coll\"].aggregate([])", "fallback"),
            Some(DetectedCollection {
                name: "my.coll".into(),
                confirmed: true,
                explicit: true,
            })
        );
        assert_eq!(
            extract_collection_target("db.users.find({})", "fallback"),
            Some(DetectedCollection {
                name: "users".into(),
                confirmed: true,
                explicit: true,
            })
        );
        assert_eq!(
            extract_collection_target("db.users.", "fallback"),
            Some(DetectedCollection {
                name: "users".into(),
                confirmed: true,
                explicit: true,
            })
        );
        assert_eq!(extract_collection_target("db.use", "fallback"), None);
        assert_eq!(
            extract_collection_target("db.getCollection('use", "fallback"),
            None
        );
        assert_eq!(
            extract_collection_target("{ status: 'ok' }", "users"),
            Some(DetectedCollection {
                name: "users".into(),
                confirmed: true,
                explicit: false,
            })
        );
    }

    #[test]
    fn suggests_and_applies_top_level_and_nested_fields() {
        let schema = sample_schema();
        let colls = vec!["users".to_string(), "orders".to_string()];

        let mut script = "db.getCollection('users').find({ st })".to_string();
        let cursor = script.find("st").unwrap() + 2;
        let res = compute_completions(&script, cursor, "users", &colls, Some(&schema), false)
            .expect("should suggest status");
        assert!(res.auto_trigger);
        assert_eq!(res.items[0].label, "status");
        let new_cursor = apply_completion(&mut script, &res, &res.items[0]);
        assert_eq!(script, "db.getCollection('users').find({ status:  })");
        assert_eq!(&script[..new_cursor], "db.getCollection('users').find({ status: ");

        let mut script2 = "db.getCollection('users').find({ profile.ni })".to_string();
        let cursor2 = script2.find("ni").unwrap() + 2;
        let res2 = compute_completions(&script2, cursor2, "users", &colls, Some(&schema), false)
            .expect("should suggest profile.nickname");
        assert_eq!(res2.items[0].label, "profile.nickname");
        apply_completion(&mut script2, &res2, &res2.items[0]);
        assert_eq!(
            script2,
            "db.getCollection('users').find({ 'profile.nickname':  })"
        );

        let mut script3 = "db.getCollection('users').find({ 'nick' })".to_string();
        let cursor3 = script3.find("nick").unwrap() + 4;
        let res3 = compute_completions(&script3, cursor3, "users", &colls, Some(&schema), false)
            .expect("should match leaf segment nickname");
        assert_eq!(res3.items[0].label, "profile.nickname");
        apply_completion(&mut script3, &res3, &res3.items[0]);
        assert_eq!(
            script3,
            "db.getCollection('users').find({ 'profile.nickname':  })"
        );
    }

    #[test]
    fn does_not_duplicate_colon_when_editing_existing_key() {
        let schema = sample_schema();
        let mut script = "db.users.find({ st: 'active' })".to_string();
        let cursor = script.find("st").unwrap() + 2;
        let res = compute_completions(&script, cursor, "users", &[], Some(&schema), false).unwrap();
        assert_eq!(res.items[0].label, "status");
        apply_completion(&mut script, &res, &res.items[0]);
        assert_eq!(script, "db.users.find({ status: 'active' })");
    }

    #[test]
    fn suggests_operators_agg_field_refs_and_distinct_fields() {
        let schema = sample_schema();

        let s1 = "db.users.find({ age: { $g } })";
        let c1 = s1.find("$g").unwrap() + 2;
        let r1 = compute_completions(s1, c1, "users", &[], Some(&schema), false).unwrap();
        assert!(r1.items.iter().any(|i| i.label == "$gte"));
        assert!(r1.items.iter().any(|i| i.label == "$gt"));

        let s2 = "db.users.aggregate([{ $group: { _id: '$us' } }])";
        let c2 = s2.find("$us").unwrap() + 3;
        let r2 = compute_completions(s2, c2, "users", &[], Some(&schema), false).unwrap();
        assert_eq!(r2.items[0].label, "$userId");

        let s3 = "db.users.distinct('st')";
        let c3 = s3.find("'st'").unwrap() + 3;
        let r3 = compute_completions(s3, c3, "users", &[], Some(&schema), false).unwrap();
        assert_eq!(r3.items[0].label, "status");
        assert!(!r3.items[0].insert_text.contains(':'));

        let s4 = "db.users.find({ $or: [{ st }] })";
        let c4 = s4.find("st").unwrap() + 2;
        let r4 = compute_completions(s4, c4, "users", &[], Some(&schema), false).unwrap();
        assert_eq!(r4.items[0].label, "status");

        let s5 = "db.users.updateOne({ _id: 1 }, { $set: { cr } })";
        let c5 = s5.find("cr").unwrap() + 2;
        let r5 = compute_completions(s5, c5, "users", &[], Some(&schema), false).unwrap();
        assert_eq!(r5.items[0].label, "createdAt");
    }

    #[test]
    fn suggests_collections_and_methods_before_query_body() {
        let colls = vec!["users".to_string(), "user_logs".to_string(), "orders".to_string()];

        let s1 = "db.getCollection('us')";
        let c1 = s1.find("us").unwrap() + 2;
        let r1 = compute_completions(s1, c1, "users", &colls, None, false).unwrap();
        assert_eq!(r1.items[0].label, "users");
        assert_eq!(r1.items[1].label, "user_logs");

        let s2 = "db.users.fi";
        let r2 = compute_completions(s2, s2.len(), "users", &colls, None, false).unwrap();
        assert_eq!(r2.items[0].label, "find");

        let s3 = "db.users.find({}).so";
        let r3 = compute_completions(s3, s3.len(), "users", &colls, None, false).unwrap();
        assert_eq!(r3.items[0].label, "sort");
    }

    #[test]
    fn manual_trigger_lists_all_fields_on_empty_prefix() {
        let schema = sample_schema();
        let s = "db.getCollection('users').find({  })";
        let c = s.find("{ ").unwrap() + 2;
        assert!(compute_completions(s, c, "users", &[], Some(&schema), false).is_none());
        let r = compute_completions(s, c, "users", &[], Some(&schema), true).unwrap();
        assert!(!r.items.is_empty());
        assert_eq!(r.items[0].label, "_id");
    }

    #[test]
    fn mid_word_completion_hyphen_keys_elem_match_and_aggregate_offset_are_clean() {
        let mut schema = sample_schema();
        schema.merge_documents(&[doc! {
            "items": [{ "sku": "A1", "price": 10_i32 }],
            "a": { "b": { "c": "deep" } }
        }]);
        let colls = vec!["users".to_string(), "orders".to_string()];

        let mut s1 = "db.getCollection('us_old').find({})".to_string();
        let c1 = s1.find("us").unwrap() + 2;
        let r1 = compute_completions(&s1, c1, "users", &colls, Some(&schema), false).unwrap();
        apply_completion(&mut s1, &r1, &r1.items[0]);
        assert_eq!(s1, "db.getCollection('users').find({})");

        let mut s2 = "db.users.find({ st_old: 'active' })".to_string();
        let c2 = s2.find("st").unwrap() + 2;
        let r2 = compute_completions(&s2, c2, "users", &colls, Some(&schema), false).unwrap();
        apply_completion(&mut s2, &r2, &r2.items[0]);
        assert_eq!(s2, "db.users.find({ status: 'active' })");

        let mut s3 = "db.users.fi_old({})".to_string();
        let c3 = s3.find("fi").unwrap() + 2;
        let r3 = compute_completions(&s3, c3, "users", &colls, Some(&schema), false).unwrap();
        apply_completion(&mut s3, &r3, &r3.items[0]);
        assert_eq!(s3, "db.users.find({})");

        let mut s4 = "db.users.find({ first-na })".to_string();
        let c4 = s4.find("first-na").unwrap() + "first-na".len();
        let r4 = compute_completions(&s4, c4, "users", &colls, Some(&schema), false).unwrap();
        apply_completion(&mut s4, &r4, &r4.items[0]);
        assert_eq!(s4, "db.users.find({ 'first-name':  })");

        let s5 = "db.users.find({ items: { $elemMatch: { sk } } })";
        let c5 = s5.find("sk").unwrap() + 2;
        let r5 = compute_completions(s5, c5, "users", &colls, Some(&schema), false).unwrap();
        assert_eq!(r5.items[0].label, "sku");

        let s6 = "db.users.find({ a: { b: { c } } })";
        let c6 = s6.rfind('c').unwrap() + 1;
        let r6 = compute_completions(s6, c6, "users", &colls, Some(&schema), false).unwrap();
        assert_eq!(r6.items[0].label, "c");

        let agg_item = primary_method_candidates()
            .iter()
            .find(|(n, _, _, _)| *n == "aggregate")
            .unwrap();
        assert_eq!(&agg_item.2[..agg_item.3], "aggregate([\n  { $match: {");

        assert!(compute_completions("db.users.deleteMany({}).so", 26, "users", &colls, Some(&schema), true).is_none());
        assert!(compute_completions("db.users.find({ name: /al", 25, "users", &colls, Some(&schema), true).is_none());

        let mut create_script = "db.cre".to_string();
        let create_res =
            compute_completions(&create_script, create_script.len(), "users", &colls, Some(&schema), true)
                .expect("db.cre should suggest createCollection");
        let create_item = create_res
            .items
            .iter()
            .find(|i| i.label == "createCollection")
            .expect("createCollection item should be present");
        let cursor = apply_completion(&mut create_script, &create_res, create_item);
        assert_eq!(create_script, "db.createCollection('')");
        assert_eq!(&create_script[..cursor], "db.createCollection('");

        assert_eq!(
            extract_collection_target("db.createCollection('events', { capped: true })", "users"),
            Some(DetectedCollection {
                name: "events".into(),
                confirmed: true,
                explicit: true,
            })
        );
        assert!(
            compute_completions("db.createCollection('events').fi", 32, "users", &colls, Some(&schema), true)
                .is_none()
        );

        let cu_res = compute_completions("db.createU", 10, "users", &colls, Some(&schema), true)
            .expect("db.createU should suggest createUser");
        assert!(cu_res.items.iter().any(|i| i.label == "createUser"));

        let gu_res = compute_completions("db.getU", 7, "users", &colls, Some(&schema), true)
            .expect("db.getU should suggest getUsers");
        assert!(gu_res.items.iter().any(|i| i.label == "getUsers"));

        let du_res = compute_completions("db.dropU", 8, "users", &colls, Some(&schema), true)
            .expect("db.dropU should suggest dropUser");
        assert!(du_res.items.iter().any(|i| i.label == "dropUser"));

        assert!(
            compute_completions("db.getUsers().fi", 16, "users", &colls, Some(&schema), true)
                .is_none()
        );
    }
}

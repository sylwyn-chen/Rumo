use egui::text::LayoutJob;
use egui::{Color32, FontId, TextFormat};

use crate::config::ThemeMode;
use crate::ui::theme::text_color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HighlightKind {
    Plain,
    Comment,
    String,
    Regex,
    Number,
    Keyword,
    BsonCtor,
    Method,
    Operator,
    FieldKey,
    Punctuation,
}

#[inline]
fn pick(mode: ThemeMode, light: Color32, dark: Color32) -> Color32 {
    match mode {
        ThemeMode::Light => light,
        ThemeMode::Dark => dark,
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn color_for_kind(kind: HighlightKind, mode: ThemeMode) -> Color32 {
    match kind {
        HighlightKind::Plain => text_color(mode),
        HighlightKind::Comment => pick(mode, rgb(106, 127, 107), rgb(120, 140, 124)),
        HighlightKind::String => pick(mode, rgb(196, 26, 22), rgb(252, 106, 93)),
        HighlightKind::Regex => pick(mode, rgb(185, 80, 16), rgb(245, 148, 86)),
        HighlightKind::Number => pick(mode, rgb(28, 0, 207), rgb(208, 191, 105)),
        HighlightKind::Keyword => pick(mode, rgb(170, 13, 145), rgb(252, 95, 163)),
        HighlightKind::BsonCtor => pick(mode, rgb(112, 61, 170), rgb(178, 129, 235)),
        HighlightKind::Method => pick(mode, rgb(0, 102, 178), rgb(96, 178, 255)),
        HighlightKind::Operator => pick(mode, rgb(176, 90, 0), rgb(240, 176, 84)),
        HighlightKind::FieldKey => pick(mode, rgb(11, 110, 128), rgb(103, 183, 164)),
        HighlightKind::Punctuation => pick(mode, rgb(96, 96, 106), rgb(166, 166, 176)),
    }
}

fn bracket_match_bg(mode: ThemeMode) -> Color32 {
    pick(
        mode,
        Color32::from_rgba_unmultiplied(0, 122, 255, 36),
        Color32::from_rgba_unmultiplied(10, 132, 255, 62),
    )
}

fn is_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "db" | "new" | "true" | "false" | "null" | "undefined"
    )
}

fn is_bson_ctor(ident: &str) -> bool {
    matches!(
        ident,
        "ObjectId"
            | "ISODate"
            | "Date"
            | "NumberLong"
            | "Long"
            | "NumberInt"
            | "Int32"
            | "NumberDecimal"
            | "Decimal128"
            | "RegExp"
            | "Timestamp"
            | "BinData"
            | "UUID"
    )
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut next = idx + 1;
    while next < s.len() && !s.is_char_boundary(next) {
        next += 1;
    }
    next
}

fn next_non_ws_byte(s: &str, mut idx: usize) -> Option<u8> {
    let bytes = s.as_bytes();
    while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_whitespace() {
            idx += 1;
            continue;
        }
        return Some(b);
    }
    None
}

pub fn find_matching_brackets(text: &str, cursor_byte: Option<usize>) -> Option<(usize, usize)> {
    let cursor = cursor_byte?.min(text.len());
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }

    let mut brackets: Vec<(usize, u8)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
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
        if b == b'\'' || b == b'"' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i < bytes.len() {
                        i = next_char_boundary(text, i);
                    }
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i = next_char_boundary(text, i);
            }
            continue;
        }
        if matches!(b, b'{' | b'}' | b'[' | b']' | b'(' | b')') {
            brackets.push((i, b));
        }
        i = next_char_boundary(text, i);
    }

    let candidate_positions = [cursor.checked_sub(1), Some(cursor)];
    let target_idx = candidate_positions.into_iter().flatten().find_map(|pos| {
        brackets
            .binary_search_by_key(&pos, |&(idx, _)| idx)
            .ok()
    })?;

    let (target_byte, ch) = brackets[target_idx];
    match ch {
        b'{' | b'[' | b'(' => {
            let close = match ch {
                b'{' => b'}',
                b'[' => b']',
                _ => b')',
            };
            let mut depth = 0usize;
            for &(pos, b) in &brackets[target_idx..] {
                if b == ch {
                    depth += 1;
                } else if b == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some((target_byte, pos));
                    }
                }
            }
            None
        }
        b'}' | b']' | b')' => {
            let open = match ch {
                b'}' => b'{',
                b']' => b'[',
                _ => b'(',
            };
            let mut depth = 0usize;
            for &(pos, b) in brackets[..=target_idx].iter().rev() {
                if b == ch {
                    depth += 1;
                } else if b == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some((pos, target_byte));
                    }
                }
            }
            None
        }
        _ => None,
    }
}

pub fn highlight_mongo_shell(
    text: &str,
    font_id: FontId,
    wrap_width: f32,
    theme: ThemeMode,
    cursor_byte: Option<usize>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;

    if text.is_empty() {
        return job;
    }

    let matched_brackets = find_matching_brackets(text, cursor_byte);
    let match_bg = bracket_match_bg(theme);

    let append = |job: &mut LayoutJob, slice: &str, kind: HighlightKind, highlight_bg: bool| {
        if slice.is_empty() {
            return;
        }
        let mut fmt = TextFormat {
            font_id: font_id.clone(),
            color: color_for_kind(kind, theme),
            ..Default::default()
        };
        if highlight_bg {
            fmt.background = match_bg;
        }
        job.append(slice, 0.0, fmt);
    };

    let bytes = text.as_bytes();
    let mut i = 0;
    let mut prev_was_dot = false;
    let mut prev_was_value_sep = true;

    while i < bytes.len() {
        let b = bytes[i];

        if b.is_ascii_whitespace() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            append(&mut job, &text[start..i], HighlightKind::Plain, false);
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            append(&mut job, &text[start..i], HighlightKind::Comment, false);
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < bytes.len() {
                i + 2
            } else {
                bytes.len()
            };
            append(&mut job, &text[start..i], HighlightKind::Comment, false);
            continue;
        }

        if b == b'\'' || b == b'"' {
            let start = i;
            let quote = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i < bytes.len() {
                        i = next_char_boundary(text, i);
                    }
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i = next_char_boundary(text, i);
            }
            let slice = &text[start..i];
            let is_key = next_non_ws_byte(text, i) == Some(b':');
            let kind = if is_key {
                if slice.len() >= 2 && slice.as_bytes()[1] == b'$' {
                    HighlightKind::Operator
                } else {
                    HighlightKind::FieldKey
                }
            } else if slice.len() >= 3
                && slice.as_bytes()[1] == b'$'
                && (slice.as_bytes()[2].is_ascii_alphabetic() || slice.as_bytes()[2] == b'_')
            {
                HighlightKind::Operator
            } else {
                HighlightKind::String
            };
            append(&mut job, slice, kind, false);
            prev_was_dot = false;
            prev_was_value_sep = false;
            continue;
        }

        if b == b'/' && prev_was_value_sep {
            let start = i;
            i += 1;
            let mut in_class = false;
            while i < bytes.len() && bytes[i] != b'\n' {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i < bytes.len() {
                        i = next_char_boundary(text, i);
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
                    break;
                }
                i = next_char_boundary(text, i);
            }
            append(&mut job, &text[start..i], HighlightKind::Regex, false);
            prev_was_dot = false;
            prev_was_value_sep = false;
            continue;
        }

        if b.is_ascii_digit()
            || (b == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
        {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit()
                    || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                if matches!(bytes[i], b'+' | b'-') && !matches!(bytes[i - 1], b'e' | b'E') {
                    break;
                }
                i += 1;
            }
            append(&mut job, &text[start..i], HighlightKind::Number, false);
            prev_was_dot = false;
            prev_was_value_sep = false;
            continue;
        }

        if matches!(
            b,
            b'{' | b'}' | b'[' | b']' | b'(' | b')' | b':' | b',' | b'.' | b';'
        ) {
            let is_matched_bracket = matched_brackets.is_some_and(|(a, c)| i == a || i == c);
            append(
                &mut job,
                &text[i..i + 1],
                HighlightKind::Punctuation,
                is_matched_bracket,
            );
            prev_was_dot = b == b'.';
            prev_was_value_sep = matches!(b, b':' | b',' | b'[' | b'(' | b'{');
            i += 1;
            continue;
        }

        let ch = text[i..].chars().next().unwrap();
        if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c2 = text[i..].chars().next().unwrap();
                if c2.is_alphanumeric() || c2 == '_' || c2 == '$' {
                    i += c2.len_utf8();
                } else {
                    break;
                }
            }
            let ident = &text[start..i];
            let next_byte = next_non_ws_byte(text, i);
            let kind = if ident.starts_with('$') {
                HighlightKind::Operator
            } else if prev_was_dot {
                HighlightKind::Method
            } else if next_byte == Some(b':') {
                HighlightKind::FieldKey
            } else if is_keyword(ident) {
                HighlightKind::Keyword
            } else if is_bson_ctor(ident) {
                HighlightKind::BsonCtor
            } else {
                HighlightKind::Plain
            };
            append(&mut job, ident, kind, false);
            prev_was_dot = false;
            prev_was_value_sep = ident == "new";
            continue;
        }

        let end = next_char_boundary(text, i);
        append(&mut job, &text[i..end], HighlightKind::Plain, false);
        prev_was_dot = false;
        prev_was_value_sep = false;
        i = end;
    }

    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_job_preserves_exact_text_including_utf8_and_unclosed_literals() {
        let samples = [
            "db.getCollection('users').find({ status: '活跃', age: { $gte: 18 }, name: /^测试/i })",
            "// 中文注释\ndb.orders.aggregate([\n  { $match: { 'user.name': \"张三\" } }\n])",
            "db.users.find({ note: '未闭合字符串",
            "/* 未闭合块注释",
            "",
        ];
        for s in samples {
            let job = highlight_mongo_shell(
                s,
                FontId::monospace(12.3),
                400.0,
                ThemeMode::Light,
                Some(s.len()),
            );
            assert_eq!(job.text, s);
            let mut covered = 0usize;
            for sec in &job.sections {
                assert_eq!(sec.byte_range.start, covered);
                covered = sec.byte_range.end;
            }
            assert_eq!(covered, s.len());
        }
    }

    #[test]
    fn finds_matching_brackets_ignoring_strings_and_comments() {
        let s = "db.users.find({ note: '}', age: { $gte: 18 } })";
        let open_outer = s.find('{').unwrap();
        let close_outer = s.rfind('}').unwrap();
        assert_eq!(
            find_matching_brackets(s, Some(open_outer + 1)),
            Some((open_outer, close_outer))
        );
        assert_eq!(
            find_matching_brackets(s, Some(close_outer + 1)),
            Some((open_outer, close_outer))
        );
    }
}

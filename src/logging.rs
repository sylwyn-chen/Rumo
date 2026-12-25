use tracing_subscriber::EnvFilter;

pub fn init_logging() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("rumo_mongo=info,rumo=info,warn"));

    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

pub fn sanitize_uri(uri: &str) -> String {
    crate::uri_util::sanitize_uri(uri)
}

pub fn sanitize_error_message(msg: &str) -> String {
    let lower = msg.to_ascii_lowercase();
    let mut out = String::with_capacity(msg.len());
    let mut cursor = 0;

    while cursor < msg.len() {
        let rest_lower = &lower[cursor..];
        let next_srv = rest_lower.find("mongodb+srv://");
        let next_std = rest_lower.find("mongodb://");

        let found = match (next_srv, next_std) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let Some(rel_start) = found else {
            out.push_str(&msg[cursor..]);
            break;
        };

        let abs_start = cursor + rel_start;
        out.push_str(&msg[cursor..abs_start]);
        let token_rest = &msg[abs_start..];
        let raw_end = token_rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\''))
            .unwrap_or(token_rest.len());

        let raw_token = &token_rest[..raw_end];
        let trimmed_token = raw_token.trim_end_matches([',', ';', ')', ']', '}']);
        let trailing_punct = &raw_token[trimmed_token.len()..];

        out.push_str(&sanitize_uri(trimmed_token));
        out.push_str(trailing_punct);
        cursor = abs_start + raw_end;
    }

    out
}

pub fn redact_secret(text: &str, secret: Option<&str>) -> String {
    match secret {
        Some(pw) if !pw.is_empty() => text.replace(pw, "[REDACTED]"),
        _ => text.to_string(),
    }
}

/// Redact `pwd` string values in user-management shell statements (such as `db.createUser`)
/// before persisting them to execution logs.
pub fn sanitize_shell_statement(script: &str) -> String {
    let lower = script.to_ascii_lowercase();
    if !(lower.contains("createuser")
        || lower.contains("updateuser")
        || lower.contains("changeuserpassword"))
    {
        return script.to_string();
    }

    let bytes = script.as_bytes();
    let mut out = String::with_capacity(script.len());
    let mut i = 0usize;

    while i < bytes.len() {
        // Line comment
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&script[start..i]);
            continue;
        }
        // Block comment
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < bytes.len() { i + 2 } else { bytes.len() };
            out.push_str(&script[start..i]);
            continue;
        }
        // Quoted key (`"pwd"` / `'pwd'`) or regular string literal
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let start = i;
            let end = scan_js_string_end(script, i);
            let raw = &script[start..end];
            let is_pwd_key = raw.len() >= 2 && &raw[1..raw.len() - 1] == "pwd";
            out.push_str(raw);
            i = end;
            if is_pwd_key {
                if let Some((mid, quote, val_end)) = match_colon_and_string(script, i) {
                    out.push_str(mid);
                    out.push(quote);
                    out.push_str("***");
                    out.push(quote);
                    i = val_end;
                }
            }
            continue;
        }
        // Unquoted identifier (`pwd`)
        if is_ascii_ident_start(bytes[i]) {
            let start = i;
            let prev_is_ident = start > 0 && is_ascii_ident_continue(bytes[start - 1]);
            i += 1;
            while i < bytes.len() && is_ascii_ident_continue(bytes[i]) {
                i += 1;
            }
            let ident = &script[start..i];
            out.push_str(ident);
            if !prev_is_ident && ident == "pwd" {
                if let Some((mid, quote, val_end)) = match_colon_and_string(script, i) {
                    out.push_str(mid);
                    out.push(quote);
                    out.push_str("***");
                    out.push(quote);
                    i = val_end;
                }
            }
            continue;
        }

        let ch = script[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn is_ascii_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ascii_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn scan_js_string_end(s: &str, start: usize) -> usize {
    let bytes = s.as_bytes();
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                let ch = s[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        let ch = s[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    bytes.len()
}

fn skip_ws_and_comments_bytes(s: &str, mut i: usize) -> usize {
    let bytes = s.as_bytes();
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < bytes.len() { i + 2 } else { bytes.len() };
            continue;
        }
        break;
    }
    i
}

fn match_colon_and_string(s: &str, start: usize) -> Option<(&str, char, usize)> {
    let bytes = s.as_bytes();
    let colon_pos = skip_ws_and_comments_bytes(s, start);
    if bytes.get(colon_pos) != Some(&b':') {
        return None;
    }
    let val_start = skip_ws_and_comments_bytes(s, colon_pos + 1);
    let quote_byte = *bytes.get(val_start)?;
    if quote_byte != b'"' && quote_byte != b'\'' {
        return None;
    }
    let val_end = scan_js_string_end(s, val_start);
    Some((&s[start..val_start], quote_byte as char, val_end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_standard_uri_with_password() {
        let raw = "mongodb://alice:s3cr3t@localhost:27017/app?authSource=admin";
        let sanitized = sanitize_uri(raw);
        assert!(!sanitized.contains("s3cr3t"));
        assert!(sanitized.contains("alice:***@localhost:27017"));
        assert!(sanitized.contains("authSource=admin"));
    }

    #[test]
    fn sanitize_srv_uri_with_encoded_password() {
        let raw = "mongodb+srv://admin:p%40ss%3Aw0rd@cluster0.example.net/mydb";
        let sanitized = sanitize_uri(raw);
        assert!(!sanitized.contains("p%40ss"));
        assert!(!sanitized.contains("w0rd"));
        assert!(sanitized.contains("admin:***@cluster0.example.net"));
    }

    #[test]
    fn sanitize_uri_without_password_unchanged() {
        let raw = "mongodb://127.0.0.1:27017/test";
        let sanitized = sanitize_uri(raw);
        assert!(sanitized.starts_with("mongodb://127.0.0.1:27017/test"));
        assert!(!sanitized.contains("***"));
    }

    #[test]
    fn sanitize_fallback_replica_set_with_unescaped_password() {
        let raw = "mongodb://user:p@ss:123@host1:27017,host2:27017/db?replicaSet=rs0";
        let sanitized = sanitize_uri(raw);
        assert!(!sanitized.contains("p@ss:123"));
        assert!(sanitized.contains("user:***@host1:27017,host2:27017/db?replicaSet=rs0"));
    }

    #[test]
    fn sanitize_error_with_embedded_uri() {
        let err = "failed to connect to \"mongodb://bob:hunter2@10.0.0.5:27017/admin\" (timeout)";
        let sanitized = sanitize_error_message(err);
        assert!(!sanitized.contains("hunter2"));
        assert!(sanitized.contains("bob:***@10.0.0.5:27017/admin"));
    }

    #[test]
    fn sanitize_error_with_embedded_srv_uri() {
        let err = "invalid uri mongodb+srv://root:mysecret@cluster.mongodb.net/test, check config";
        let sanitized = sanitize_error_message(err);
        assert!(!sanitized.contains("mysecret"));
        assert!(sanitized.contains("root:***@cluster.mongodb.net/test, check config"));
    }

    #[test]
    fn sanitize_error_handles_punctuation_in_password_single_label_and_uppercase_scheme() {
        let err1 = "connect failed (mongodb://alice:my,sec;ret)pw@mongo/app)";
        let s1 = sanitize_error_message(err1);
        assert!(!s1.contains("my,sec;ret)pw"));
        assert!(s1.contains("mongodb://alice:***@mongo/app)"));

        let err2 = "error for MONGODB://bob:S3cr3t@127.0.0.1:27017/db;";
        let s2 = sanitize_error_message(err2);
        assert!(!s2.contains("S3cr3t"));
        assert!(s2.contains("MONGODB://bob:***@127.0.0.1:27017/db;"));
    }

    #[test]
    fn sanitize_shell_statement_redacts_create_user_pwd_variants() {
        let s1 = r#"db.createUser({ user: "app_user", pwd: "Strong\"Pass'123!", roles: [{ role: "readWrite", db: "my_app" }] })"#;
        let r1 = sanitize_shell_statement(s1);
        assert!(!r1.contains("Strong"));
        assert!(!r1.contains("123!"));
        assert!(r1.contains(r#"pwd: "***""#));
        assert!(r1.contains(r#"user: "app_user""#));

        let s2 = "db.createUser({ 'user': 'u', 'pwd' /* secret */ : 'p@ss\\'word', roles: [] })";
        let r2 = sanitize_shell_statement(s2);
        assert!(!r2.contains("p@ss"));
        assert!(r2.contains("'***'"));

        // Even malformed createUser statements are redacted before logging.
        let s3 = r#"db.createUser({ "pwd": "leak_me", roles: ["#;
        let r3 = sanitize_shell_statement(s3);
        assert!(!r3.contains("leak_me"));
        assert!(r3.contains(r#""pwd": "***""#));

        // Regular find queries are left untouched.
        let regular = r#"db.users.find({ pwd: "keep_value" })"#;
        assert_eq!(sanitize_shell_statement(regular), regular);
    }
}

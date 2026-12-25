#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UriParts<'a> {
    pub scheme: &'a str,
    pub username: Option<&'a str>,
    pub password: Option<&'a str>,
    pub hosts: &'a str,
    pub path_and_query: &'a str,
}

pub fn clean_uri_input(raw: &str) -> String {
    let mut s = raw
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n'))
        .collect::<String>();
    s = s.trim().to_string();
    loop {
        if s.len() >= 2
            && ((s.starts_with('"') && s.ends_with('"'))
                || (s.starts_with('\'') && s.ends_with('\'')))
        {
            s = s[1..s.len() - 1].trim().to_string();
        } else {
            break;
        }
    }
    s
}

fn is_valid_host_list(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    s.split(',').all(|part| {
        !part.is_empty()
            && part.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'[' | b']')
            })
    })
}

fn looks_like_mongo_host(s: &str) -> bool {
    if !is_valid_host_list(s) {
        return false;
    }
    s.split(',').all(|part| {
        part.contains(':')
            || part.contains('.')
            || part.starts_with('[')
            || part.eq_ignore_ascii_case("localhost")
    })
}

fn match_mongodb_scheme(raw: &str) -> Option<&str> {
    if raw.len() >= 14 && raw[..14].eq_ignore_ascii_case("mongodb+srv://") {
        Some(&raw[..14])
    } else if raw.len() >= 10 && raw[..10].eq_ignore_ascii_case("mongodb://") {
        Some(&raw[..10])
    } else {
        None
    }
}

fn looks_like_host_with_port(s: &str) -> bool {
    if !is_valid_host_list(s) {
        return false;
    }
    s.split(',').all(|part| {
        if let Some(rest) = part.strip_prefix('[') {
            match rest.split_once(']') {
                Some((_, "")) => true,
                Some((_, suffix)) => {
                    suffix
                        .strip_prefix(':')
                        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                }
                None => false,
            }
        } else if let Some((host, port)) = part.rsplit_once(':') {
            !host.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
        } else {
            false
        }
    })
}

pub fn split_mongodb_uri(raw: &str) -> Option<UriParts<'_>> {
    let scheme = match_mongodb_scheme(raw)?;

    let rest = &raw[scheme.len()..];
    if rest.is_empty() {
        return None;
    }

    let std_auth_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let std_auth = &rest[..std_auth_end];

    let chosen_at = std_auth
        .rfind('@')
        .filter(|&at_pos| is_valid_host_list(&std_auth[at_pos + 1..]))
        .or_else(|| {
            if looks_like_host_with_port(std_auth) {
                return None;
            }
            rest.rmatch_indices('@').find_map(|(at_pos, _)| {
                let userinfo = &rest[..at_pos];
                if !userinfo.contains(':') {
                    return None;
                }
                let after_at = &rest[at_pos + 1..];
                let host_end = after_at.find(['/', '?']).unwrap_or(after_at.len());
                let hosts = &after_at[..host_end];
                if looks_like_mongo_host(hosts) {
                    Some(at_pos)
                } else {
                    None
                }
            })
        });

    if let Some(at_pos) = chosen_at {
        let userinfo = &rest[..at_pos];
        let after_at = &rest[at_pos + 1..];
        let host_end = after_at.find(['/', '?']).unwrap_or(after_at.len());
        let hosts = &after_at[..host_end];
        let path_and_query = &after_at[host_end..];

        let (username, password) = if let Some(colon_pos) = userinfo.find(':') {
            (
                Some(&userinfo[..colon_pos]),
                Some(&userinfo[colon_pos + 1..]),
            )
        } else if !userinfo.is_empty() {
            (Some(userinfo), None)
        } else {
            (None, None)
        };

        Some(UriParts {
            scheme,
            username,
            password,
            hosts,
            path_and_query,
        })
    } else {
        let hosts = &rest[..std_auth_end];
        let path_and_query = &rest[std_auth_end..];
        Some(UriParts {
            scheme,
            username: None,
            password: None,
            hosts,
            path_and_query,
        })
    }
}

pub fn percent_encode_raw(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    for &b in bytes {
        let is_unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
        if is_unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn percent_encode_preserving_existing(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            out.push('%');
            out.push(bytes[i + 1] as char);
            out.push(bytes[i + 2] as char);
            i += 3;
            continue;
        }
        let is_unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
        if is_unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
        i += 1;
    }
    out
}

pub fn normalize_mongodb_uri(raw: &str) -> String {
    let cleaned = clean_uri_input(raw);
    let Some(parts) = split_mongodb_uri(&cleaned) else {
        return cleaned;
    };

    let mut out = String::with_capacity(cleaned.len() + 16);
    out.push_str(parts.scheme);

    if let Some(user) = parts.username {
        out.push_str(&percent_encode_preserving_existing(user));
        if let Some(pw) = parts.password {
            out.push(':');
            out.push_str(&percent_encode_preserving_existing(pw));
        }
        out.push('@');
    }

    out.push_str(parts.hosts);

    if parts.path_and_query.starts_with('?') {
        out.push('/');
    }
    out.push_str(parts.path_and_query);
    out
}

pub fn extract_uri_password(raw: &str) -> Option<String> {
    let cleaned = clean_uri_input(raw);
    split_mongodb_uri(&cleaned)
        .and_then(|p| p.password.map(|s| s.to_string()))
        .filter(|s| !s.is_empty())
}

pub fn strip_password_from_uri(raw: &str) -> String {
    let cleaned = clean_uri_input(raw);
    if cleaned.is_empty() {
        return String::new();
    }
    let Some(parts) = split_mongodb_uri(&cleaned) else {
        return cleaned;
    };
    if parts.password.is_none() {
        return cleaned;
    }

    let mut out = String::with_capacity(cleaned.len());
    out.push_str(parts.scheme);
    if let Some(user) = parts.username {
        out.push_str(user);
        out.push('@');
    }
    out.push_str(parts.hosts);
    out.push_str(parts.path_and_query);
    out
}

pub fn inject_password_into_uri(raw: &str, password: &str) -> String {
    let cleaned = clean_uri_input(raw);
    if password.is_empty() {
        return cleaned;
    }
    let Some(parts) = split_mongodb_uri(&cleaned) else {
        return cleaned;
    };
    let (Some(user), None) = (parts.username, parts.password) else {
        return cleaned;
    };

    let mut out = String::with_capacity(cleaned.len() + password.len() + 8);
    out.push_str(parts.scheme);
    out.push_str(user);
    out.push(':');
    out.push_str(&percent_encode_raw(password));
    out.push('@');
    out.push_str(parts.hosts);
    if parts.path_and_query.starts_with('?') {
        out.push('/');
    }
    out.push_str(parts.path_and_query);
    out
}

fn sanitize_path_and_query(path_and_query: &str) -> String {
    let Some((path, query)) = path_and_query.split_once('?') else {
        return path_and_query.to_string();
    };
    let mut sanitized_pairs = Vec::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k.eq_ignore_ascii_case("tlscertificatekeyfilepassword")
                || k.eq_ignore_ascii_case("sslpemkeypassword")
                || k.eq_ignore_ascii_case("password")
                || k.eq_ignore_ascii_case("awssessiontoken")
            {
                sanitized_pairs.push(format!("{k}=***"));
            } else if k.eq_ignore_ascii_case("authmechanismproperties") {
                let props: Vec<String> = v
                    .split(',')
                    .map(|prop| {
                        if let Some((pk, _pv)) = prop.split_once(':') {
                            if pk.eq_ignore_ascii_case("aws_session_token")
                                || pk.eq_ignore_ascii_case("password")
                            {
                                return format!("{pk}:***");
                            }
                        }
                        prop.to_string()
                    })
                    .collect();
                sanitized_pairs.push(format!("{k}={}", props.join(",")));
            } else {
                sanitized_pairs.push(pair.to_string());
            }
        } else {
            sanitized_pairs.push(pair.to_string());
        }
    }
    format!("{path}?{}", sanitized_pairs.join("&"))
}

pub fn sanitize_uri(raw: &str) -> String {
    let cleaned = clean_uri_input(raw);
    if cleaned.is_empty() {
        return String::new();
    }
    let Some(parts) = split_mongodb_uri(&cleaned) else {
        return cleaned;
    };
    let safe_pq = sanitize_path_and_query(parts.path_and_query);
    if parts.password.is_none() && safe_pq == parts.path_and_query {
        return cleaned;
    }

    let mut out = String::with_capacity(cleaned.len());
    out.push_str(parts.scheme);
    if let Some(user) = parts.username {
        out.push_str(user);
        if parts.password.is_some() {
            out.push_str(":***@");
        } else {
            out.push('@');
        }
    }
    out.push_str(parts.hosts);
    out.push_str(&safe_pq);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_strips_whitespace_quotes_and_newlines() {
        assert_eq!(
            clean_uri_input("  \"mongodb://127.0.0.1:27017/db\"\n"),
            "mongodb://127.0.0.1:27017/db"
        );
        assert_eq!(
            clean_uri_input("'mongodb://127.0.0.1:27017/db' "),
            "mongodb://127.0.0.1:27017/db"
        );
    }

    #[test]
    fn normalize_encodes_unescaped_special_chars_without_double_encoding() {
        let raw = "mongodb://alice:p@ss#1?2/3:4@127.0.0.1:27017/mydb?authSource=admin";
        let normalized = normalize_mongodb_uri(raw);
        assert_eq!(
            normalized,
            "mongodb://alice:p%40ss%231%3F2%2F3%3A4@127.0.0.1:27017/mydb?authSource=admin"
        );

        let already = "mongodb://alice:p%40ss%21@127.0.0.1:27017/mydb?authSource=admin";
        assert_eq!(normalize_mongodb_uri(already), already);
    }

    #[test]
    fn normalize_inserts_slash_before_query() {
        let raw = "mongodb://user:pass@127.0.0.1:27017?authSource=admin";
        assert_eq!(
            normalize_mongodb_uri(raw),
            "mongodb://user:pass@127.0.0.1:27017/?authSource=admin"
        );
    }

    #[test]
    fn multihost_replica_set_helpers_work() {
        let raw = "mongodb://alice:p@ss@h1:27017,h2:27017/mydb?replicaSet=rs0";
        assert_eq!(extract_uri_password(raw).as_deref(), Some("p@ss"));
        assert_eq!(
            sanitize_uri(raw),
            "mongodb://alice:***@h1:27017,h2:27017/mydb?replicaSet=rs0"
        );
        assert_eq!(
            strip_password_from_uri(raw),
            "mongodb://alice@h1:27017,h2:27017/mydb?replicaSet=rs0"
        );
        let stripped = strip_password_from_uri(raw);
        assert_eq!(
            inject_password_into_uri(&stripped, "p@ss"),
            "mongodb://alice:p%40ss@h1:27017,h2:27017/mydb?replicaSet=rs0"
        );
    }

    #[test]
    fn inject_does_not_overwrite_existing_password() {
        let raw = "mongodb://alice:keepme@127.0.0.1:27017/db";
        assert_eq!(inject_password_into_uri(raw, "other"), raw);
    }

    #[test]
    fn sanitize_keeps_query_with_at_sign() {
        let raw = "mongodb://alice:secret@127.0.0.1:27017/db?email=a@b.com";
        assert_eq!(
            sanitize_uri(raw),
            "mongodb://alice:***@127.0.0.1:27017/db?email=a@b.com"
        );
        let no_creds = "mongodb://127.0.0.1:27017/db?email=a@b.com";
        assert_eq!(sanitize_uri(no_creds), no_creds);
    }

    #[test]
    fn single_label_host_uppercase_scheme_and_query_secrets_are_sanitized() {
        let docker_uri = "mongodb://admin:SuperSecret@mongo/mydb";
        assert_eq!(sanitize_uri(docker_uri), "mongodb://admin:***@mongo/mydb");
        assert_eq!(
            strip_password_from_uri(docker_uri),
            "mongodb://admin@mongo/mydb"
        );
        assert_eq!(
            extract_uri_password(docker_uri).as_deref(),
            Some("SuperSecret")
        );

        let upper_uri = "MONGODB+SRV://root:TopSecret@cluster0.example.net/app";
        assert_eq!(
            sanitize_uri(upper_uri),
            "MONGODB+SRV://root:***@cluster0.example.net/app"
        );

        let tls_uri = "mongodb://127.0.0.1:27017/app?tls=true&tlsCertificateKeyFilePassword=keypass&authMechanismProperties=AWS_SESSION_TOKEN:tok123,SERVICE_NAME:mongo";
        let safe_tls = sanitize_uri(tls_uri);
        assert!(!safe_tls.contains("keypass"));
        assert!(!safe_tls.contains("tok123"));
        assert!(safe_tls.contains("tlsCertificateKeyFilePassword=***"));
        assert!(safe_tls.contains("AWS_SESSION_TOKEN:***,SERVICE_NAME:mongo"));
    }
}

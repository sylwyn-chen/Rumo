use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use mongodb::bson::{doc, Document};
use mongodb::options::ClientOptions;
use mongodb::Client;

use crate::config::{ConnectionMode, ConnectionProfile};
use crate::i18n::Language;
use crate::logging::{redact_secret, sanitize_error_message, sanitize_uri};
use crate::mongo::model::{CollectionInfo, DatabaseInfo};
use crate::uri_util;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetNameError {
    EmptyDatabase,
    DatabaseWhitespaceEdge,
    DatabaseTooLong,
    DatabaseInvalidChar(char),
    EmptyCollection,
    CollectionWhitespaceEdge,
    CollectionInvalidChar(char),
    CollectionSystemPrefix,
    NamespaceTooLong,
}

impl TargetNameError {
    pub fn message(&self, lang: Language) -> String {
        match self {
            TargetNameError::EmptyDatabase => lang
                .t("数据库名不能为空", "Database name cannot be empty")
                .to_string(),
            TargetNameError::DatabaseWhitespaceEdge => lang
                .t(
                    "数据库名不能以空白字符开头或结尾",
                    "Database name cannot start or end with whitespace",
                )
                .to_string(),
            TargetNameError::DatabaseTooLong => lang
                .t(
                    "数据库名长度必须小于 64 字节",
                    "Database name must be fewer than 64 bytes",
                )
                .to_string(),
            TargetNameError::DatabaseInvalidChar(c) => {
                let shown = if *c == ' ' {
                    lang.t("空格", "space").to_string()
                } else if *c == '\0' {
                    "\\0".to_string()
                } else {
                    format!("`{c}`")
                };
                match lang {
                    Language::Zh => format!("数据库名不能包含非法字符：{shown}"),
                    Language::En => {
                        format!("Database name cannot contain invalid character: {shown}")
                    }
                }
            }
            TargetNameError::EmptyCollection => lang
                .t("集合名不能为空", "Collection name cannot be empty")
                .to_string(),
            TargetNameError::CollectionWhitespaceEdge => lang
                .t(
                    "集合名不能以空白字符开头或结尾",
                    "Collection name cannot start or end with whitespace",
                )
                .to_string(),
            TargetNameError::CollectionInvalidChar(c) => {
                let shown = if *c == '\0' {
                    "\\0".to_string()
                } else {
                    format!("`{c}`")
                };
                match lang {
                    Language::Zh => format!("集合名不能包含非法字符：{shown}"),
                    Language::En => {
                        format!("Collection name cannot contain invalid character: {shown}")
                    }
                }
            }
            TargetNameError::CollectionSystemPrefix => lang
                .t(
                    "集合名不能以保留前缀 `system.` 开头",
                    "Collection name cannot start with the reserved `system.` prefix",
                )
                .to_string(),
            TargetNameError::NamespaceTooLong => lang
                .t(
                    "命名空间（数据库名.集合名）长度不能超过 255 字节",
                    "Namespace (`database.collection`) must not exceed 255 bytes",
                )
                .to_string(),
        }
    }
}

impl std::fmt::Display for TargetNameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(Language::En))
    }
}

impl std::error::Error for TargetNameError {}

pub fn validate_database_name(name: &str) -> std::result::Result<(), TargetNameError> {
    if name.is_empty() {
        return Err(TargetNameError::EmptyDatabase);
    }
    if name.trim() != name {
        return Err(TargetNameError::DatabaseWhitespaceEdge);
    }
    if name.len() >= 64 {
        return Err(TargetNameError::DatabaseTooLong);
    }
    const FORBIDDEN: [char; 13] = ['/', '\\', '.', ' ', '"', '$', '*', '<', '>', ':', '|', '?', '\0'];
    if let Some(ch) = name
        .chars()
        .find(|c| FORBIDDEN.contains(c) || c.is_control())
    {
        return Err(TargetNameError::DatabaseInvalidChar(ch));
    }
    Ok(())
}

pub fn validate_collection_name(name: &str) -> std::result::Result<(), TargetNameError> {
    if name.is_empty() {
        return Err(TargetNameError::EmptyCollection);
    }
    if name.trim() != name {
        return Err(TargetNameError::CollectionWhitespaceEdge);
    }
    if name.starts_with("system.") {
        return Err(TargetNameError::CollectionSystemPrefix);
    }
    if let Some(ch) = name.chars().find(|c| *c == '$' || *c == '\0') {
        return Err(TargetNameError::CollectionInvalidChar(ch));
    }
    Ok(())
}

pub fn validate_namespace(
    db_name: &str,
    collection_name: &str,
) -> std::result::Result<(), TargetNameError> {
    validate_database_name(db_name)?;
    validate_collection_name(collection_name)?;
    if db_name.len() + 1 + collection_name.len() > 255 {
        return Err(TargetNameError::NamespaceTooLong);
    }
    Ok(())
}

pub async fn create_collection_with_options(
    client: &Client,
    db_name: &str,
    collection_name: &str,
    options: Option<Document>,
) -> Result<()> {
    validate_namespace(db_name, collection_name)?;
    let db = client.database(db_name);
    match options {
        Some(opts) if !opts.is_empty() => {
            let mut cmd = doc! { "create": collection_name };
            for (k, v) in opts {
                if k == "create" {
                    bail!("createCollection options cannot contain reserved key `create`");
                }
                cmd.insert(k, v);
            }
            db.run_command(cmd).await.map_err(|e| {
                anyhow::anyhow!(
                    "创建集合 `{}.{}` 失败: {}",
                    db_name,
                    collection_name,
                    sanitize_error_message(&e.to_string())
                )
            })?;
        }
        _ => {
            db.create_collection(collection_name).await.map_err(|e| {
                anyhow::anyhow!(
                    "创建集合 `{}.{}` 失败: {}",
                    db_name,
                    collection_name,
                    sanitize_error_message(&e.to_string())
                )
            })?;
        }
    }
    tracing::info!(db = %db_name, coll = %collection_name, "集合创建成功");
    Ok(())
}

#[derive(Clone)]
pub struct MongoSession {
    pub client: Client,
    pub connection_id: String,
    pub connection_name: String,
    pub endpoint_display: String,
    pub default_database: Option<String>,
}

impl std::fmt::Debug for MongoSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MongoSession")
            .field("connection_id", &self.connection_id)
            .field("connection_name", &self.connection_name)
            .field("endpoint_display", &self.endpoint_display)
            .field("default_database", &self.default_database)
            .finish()
    }
}

pub fn build_connection_uri(
    profile: &ConnectionProfile,
    runtime_password: Option<&str>,
) -> Result<String> {
    let effective_pw = runtime_password
        .filter(|s| !s.is_empty())
        .or_else(|| profile.password.as_deref().filter(|s| !s.is_empty()));

    match profile.mode {
        ConnectionMode::HostPort => {
            let host = profile.host.trim();
            if host.is_empty() {
                bail!("主机地址不能为空");
            }
            if host
                .bytes()
                .any(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'@' | b'?' | b'#'))
            {
                bail!("主机地址包含非法字符");
            }
            if profile.port == 0 {
                bail!("端口必须在 1-65535 之间");
            }
            let host_formatted = if host.contains(':') && !host.starts_with('[') {
                format!("[{host}]")
            } else {
                host.to_string()
            };

            let authority = if !profile.username.trim().is_empty() {
                let user = uri_util::percent_encode_raw(profile.username.trim());
                if let Some(pw) = effective_pw {
                    format!(
                        "{}:{}@{}:{}",
                        user,
                        uri_util::percent_encode_raw(pw),
                        host_formatted,
                        profile.port
                    )
                } else {
                    format!("{}@{}:{}", user, host_formatted, profile.port)
                }
            } else {
                format!("{}:{}", host_formatted, profile.port)
            };

            let db_part = profile.default_database.trim();
            let mut query_parts = Vec::new();
            if !profile.username.trim().is_empty() && !profile.auth_source.trim().is_empty() {
                query_parts.push(format!(
                    "authSource={}",
                    uri_util::percent_encode_raw(profile.auth_source.trim())
                ));
            }
            if profile.tls {
                query_parts.push("tls=true".to_string());
            }
            if profile.direct_connection {
                query_parts.push("directConnection=true".to_string());
            }

            let path = if db_part.is_empty() {
                "/".to_string()
            } else {
                format!("/{}", uri_util::percent_encode_raw(db_part))
            };

            let query = if query_parts.is_empty() {
                String::new()
            } else {
                format!("?{}", query_parts.join("&"))
            };

            Ok(format!("mongodb://{authority}{path}{query}"))
        }
        ConnectionMode::Uri => {
            let cleaned = uri_util::clean_uri_input(&profile.uri);
            if cleaned.is_empty() {
                bail!("连接 URI 不能为空");
            }
            if !cleaned.starts_with("mongodb://") && !cleaned.starts_with("mongodb+srv://") {
                bail!("URI 必须以 mongodb:// 或 mongodb+srv:// 开头");
            }
            let final_uri = if let Some(pw) = effective_pw {
                uri_util::inject_password_into_uri(&cleaned, pw)
            } else {
                cleaned
            };
            Ok(final_uri)
        }
    }
}

async fn parse_client_options_with_fallback(
    mode: ConnectionMode,
    uri: &str,
    sanitized_uri: &str,
) -> Result<ClientOptions> {
    match ClientOptions::parse(uri).await {
        Ok(opts) => Ok(opts),
        Err(first_err) => {
            if mode == ConnectionMode::Uri {
                let normalized = uri_util::normalize_mongodb_uri(uri);
                if normalized != uri {
                    if let Ok(opts) = ClientOptions::parse(&normalized).await {
                        tracing::info!(endpoint = %sanitized_uri, "已自动规范化 URI 并成功解析");
                        return Ok(opts);
                    }
                }
            }
            Err(anyhow::anyhow!(
                "解析连接串失败 ({}): {}",
                sanitized_uri,
                sanitize_error_message(&first_err.to_string())
            ))
        }
    }
}

async fn create_client_and_ping(
    profile: &ConnectionProfile,
    runtime_password: Option<&str>,
) -> Result<(Client, String, Option<String>, u128)> {
    let uri = build_connection_uri(profile, runtime_password)?;
    let sanitized_uri = sanitize_uri(&uri);
    let timeout_secs = profile.connect_timeout_secs.clamp(2, 120);
    let effective_pw = runtime_password
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| profile.password.clone().filter(|s| !s.is_empty()))
        .or_else(|| profile.extract_uri_password());
    let sanitize_err = |raw: &str| {
        let s = sanitize_error_message(raw);
        redact_secret(&s, effective_pw.as_deref())
    };

    let mut options = parse_client_options_with_fallback(profile.mode, &uri, &sanitized_uri)
        .await
        .map_err(|e| anyhow::anyhow!("{}", sanitize_err(&e.to_string())))?;

    match profile.mode {
        ConnectionMode::Uri => {
            options
                .connect_timeout
                .get_or_insert(Duration::from_secs(timeout_secs));
            options
                .server_selection_timeout
                .get_or_insert(Duration::from_secs(timeout_secs));
        }
        ConnectionMode::HostPort => {
            options.connect_timeout = Some(Duration::from_secs(timeout_secs));
            options.server_selection_timeout = Some(Duration::from_secs(timeout_secs));
        }
    }
    if options.app_name.is_none() {
        options.app_name = Some("Rumo".to_string());
    }

    let default_database = options.default_database.clone().or_else(|| {
        let trimmed = profile.default_database.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    });

    let client = Client::with_options(options).map_err(|e| {
        anyhow::anyhow!("初始化 MongoDB 客户端失败: {}", sanitize_err(&e.to_string()))
    })?;

    let start = Instant::now();
    let ping_target = default_database.as_deref().unwrap_or("admin");
    let ping_result = client
        .database(ping_target)
        .run_command(doc! { "ping": 1 })
        .await;

    if let Err(primary_err) = ping_result {
        if default_database.is_some() && ping_target != "admin" {
            if let Err(admin_err) = client.database("admin").run_command(doc! { "ping": 1 }).await {
                let err_msg = sanitize_err(&admin_err.to_string());
                let primary_msg = sanitize_err(&primary_err.to_string());
                tracing::warn!(
                    endpoint = %sanitized_uri,
                    default_db = %ping_target,
                    "默认库与 admin ping 均失败"
                );
                bail!(
                    "连接或认证失败 ({}): {}（尝试 admin 库也失败: {}）",
                    profile.display_endpoint(),
                    primary_msg,
                    err_msg
                );
            }
        } else {
            bail!(
                "连接或认证失败 ({}): {}",
                profile.display_endpoint(),
                sanitize_err(&primary_err.to_string())
            );
        }
    }

    let latency_ms = start.elapsed().as_millis();
    Ok((client, profile.display_endpoint(), default_database, latency_ms))
}

pub async fn connect(
    profile: &ConnectionProfile,
    runtime_password: Option<&str>,
) -> Result<MongoSession> {
    tracing::info!(
        connection = %profile.name,
        endpoint = %profile.display_endpoint(),
        "正在连接 MongoDB"
    );
    let (client, endpoint_display, default_database, latency_ms) =
        create_client_and_ping(profile, runtime_password).await?;
    tracing::info!(
        connection = %profile.name,
        endpoint = %endpoint_display,
        latency_ms,
        "MongoDB 连接成功"
    );
    Ok(MongoSession {
        client,
        connection_id: profile.id.clone(),
        connection_name: profile.name.clone(),
        endpoint_display,
        default_database,
    })
}

pub async fn test_connection(
    profile: &ConnectionProfile,
    runtime_password: Option<&str>,
) -> Result<u128> {
    tracing::info!(
        connection = %profile.name,
        endpoint = %profile.display_endpoint(),
        "正在测试 MongoDB 连接"
    );
    let (_, _, _, latency_ms) = create_client_and_ping(profile, runtime_password).await?;
    tracing::info!(
        connection = %profile.name,
        latency_ms,
        "MongoDB 连接测试成功"
    );
    Ok(latency_ms)
}

impl MongoSession {
    pub async fn list_databases(&self) -> Result<Vec<DatabaseInfo>> {
        match self.client.list_databases().await {
            Ok(specs) => {
                let mut dbs: Vec<DatabaseInfo> = specs
                    .into_iter()
                    .map(|spec| DatabaseInfo {
                        name: spec.name,
                        size_on_disk: Some(spec.size_on_disk),
                        empty: spec.empty,
                    })
                    .collect();
                dbs.sort_by_key(|a| a.name.to_lowercase());
                Ok(dbs)
            }
            Err(e) => {
                if let Some(db_name) = &self.default_database {
                    tracing::warn!(
                        db = %db_name,
                        error = %sanitize_error_message(&e.to_string()),
                        "当前账号无 listDatabases 权限，回退展示 URI 默认数据库"
                    );
                    Ok(vec![DatabaseInfo {
                        name: db_name.clone(),
                        size_on_disk: None,
                        empty: false,
                    }])
                } else {
                    Err(anyhow::anyhow!(
                        "获取数据库列表失败: {}",
                        sanitize_error_message(&e.to_string())
                    ))
                }
            }
        }
    }

    pub async fn list_collections(&self, db_name: &str) -> Result<Vec<CollectionInfo>> {
        let db = self.client.database(db_name);
        let mut cursor = db.list_collections().await.map_err(|e| {
            anyhow::anyhow!(
                "获取数据库 `{}` 的集合列表失败: {}",
                db_name,
                sanitize_error_message(&e.to_string())
            )
        })?;

        let mut collections = Vec::new();
        while cursor
            .advance()
            .await
            .with_context(|| format!("读取集合游标失败: {}", db_name))?
        {
            let spec = cursor.deserialize_current()?;
            collections.push(CollectionInfo {
                name: spec.name,
                collection_type: format!("{:?}", spec.collection_type).to_lowercase(),
            });
        }

        collections.sort_by_key(|a| a.name.to_lowercase());
        Ok(collections)
    }

    pub async fn create_collection(&self, db_name: &str, collection_name: &str) -> Result<()> {
        create_collection_with_options(&self.client, db_name, collection_name, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_uri_percent_encodes_special_chars() {
        let profile = ConnectionProfile {
            host: "mongo.local".to_string(),
            port: 27018,
            username: "user@org".to_string(),
            password: Some("p@ss:w/rd!%20%FF".to_string()),
            auth_source: "admin".to_string(),
            default_database: "app#1".to_string(),
            tls: true,
            direct_connection: true,
            ..Default::default()
        };

        let uri = build_connection_uri(&profile, None).unwrap();
        assert_eq!(
            uri,
            "mongodb://user%40org:p%40ss%3Aw%2Frd%21%2520%25FF@mongo.local:27018/app%231?authSource=admin&tls=true&directConnection=true"
        );

        let ipv6 = ConnectionProfile {
            host: "::1".to_string(),
            port: 27017,
            ..Default::default()
        };
        assert_eq!(build_connection_uri(&ipv6, None).unwrap(), "mongodb://[::1]:27017/");
    }

    #[test]
    fn build_uri_injects_runtime_password_for_uri_mode() {
        let profile = ConnectionProfile {
            mode: ConnectionMode::Uri,
            uri: "mongodb://alice@localhost:27017/mydb".to_string(),
            remember_password: false,
            ..Default::default()
        };

        let uri = build_connection_uri(&profile, Some("s3cr3t")).unwrap();
        assert!(uri.contains("alice:s3cr3t@localhost:27017"));
    }

    #[test]
    fn build_uri_preserves_existing_uri_password() {
        let profile = ConnectionProfile {
            mode: ConnectionMode::Uri,
            uri: "mongodb://alice:embedded@localhost:27017/mydb".to_string(),
            remember_password: true,
            ..Default::default()
        };

        let uri = build_connection_uri(&profile, Some("other")).unwrap();
        assert_eq!(uri, "mongodb://alice:embedded@localhost:27017/mydb");
    }

    #[test]
    fn build_uri_rejects_invalid_scheme() {
        let profile = ConnectionProfile {
            mode: ConnectionMode::Uri,
            uri: "http://localhost:27017".to_string(),
            ..Default::default()
        };
        assert!(build_connection_uri(&profile, None).is_err());
    }

    #[tokio::test]
    async fn parse_fallback_accepts_unescaped_password_and_missing_slash() {
        let raw = "mongodb://alice:p@ss#1?2/3:4@127.0.0.1:27017/mydb?authSource=admin";
        let sanitized = sanitize_uri(raw);
        let opts = parse_client_options_with_fallback(ConnectionMode::Uri, raw, &sanitized)
            .await
            .expect("normalized URI should be accepted by ClientOptions::parse");
        assert_eq!(opts.default_database.as_deref(), Some("mydb"));

        let no_slash = "mongodb://user:pass@127.0.0.1:27017?authSource=admin";
        let sanitized2 = sanitize_uri(no_slash);
        parse_client_options_with_fallback(ConnectionMode::Uri, no_slash, &sanitized2)
            .await
            .expect("URI without `/` should parse after normalization");
    }

    #[test]
    fn validates_database_collection_and_namespace_names() {
        assert!(validate_database_name("shop_db").is_ok());
        assert!(validate_database_name("app-2026").is_ok());
        assert_eq!(validate_database_name(""), Err(TargetNameError::EmptyDatabase));
        assert_eq!(
            validate_database_name(" shop"),
            Err(TargetNameError::DatabaseWhitespaceEdge)
        );
        assert_eq!(
            validate_database_name(&"a".repeat(64)),
            Err(TargetNameError::DatabaseTooLong)
        );
        assert!(validate_database_name(&"a".repeat(63)).is_ok());
        for bad in ["a.b", "a/b", "a\\b", "a b", "a$b", "a:b", "a?b", "a\"b"] {
            assert!(
                matches!(validate_database_name(bad), Err(TargetNameError::DatabaseInvalidChar(_))),
                "expected invalid char error for `{bad}`"
            );
        }

        assert!(validate_collection_name("users").is_ok());
        assert!(validate_collection_name("audit.logs").is_ok());
        assert_eq!(
            validate_collection_name(""),
            Err(TargetNameError::EmptyCollection)
        );
        assert_eq!(
            validate_collection_name("users "),
            Err(TargetNameError::CollectionWhitespaceEdge)
        );
        assert_eq!(
            validate_collection_name("system.users"),
            Err(TargetNameError::CollectionSystemPrefix)
        );
        assert_eq!(
            validate_collection_name("bad$coll"),
            Err(TargetNameError::CollectionInvalidChar('$'))
        );

        let long_coll = "c".repeat(250);
        assert_eq!(
            validate_namespace("shopdb", &long_coll),
            Err(TargetNameError::NamespaceTooLong)
        );
        assert!(validate_namespace("shop", &"c".repeat(250)).is_ok());
    }
}

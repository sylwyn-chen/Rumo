use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::i18n::LanguagePreference;
use crate::logging::sanitize_uri;
use crate::uri_util;

pub const DEFAULT_PORT: u16 = 27017;
pub const DEFAULT_LIMIT: i64 = 50;
pub const DEFAULT_TIMEOUT_SECS: u64 = 8;
pub const DEFAULT_MCP_PORT: u16 = 27080;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ConnectionMode {
    #[default]
    HostPort,
    Uri,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub fn resolve(self, system_dark: bool) -> ThemeMode {
        match self {
            ThemePreference::System => {
                if system_dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                }
            }
            ThemePreference::Light => ThemeMode::Light,
            ThemePreference::Dark => ThemeMode::Dark,
        }
    }

    pub fn next(self) -> Self {
        match self {
            ThemePreference::System => ThemePreference::Light,
            ThemePreference::Light => ThemePreference::Dark,
            ThemePreference::Dark => ThemePreference::System,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub mode: ConnectionMode,
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default = "default_true")]
    pub remember_password: bool,
    #[serde(default = "default_auth_source")]
    pub auth_source: String,
    #[serde(default)]
    pub default_database: String,
    #[serde(default)]
    pub uri: String,
    #[serde(default)]
    pub tls: bool,
    #[serde(default)]
    pub direct_connection: bool,
    #[serde(default = "default_timeout")]
    pub connect_timeout_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<DateTime<Utc>>,
}

fn default_host() -> String {
    "127.0.0.1".to_string()
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

fn default_true() -> bool {
    true
}

fn default_auth_source() -> String {
    "admin".to_string()
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

fn default_limit() -> i64 {
    DEFAULT_LIMIT
}

fn default_mcp_port() -> u16 {
    DEFAULT_MCP_PORT
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", content = "databases")]
pub enum McpDatabaseScope {
    #[default]
    All,
    Selected(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConnectionScope {
    pub connection_id: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub allow_write: bool,
    #[serde(default)]
    pub databases: McpDatabaseScope,
}

impl McpConnectionScope {
    pub fn allows_any_database(&self) -> bool {
        if !self.enabled {
            return false;
        }
        match &self.databases {
            McpDatabaseScope::All => true,
            McpDatabaseScope::Selected(dbs) => !dbs.is_empty(),
        }
    }

    pub fn allows_database(&self, database: &str) -> bool {
        if !self.enabled {
            return false;
        }
        match &self.databases {
            McpDatabaseScope::All => true,
            McpDatabaseScope::Selected(dbs) => dbs.iter().any(|d| d == database),
        }
    }

    pub fn allows_write(&self) -> bool {
        self.allows_any_database() && self.allow_write
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    #[serde(default)]
    pub scopes: Vec<McpConnectionScope>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_MCP_PORT,
            scopes: Vec::new(),
        }
    }
}

impl McpConfig {
    pub fn effective_port(&self) -> u16 {
        if self.port == 0 {
            DEFAULT_MCP_PORT
        } else {
            self.port
        }
    }

    pub fn endpoint_url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.effective_port())
    }

    pub fn scope_for(&self, connection_id: &str) -> Option<&McpConnectionScope> {
        self.scopes
            .iter()
            .find(|s| s.connection_id == connection_id)
    }

    pub fn ensure_scope_mut(&mut self, connection_id: &str) -> &mut McpConnectionScope {
        if let Some(pos) = self
            .scopes
            .iter()
            .position(|s| s.connection_id == connection_id)
        {
            return &mut self.scopes[pos];
        }
        self.scopes.push(McpConnectionScope {
            connection_id: connection_id.to_string(),
            enabled: false,
            allow_write: false,
            databases: McpDatabaseScope::All,
        });
        self.scopes.last_mut().unwrap()
    }

    pub fn is_connection_enabled(&self, connection_id: &str) -> bool {
        self.scope_for(connection_id)
            .is_some_and(McpConnectionScope::allows_any_database)
    }

    pub fn is_connection_writable(&self, connection_id: &str) -> bool {
        self.scope_for(connection_id)
            .is_some_and(McpConnectionScope::allows_write)
    }

    pub fn set_connection_allow_write(&mut self, connection_id: &str, allow_write: bool) {
        let scope = self.ensure_scope_mut(connection_id);
        scope.allow_write = allow_write;
    }

    pub fn is_database_allowed(&self, connection_id: &str, database: &str) -> bool {
        self.scope_for(connection_id)
            .is_some_and(|s| s.allows_database(database))
    }

    pub fn set_connection_enabled(&mut self, connection_id: &str, enabled: bool) {
        let scope = self.ensure_scope_mut(connection_id);
        scope.enabled = enabled;
        if !enabled {
            scope.allow_write = false;
        } else if matches!(&scope.databases, McpDatabaseScope::Selected(dbs) if dbs.is_empty()) {
            scope.databases = McpDatabaseScope::All;
        }
    }

    pub fn set_all_databases(&mut self, connection_id: &str) {
        let scope = self.ensure_scope_mut(connection_id);
        scope.enabled = true;
        scope.databases = McpDatabaseScope::All;
    }

    pub fn toggle_database(
        &mut self,
        connection_id: &str,
        database: &str,
        known_databases: &[String],
        promote_all_if_complete: bool,
    ) {
        let scope = self.ensure_scope_mut(connection_id);
        if !scope.enabled {
            scope.enabled = true;
            if promote_all_if_complete
                && known_databases.len() == 1
                && known_databases[0] == database
            {
                scope.databases = McpDatabaseScope::All;
            } else {
                scope.databases = McpDatabaseScope::Selected(vec![database.to_string()]);
            }
            return;
        }
        match &mut scope.databases {
            McpDatabaseScope::All => {
                let mut selected: Vec<String> = known_databases
                    .iter()
                    .filter(|d| d.as_str() != database)
                    .cloned()
                    .collect();
                selected.sort();
                selected.dedup();
                if selected.is_empty() {
                    scope.enabled = false;
                    scope.allow_write = false;
                    scope.databases = McpDatabaseScope::Selected(Vec::new());
                } else {
                    scope.databases = McpDatabaseScope::Selected(selected);
                }
            }
            McpDatabaseScope::Selected(dbs) => {
                if let Some(pos) = dbs.iter().position(|d| d == database) {
                    dbs.remove(pos);
                    if dbs.is_empty() {
                        scope.enabled = false;
                        scope.allow_write = false;
                    }
                } else {
                    dbs.push(database.to_string());
                    dbs.sort();
                    dbs.dedup();
                    if promote_all_if_complete
                        && !known_databases.is_empty()
                        && known_databases
                            .iter()
                            .all(|k| dbs.iter().any(|sel| sel == k))
                    {
                        scope.databases = McpDatabaseScope::All;
                    }
                }
            }
        }
    }

    pub fn enabled_connection_count(&self, profiles: &[ConnectionProfile]) -> usize {
        profiles
            .iter()
            .filter(|p| self.is_connection_enabled(&p.id))
            .count()
    }

    pub fn writable_connection_count(&self, profiles: &[ConnectionProfile]) -> usize {
        profiles
            .iter()
            .filter(|p| self.is_connection_writable(&p.id))
            .count()
    }

    pub fn prune_stale_scopes(&mut self, profiles: &[ConnectionProfile]) {
        self.scopes
            .retain(|s| profiles.iter().any(|p| p.id == s.connection_id));
    }
}

impl Default for ConnectionProfile {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "本地 MongoDB".to_string(),
            mode: ConnectionMode::HostPort,
            host: default_host(),
            port: DEFAULT_PORT,
            username: String::new(),
            password: None,
            remember_password: true,
            auth_source: default_auth_source(),
            default_database: String::new(),
            uri: String::new(),
            tls: false,
            direct_connection: false,
            connect_timeout_secs: DEFAULT_TIMEOUT_SECS,
            last_used_at: None,
        }
    }
}

impl fmt::Debug for ConnectionProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionProfile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("mode", &self.mode)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field(
                "password",
                &self.password.as_ref().map(|_| "[REDACTED]"),
            )
            .field("remember_password", &self.remember_password)
            .field("auth_source", &self.auth_source)
            .field("default_database", &self.default_database)
            .field("uri", &sanitize_uri(&self.uri))
            .field("tls", &self.tls)
            .field("direct_connection", &self.direct_connection)
            .field("connect_timeout_secs", &self.connect_timeout_secs)
            .field("last_used_at", &self.last_used_at)
            .finish()
    }
}

impl ConnectionProfile {
    pub fn display_endpoint(&self) -> String {
        match self.mode {
            ConnectionMode::HostPort => {
                if self.default_database.trim().is_empty() {
                    format!("{}:{}", self.host.trim(), self.port)
                } else {
                    format!(
                        "{}:{}/{}",
                        self.host.trim(),
                        self.port,
                        self.default_database.trim()
                    )
                }
            }
            ConnectionMode::Uri => sanitize_uri(&self.uri),
        }
    }

    pub fn prepare_for_persistence(&self) -> Self {
        let mut cloned = self.clone();
        if !cloned.remember_password {
            cloned.password = None;
            cloned.uri = strip_password_from_uri(&cloned.uri);
        }
        cloned
    }

    pub fn needs_password_prompt(&self, session_password: Option<&str>) -> bool {
        if session_password.is_some_and(|p| !p.is_empty()) {
            return false;
        }
        if self.password.as_deref().is_some_and(|p| !p.is_empty()) {
            return false;
        }
        match self.mode {
            ConnectionMode::HostPort => !self.username.trim().is_empty() && !self.remember_password,
            ConnectionMode::Uri => {
                if self.remember_password {
                    return false;
                }
                let cleaned = uri_util::clean_uri_input(&self.uri);
                if let Some(parts) = uri_util::split_mongodb_uri(&cleaned) {
                    parts.username.is_some_and(|u| !u.is_empty()) && parts.password.is_none()
                } else {
                    false
                }
            }
        }
    }

    pub fn extract_uri_password(&self) -> Option<String> {
        uri_util::extract_uri_password(&self.uri)
    }

    pub fn connection_params_equal(&self, other: &Self) -> bool {
        self.mode == other.mode
            && self.host.trim() == other.host.trim()
            && self.port == other.port
            && self.username.trim() == other.username.trim()
            && self.password == other.password
            && self.auth_source.trim() == other.auth_source.trim()
            && self.default_database.trim() == other.default_database.trim()
            && self.uri.trim() == other.uri.trim()
            && self.tls == other.tls
            && self.direct_connection == other.direct_connection
            && self.connect_timeout_secs == other.connect_timeout_secs
    }

    pub fn uri_has_password(&self) -> bool {
        self.extract_uri_password().is_some()
    }
}

pub fn strip_password_from_uri(uri: &str) -> String {
    uri_util::strip_password_from_uri(uri)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub connections: Vec<ConnectionProfile>,
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default)]
    pub language: LanguagePreference,
    #[serde(default = "default_limit")]
    pub default_limit: i64,
    #[serde(default)]
    pub mcp: McpConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            connections: Vec::new(),
            theme: ThemePreference::System,
            language: LanguagePreference::System,
            default_limit: DEFAULT_LIMIT,
            mcp: McpConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn sort_connections_by_recent(&mut self) {
        sort_connections_by_recent(&mut self.connections);
    }
}

pub fn sort_connections_by_recent(conns: &mut [ConnectionProfile]) {
    conns.sort_by(|a, b| {
        b.last_used_at
            .cmp(&a.last_used_at)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

#[derive(Debug, Clone)]
pub struct ConfigStore {
    path: PathBuf,
}

impl ConfigStore {
    pub fn new() -> Result<Self> {
        let proj = ProjectDirs::from("io", "rumo", "rumo")
            .context("无法定位系统配置目录")?;
        Ok(Self {
            path: proj.config_dir().join("connections.json"),
        })
    }

    #[cfg(test)]
    pub fn with_path(path: PathBuf) -> Self {
        Self { path }
    }

    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn backup_corrupted_file(&self) -> Option<PathBuf> {
        if !self.path.exists() {
            return None;
        }
        let ts = Utc::now().format("%Y%m%d-%H%M%S");
        let backup = self
            .path
            .with_file_name(format!("connections.json.corrupt.{ts}"));
        match fs::copy(&self.path, &backup) {
            Ok(_) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&backup, fs::Permissions::from_mode(0o600));
                }
                Some(backup)
            }
            Err(e) => {
                tracing::warn!(error = %e, "Failed to back up unreadable config file");
                None
            }
        }
    }

    pub fn load(&self) -> Result<AppConfig> {
        if !self.path.exists() {
            return Ok(AppConfig::default());
        }
        let raw = fs::read_to_string(&self.path)
            .with_context(|| format!("读取配置文件失败: {}", self.path.display()))?;
        let mut config: AppConfig = serde_json::from_str(&raw)
            .with_context(|| format!("解析配置文件失败: {}", self.path.display()))?;
        if config.default_limit <= 0 {
            config.default_limit = DEFAULT_LIMIT;
        }
        if config.mcp.port == 0 {
            config.mcp.port = DEFAULT_MCP_PORT;
        }
        config.sort_connections_by_recent();
        Ok(config)
    }

    pub fn save(&self, config: &AppConfig) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建配置目录失败: {}", parent.display()))?;
        }

        let mut mcp = config.mcp.clone();
        if mcp.port == 0 {
            mcp.port = DEFAULT_MCP_PORT;
        }
        mcp.prune_stale_scopes(&config.connections);

        let sanitized_config = AppConfig {
            connections: config
                .connections
                .iter()
                .map(ConnectionProfile::prepare_for_persistence)
                .collect(),
            theme: config.theme,
            language: config.language,
            default_limit: if config.default_limit > 0 {
                config.default_limit
            } else {
                DEFAULT_LIMIT
            },
            mcp,
        };

        let json = serde_json::to_string_pretty(&sanitized_config)
            .context("序列化配置失败")?;
        write_file_atomic_private(&self.path, json.as_bytes())
            .with_context(|| format!("写入配置文件失败: {}", self.path.display()))?;

        Ok(())
    }
}

fn write_file_atomic_private(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("connections.json");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", Uuid::new_v4()));

    let write_res = (|| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp_path)
            .with_context(|| format!("创建临时配置文件失败: {}", tmp_path.display()))?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
        }

        fs::rename(&tmp_path, path)
            .with_context(|| format!("原子替换配置文件失败: {}", path.display()))?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use tempfile::tempdir;

    #[test]
    fn round_trip_with_remember_password_true_and_0600() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("connections.json");
        let store = ConfigStore::with_path(path.clone());

        let profile = ConnectionProfile {
            name: "测试库".to_string(),
            username: "dev".to_string(),
            password: Some("s3cr3t!".to_string()),
            remember_password: true,
            ..Default::default()
        };

        let config = AppConfig {
            connections: vec![profile],
            theme: ThemePreference::Dark,
            language: LanguagePreference::En,
            default_limit: 100,
            mcp: McpConfig::default(),
        };

        store.save(&config).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let loaded = store.load().unwrap();
        assert_eq!(loaded.theme, ThemePreference::Dark);
        assert_eq!(loaded.language, LanguagePreference::En);
        assert_eq!(loaded.default_limit, 100);
        assert_eq!(loaded.connections.len(), 1);
        assert_eq!(loaded.connections[0].password.as_deref(), Some("s3cr3t!"));
    }

    #[test]
    fn load_ignores_legacy_editor_mode_field() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("connections.json");
        fs::write(
            &path,
            r#"{
                "connections": [],
                "theme": "Dark",
                "language": "Zh",
                "default_limit": 50,
                "editor_mode": "SidePanel"
            }"#,
        )
        .unwrap();

        let store = ConfigStore::with_path(path);
        let loaded = store.load().unwrap();
        assert_eq!(loaded.theme, ThemePreference::Dark);
        assert_eq!(loaded.language, LanguagePreference::Zh);
        assert_eq!(loaded.default_limit, 50);
    }

    #[test]
    fn strip_secrets_when_remember_password_false() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("connections.json");
        let store = ConfigStore::with_path(path.clone());

        let p1 = ConnectionProfile {
            name: "主机模式".to_string(),
            username: "admin".to_string(),
            password: Some("super_secret_pw".to_string()),
            remember_password: false,
            ..Default::default()
        };

        let p2 = ConnectionProfile {
            name: "URI模式".to_string(),
            mode: ConnectionMode::Uri,
            uri: "mongodb://alice:uri_secret_pw@127.0.0.1:27017/mydb?authSource=admin".to_string(),
            remember_password: false,
            ..Default::default()
        };

        let config = AppConfig {
            connections: vec![p1, p2],
            ..AppConfig::default()
        };

        store.save(&config).unwrap();

        let disk_content = fs::read_to_string(&path).unwrap();
        assert!(!disk_content.contains("super_secret_pw"));
        assert!(!disk_content.contains("uri_secret_pw"));
        assert!(disk_content.contains("alice@127.0.0.1:27017"));
    }

    #[test]
    fn debug_impl_redacts_password_and_uri() {
        let p = ConnectionProfile {
            password: Some("top_secret_value".to_string()),
            uri: "mongodb://user:uri_pw_value@localhost:27017/test".to_string(),
            ..Default::default()
        };
        let dbg = format!("{:?}", p);
        assert!(!dbg.contains("top_secret_value"));
        assert!(!dbg.contains("uri_pw_value"));
        assert!(dbg.contains("[REDACTED]"));
        assert!(dbg.contains("user:***@localhost:27017"));
    }

    #[test]
    fn sort_connections_by_recent_order() {
        let now = Utc::now();
        let a = ConnectionProfile {
            name: "B_unused".to_string(),
            last_used_at: None,
            ..Default::default()
        };

        let b = ConnectionProfile {
            name: "A_unused".to_string(),
            last_used_at: None,
            ..Default::default()
        };

        let c = ConnectionProfile {
            name: "Older".to_string(),
            last_used_at: Some(now - Duration::hours(2)),
            ..Default::default()
        };

        let d = ConnectionProfile {
            name: "Newest".to_string(),
            last_used_at: Some(now),
            ..Default::default()
        };

        let mut list = vec![a, c, b, d];
        sort_connections_by_recent(&mut list);
        let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["Newest", "Older", "A_unused", "B_unused"]);
    }

    #[test]
    fn mcp_config_round_trip_and_database_scope_toggling() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("connections.json");
        let store = ConfigStore::with_path(path);

        let conn = ConnectionProfile {
            id: "conn-1".to_string(),
            name: "Dev Mongo".to_string(),
            ..Default::default()
        };

        let mut mcp = McpConfig {
            enabled: true,
            port: 27099,
            scopes: Vec::new(),
        };
        mcp.set_connection_enabled("conn-1", true);
        assert!(mcp.is_connection_enabled("conn-1"));
        assert!(!mcp.is_connection_writable("conn-1"));
        assert!(mcp.is_database_allowed("conn-1", "app"));
        assert!(mcp.is_database_allowed("conn-1", "analytics"));

        mcp.set_connection_allow_write("conn-1", true);
        assert!(mcp.is_connection_writable("conn-1"));

        let known = vec![
            "app".to_string(),
            "analytics".to_string(),
            "logs".to_string(),
        ];
        mcp.toggle_database("conn-1", "analytics", &known, true);
        assert!(mcp.is_database_allowed("conn-1", "app"));
        assert!(mcp.is_database_allowed("conn-1", "logs"));
        assert!(!mcp.is_database_allowed("conn-1", "analytics"));
        assert!(matches!(
            mcp.scope_for("conn-1").unwrap().databases,
            McpDatabaseScope::Selected(_)
        ));

        mcp.toggle_database("conn-1", "analytics", &known, true);
        assert!(matches!(
            mcp.scope_for("conn-1").unwrap().databases,
            McpDatabaseScope::All
        ));
        mcp.toggle_database("conn-1", "analytics", &known, true);

        mcp.set_connection_enabled("deleted-conn", true);

        let config = AppConfig {
            connections: vec![conn],
            mcp,
            ..AppConfig::default()
        };
        store.save(&config).unwrap();

        let loaded = store.load().unwrap();
        assert!(loaded.mcp.enabled);
        assert_eq!(loaded.mcp.port, 27099);
        assert_eq!(loaded.mcp.scopes.len(), 1);
        assert!(loaded.mcp.is_connection_writable("conn-1"));
        assert!(loaded.mcp.is_database_allowed("conn-1", "app"));
        assert!(!loaded.mcp.is_database_allowed("conn-1", "analytics"));
    }
}

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use egui::{
    pos2, vec2, Align2, CentralPanel, Color32, ColorImage, CursorIcon, Frame, IconData, Key,
    Margin, Modifiers, Rect, RichText, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions,
    Ui,
};
use tokio::runtime::Runtime;

use crate::config::{
    sort_entries_chronological, AppConfig, ConfigStore, ConnectionProfile, ExecutionLogEntry,
    ExecutionLogStore, ExecutionSource, ThemeMode, ThemePreference,
};
use crate::i18n::Language;
use crate::logging::{sanitize_error_message, sanitize_shell_statement};
use crate::mcp::{
    build_client_config_json_for_port, start_local_server, McpRuntimeSnapshot, McpServerHandle,
    McpSharedState,
};
use crate::mongo::filter_builder::merge_condition_into_script;
use crate::mongo::transfer::{
    export_collection, import_collection, ExportReport, ImportReport, TransferProgress,
};
use crate::mongo::{
    connect, default_find_statement, delete_document, describe_document_update_statement,
    execute_shell_query, extract_collection_target, extract_query_result_count,
    format_create_collection_statement, format_delete_one_statement, format_insert_one_statement,
    insert_document, inspect_shell_statement, sample_collection_schema, test_connection,
    update_document_safely, CollectionInfo, CollectionSchema, DatabaseInfo, DocumentUpdateOutcome,
    MongoSession, QueryResult, ShellQueryRequest,
};
use crate::ui::confirm_dialog::{render_confirm_dialog, ConfirmAction, ConfirmOutcome};
use crate::ui::connection_dialog::{
    render_connection_dialog, ConnectionDialogAction, ConnectionDialogState, TestStatus,
};
use crate::ui::create_dialog::{render_create_dialog, CreateDialogAction, CreateDialogState};
use crate::ui::document_editor::{
    render_document_editor, DocumentEditorAction, DocumentEditorState,
};
use crate::ui::error_dialog::{render_query_error_dialog, QueryErrorDialogState};
use crate::ui::execution_log_dialog::{
    render_execution_log_window, ExecutionLogAction, ExecutionLogWindowState,
};
use crate::ui::mcp_dialog::{render_mcp_dialog, McpDialogAction, McpDialogState};
use crate::ui::query_bar::{
    render_query_bar, QueryFormState, QUERY_PANE_AUTO_MAX_H, QUERY_PANE_MIN_H,
};
use crate::ui::result_view::{render_result_view, ResultAction, ResultViewMode};
use crate::ui::sidebar::{render_sidebar, ConnectedServer, SidebarAction};
use crate::ui::status_bar::render_status_bar;
use crate::ui::theme::{
    apply_theme, border_color, canvas_bg, chrome_bg, hover_overlay, muted_text_color, robo_green,
    style_context_menu, tab_bar_bg, text_color,
};
use crate::ui::toolbar::{render_toolbar, McpToolbarStatus};
use crate::ui::transfer_dialog::{
    render_transfer_dialog, TransferDialogAction, TransferDialogState,
};

pub struct QueryTab {
    pub id: u64,
    pub connection_id: String,
    pub connection_name: String,
    pub database: String,
    pub collection: String,
    pub query_form: QueryFormState,
    pub query_pane_height: f32,
    pub query_height_manual: bool,
    pub last_auto_query_h: f32,
    pub result_view_mode: ResultViewMode,
    pub query_result: Option<QueryResult>,
    pub selected_doc_index: Option<usize>,
    pub selected_tree_path: Option<String>,
    pub tree_expanded_nodes: HashSet<String>,
    pub active_query_req: u64,
    pub is_loading: bool,
    pub loading_text: String,
}

enum WorkerEvent {
    TestConnectionDone {
        request_id: u64,
        result: Result<u128, String>,
    },
    Connected {
        request_id: u64,
        profile_id: String,
        result: Result<MongoSession, String>,
    },
    DatabasesLoaded {
        connection_id: String,
        request_id: u64,
        result: Result<Vec<DatabaseInfo>, String>,
    },
    CollectionsLoaded {
        connection_id: String,
        request_id: u64,
        database: String,
        result: Result<Vec<CollectionInfo>, String>,
    },
    CollectionCreated {
        request_id: u64,
        connection_id: String,
        database: String,
        collection: String,
        created_database: bool,
        result: Result<(), String>,
        log_entry: Option<ExecutionLogEntry>,
    },
    QueryFinished {
        tab_id: u64,
        request_id: u64,
        result: Result<QueryResult, String>,
        log_entry: Option<ExecutionLogEntry>,
    },
    DocumentSaved {
        editor_session_id: u64,
        tab_id: Option<u64>,
        connection_id: String,
        database: String,
        collection: String,
        notice: String,
        result: Result<(), String>,
        refresh_tab: bool,
        log_entry: Option<ExecutionLogEntry>,
    },
    DocumentDeleted {
        tab_id: u64,
        notice: String,
        result: Result<(), String>,
        log_entry: Option<ExecutionLogEntry>,
    },
    SchemaSampled {
        request_id: u64,
        connection_id: String,
        database: String,
        collection: String,
        result: Result<CollectionSchema, String>,
    },
    TransferProgress {
        request_id: u64,
        progress: TransferProgress,
    },
    ExportFinished {
        request_id: u64,
        result: Result<ExportReport, String>,
    },
    ImportFinished {
        request_id: u64,
        connection_id: String,
        database: String,
        collection: String,
        result: Result<ImportReport, String>,
    },
    McpDatabasesLoaded {
        request_id: u64,
        connection_id: String,
        result: Result<Vec<String>, String>,
    },
    McpLogEntry(ExecutionLogEntry),
}

pub struct RumoApp {
    rt: Runtime,
    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
    config_store: ConfigStore,
    config: AppConfig,
    system_lang: Language,
    applied_theme: Option<ThemeMode>,
    applied_window_theme: Option<ThemePreference>,
    last_window_title: String,
    app_icon: Arc<IconData>,
    logo_texture: TextureHandle,
    session_passwords: HashMap<String, String>,

    servers: Vec<ConnectedServer>,
    selected_server_id: Option<String>,
    selected_collection: Option<(String, String, String)>,
    sidebar_focused: bool,
    sidebar_filter: String,

    tabs: Vec<QueryTab>,
    active_tab_index: Option<usize>,
    next_tab_id: u64,

    request_seq: u64,
    active_connect_req: u64,
    active_connect_profile_id: Option<String>,
    is_connecting: bool,
    connecting_label: String,
    status_notice: Option<String>,
    global_error: Option<String>,

    conn_dialog: ConnectionDialogState,
    create_dialog: CreateDialogState,
    doc_editor: DocumentEditorState,
    confirm_action: Option<ConfirmAction>,
    transfer_dialog: TransferDialogState,
    query_error_dialog: QueryErrorDialogState,

    execution_log_store: ExecutionLogStore,
    execution_logs: Vec<ExecutionLogEntry>,
    next_log_seq: u64,
    execution_log_window: ExecutionLogWindowState,

    mcp_dialog: McpDialogState,
    mcp_state: Arc<McpSharedState>,
    mcp_server: Option<McpServerHandle>,
    mcp_error: Option<String>,
    mcp_db_req_ids: HashMap<String, u64>,

    schema_cache: HashMap<(String, String, String), CollectionSchema>,
    schema_loading: HashSet<(String, String, String)>,
    schema_req_ids: HashMap<(String, String, String), u64>,
}

impl RumoApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        system_lang: Language,
        app_icon: Arc<IconData>,
    ) -> Self {
        let config_store = ConfigStore::new().unwrap_or_else(|e| {
            tracing::error!(error = %e, "Failed to locate OS config directory");
            panic!("Failed to initialize config store: {e}");
        });
        let mut initial_global_error: Option<String> = None;
        let config = match config_store.load() {
            Ok(cfg) => cfg,
            Err(e) => {
                tracing::warn!(error = %e, "Failed to load config file, backing up and using defaults");
                let backup_note = config_store
                    .backup_corrupted_file()
                    .map(|p| format!("（已备份至 {}）", p.display()))
                    .unwrap_or_default();
                initial_global_error = Some(sanitize_error_message(&format!(
                    "加载配置文件失败，已使用默认配置{backup_note}: {e}"
                )));
                AppConfig::default()
            }
        };
        let execution_log_store = ExecutionLogStore::from_config_path(config_store.path());
        let execution_logs = execution_log_store.load_all().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "Failed to load execution logs, starting empty");
            Vec::new()
        });
        let next_log_seq = execution_logs.iter().map(|e| e.seq).max().unwrap_or(0) + 1;

        let sys_dark = matches!(cc.egui_ctx.system_theme(), Some(egui::Theme::Dark));
        let initial_theme = config.theme.resolve(sys_dark);
        apply_theme(&cc.egui_ctx, initial_theme);

        let logo_img = ColorImage::from_rgba_unmultiplied(
            [app_icon.width as usize, app_icon.height as usize],
            &app_icon.rgba,
        );
        let logo_texture =
            cc.egui_ctx
                .load_texture("rumo_welcome_logo", logo_img, TextureOptions::LINEAR);

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("Failed to initialize Tokio runtime");

        let (tx, rx) = mpsc::channel();

        let mcp_initial_snapshot = if config.mcp.enabled {
            McpRuntimeSnapshot {
                scopes: config.mcp.scopes.clone(),
                profiles: config
                    .connections
                    .iter()
                    .filter(|p| config.mcp.is_connection_enabled(&p.id))
                    .cloned()
                    .collect(),
                session_passwords: HashMap::new(),
            }
        } else {
            McpRuntimeSnapshot::default()
        };
        let tx_mcp_log = tx.clone();
        let ctx_mcp_log = cc.egui_ctx.clone();
        let mcp_state = Arc::new(McpSharedState::new(
            mcp_initial_snapshot,
            Arc::new(move |entry| {
                let _ = tx_mcp_log.send(WorkerEvent::McpLogEntry(entry));
                ctx_mcp_log.request_repaint();
            }),
        ));

        let mut app = Self {
            rt,
            tx,
            rx,
            config_store,
            config,
            system_lang,
            applied_theme: Some(initial_theme),
            applied_window_theme: None,
            last_window_title: String::new(),
            app_icon,
            logo_texture,
            session_passwords: HashMap::new(),
            servers: Vec::new(),
            selected_server_id: None,
            selected_collection: None,
            sidebar_focused: false,
            sidebar_filter: String::new(),
            tabs: Vec::new(),
            active_tab_index: None,
            next_tab_id: 1,
            request_seq: 0,
            active_connect_req: 0,
            active_connect_profile_id: None,
            is_connecting: false,
            connecting_label: String::new(),
            status_notice: None,
            global_error: initial_global_error,
            conn_dialog: ConnectionDialogState::default(),
            create_dialog: CreateDialogState::default(),
            doc_editor: DocumentEditorState::default(),
            confirm_action: None,
            transfer_dialog: TransferDialogState::default(),
            query_error_dialog: QueryErrorDialogState::default(),
            execution_log_store,
            execution_logs,
            next_log_seq,
            execution_log_window: ExecutionLogWindowState::default(),
            mcp_dialog: McpDialogState::default(),
            mcp_state,
            mcp_server: None,
            mcp_error: None,
            mcp_db_req_ids: HashMap::new(),
            schema_cache: HashMap::new(),
            schema_loading: HashSet::new(),
            schema_req_ids: HashMap::new(),
        };

        if app.config.mcp.enabled {
            app.start_mcp_server();
        }

        if app.config.connections.is_empty() {
            let lang = app.current_lang();
            app.conn_dialog
                .open_with(&app.config.connections, &app.session_passwords, lang);
        }

        app
    }

    fn current_lang(&self) -> Language {
        self.config.language.resolve(self.system_lang)
    }

    fn sync_theme(&mut self, ctx: &egui::Context) -> ThemeMode {
        if self.applied_window_theme != Some(self.config.theme) {
            let sys_theme = match self.config.theme {
                ThemePreference::System => egui::SystemTheme::SystemDefault,
                ThemePreference::Light => egui::SystemTheme::Light,
                ThemePreference::Dark => egui::SystemTheme::Dark,
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(sys_theme));
            self.applied_window_theme = Some(self.config.theme);
        }
        let sys_dark = matches!(ctx.system_theme(), Some(egui::Theme::Dark));
        let resolved = self.config.theme.resolve(sys_dark);
        if self.applied_theme != Some(resolved) {
            apply_theme(ctx, resolved);
            self.applied_theme = Some(resolved);
        }
        resolved
    }

    fn sync_window_title(&mut self, ctx: &egui::Context, lang: Language) {
        let title = if let Some(tab) = self.active_tab() {
            format!(
                "{} — {} ({}) — Rumo",
                tab.collection, tab.database, tab.connection_name
            )
        } else if let Some(srv) = self
            .selected_server_id
            .as_deref()
            .and_then(|id| self.find_server(id))
        {
            format!("{} — Rumo", srv.session.connection_name)
        } else {
            lang.t("Rumo — MongoDB 客户端", "Rumo — MongoDB Client")
                .to_string()
        };
        if title != self.last_window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_window_title = title;
        }
    }

    fn next_req_id(&mut self) -> u64 {
        self.request_seq += 1;
        self.request_seq
    }

    fn save_config(&mut self) {
        self.config.sort_connections_by_recent();
        self.config.mcp.prune_stale_scopes(&self.config.connections);
        self.sync_mcp_snapshot();
        if let Err(e) = self.config_store.save(&self.config) {
            self.global_error = Some(format!("Save config failed: {e}"));
            tracing::error!(error = %e, "Failed to save config file");
        }
    }

    fn build_mcp_snapshot(&self) -> McpRuntimeSnapshot {
        if !self.config.mcp.enabled {
            return McpRuntimeSnapshot::default();
        }
        let enabled_ids: HashSet<&str> = self
            .config
            .connections
            .iter()
            .filter(|p| self.config.mcp.is_connection_enabled(&p.id))
            .map(|p| p.id.as_str())
            .collect();
        McpRuntimeSnapshot {
            scopes: self.config.mcp.scopes.clone(),
            profiles: self
                .config
                .connections
                .iter()
                .filter(|p| enabled_ids.contains(p.id.as_str()))
                .cloned()
                .collect(),
            session_passwords: self
                .session_passwords
                .iter()
                .filter(|(k, _)| enabled_ids.contains(k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        }
    }

    fn sync_mcp_snapshot(&self) {
        self.mcp_state.update_snapshot(self.build_mcp_snapshot());
    }

    fn upsert_mcp_session(&self, session: MongoSession) {
        if !self.config.mcp.enabled || !self.config.mcp.is_connection_enabled(&session.connection_id)
        {
            return;
        }
        let state = Arc::clone(&self.mcp_state);
        self.rt.spawn(async move {
            state.upsert_session(session).await;
        });
    }

    fn invalidate_mcp_session(&self, conn_id: &str) {
        let state = Arc::clone(&self.mcp_state);
        let id = conn_id.to_string();
        self.rt.spawn(async move {
            state.invalidate_session(&id).await;
        });
    }

    fn start_mcp_server(&mut self) {
        self.stop_mcp_server();
        self.sync_mcp_snapshot();
        for srv in &self.servers {
            self.upsert_mcp_session(srv.session.clone());
        }
        let port = self.config.mcp.effective_port();
        match start_local_server(self.rt.handle(), port, Arc::clone(&self.mcp_state)) {
            Ok(handle) => {
                self.mcp_server = Some(handle);
                self.mcp_error = None;
            }
            Err(e) => {
                let lang = self.current_lang();
                let detail = sanitize_error_message(&e.to_string());
                let msg = match lang {
                    Language::Zh => format!("本地 MCP 监听 127.0.0.1:{port} 失败: {detail}"),
                    Language::En => format!("Failed to bind MCP on 127.0.0.1:{port}: {detail}"),
                };
                tracing::warn!(port, error = %detail, "Failed to start local MCP server");
                self.mcp_error = Some(msg);
            }
        }
    }

    fn stop_mcp_server(&mut self) {
        if let Some(mut handle) = self.mcp_server.take() {
            handle.stop();
        }
        let state = Arc::clone(&self.mcp_state);
        self.rt.spawn(async move {
            state.clear_sessions().await;
        });
        self.sync_mcp_snapshot();
        self.mcp_error = None;
    }

    fn spawn_mcp_load_databases(&mut self, ctx: &egui::Context, conn_id: &str) {
        if self.mcp_dialog.loading_databases.contains(conn_id) {
            return;
        }
        let lang = self.current_lang();
        self.mcp_dialog.load_errors.remove(conn_id);

        if let Some(session) = self.find_server(conn_id).map(|s| s.session.clone()) {
            let req_id = self.next_req_id();
            let cid = conn_id.to_string();
            self.mcp_db_req_ids.insert(cid.clone(), req_id);
            self.mcp_dialog.loading_databases.insert(cid.clone());
            let tx = self.tx.clone();
            let ctx_clone = ctx.clone();
            self.rt.spawn(async move {
                let result = session
                    .list_databases()
                    .await
                    .map(|list| list.into_iter().map(|d| d.name).collect())
                    .map_err(|e| sanitize_error_message(&e.to_string()));
                let _ = tx.send(WorkerEvent::McpDatabasesLoaded {
                    request_id: req_id,
                    connection_id: cid,
                    result,
                });
                ctx_clone.request_repaint();
            });
            return;
        }

        let Some(profile) = self
            .config
            .connections
            .iter()
            .find(|p| p.id == conn_id)
            .cloned()
        else {
            return;
        };
        let session_pw = self.session_passwords.get(conn_id).cloned();
        if profile.needs_password_prompt(session_pw.as_deref()) {
            self.mcp_dialog.load_errors.insert(
                conn_id.to_string(),
                lang.t(
                    "该连接未保存密码，请先在主界面连接后再加载数据库列表",
                    "Password is not saved for this connection; connect first to load databases",
                )
                .to_string(),
            );
            return;
        }

        let req_id = self.next_req_id();
        let cid = conn_id.to_string();
        self.mcp_db_req_ids.insert(cid.clone(), req_id);
        self.mcp_dialog.loading_databases.insert(cid.clone());
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let result = async {
                let session = connect(&profile, session_pw.as_deref()).await?;
                let dbs = session.list_databases().await?;
                Ok::<Vec<String>, anyhow::Error>(dbs.into_iter().map(|d| d.name).collect())
            }
            .await
            .map_err(|e| sanitize_error_message(&e.to_string()));
            let _ = tx.send(WorkerEvent::McpDatabasesLoaded {
                request_id: req_id,
                connection_id: cid,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn set_error(&mut self, msg: String) {
        self.global_error = Some(sanitize_error_message(&msg));
        self.status_notice = None;
    }

    fn set_notice(&mut self, msg: impl Into<String>) {
        self.status_notice = Some(msg.into());
        self.global_error = None;
    }

    fn record_execution_log(&mut self, mut entry: ExecutionLogEntry) {
        entry.seq = self.next_log_seq;
        self.next_log_seq += 1;
        if let Err(e) = self.execution_log_store.append(&entry) {
            tracing::warn!(error = %e, "Failed to persist execution log entry");
        }
        self.execution_logs.push(entry);
        sort_entries_chronological(&mut self.execution_logs);
        self.execution_log_window.notify_new_entry();
    }

    fn load_statement_into_query_tab(
        &mut self,
        ctx: &egui::Context,
        conn_id: String,
        database: String,
        collection: String,
        statement: String,
    ) {
        let lang = self.current_lang();
        let Some(conn_name) = self
            .find_server(&conn_id)
            .map(|s| s.session.connection_name.clone())
        else {
            self.set_error(
                lang.t(
                    "该日志对应的连接当前未打开，请先连接后再载入",
                    "The connection for this log entry is not currently open",
                )
                .to_string(),
            );
            return;
        };

        self.selected_server_id = Some(conn_id.clone());
        self.selected_collection = Some((conn_id.clone(), database.clone(), collection.clone()));

        if let Some(idx) = self.tabs.iter().position(|t| {
            t.connection_id == conn_id && t.database == database && t.collection == collection
        }) {
            let tab = &mut self.tabs[idx];
            tab.query_form.script = statement;
            tab.query_form.page_skip = 0;
            tab.query_form.format_error = None;
            tab.query_form.close_autocomplete();
            self.active_tab_index = Some(idx);
        } else {
            let tab_id = self.next_tab_id;
            self.next_tab_id += 1;
            let mut query_form = QueryFormState::new(&collection, self.config.default_limit);
            query_form.script = statement;
            let tab = QueryTab {
                id: tab_id,
                connection_id: conn_id.clone(),
                connection_name: conn_name,
                database: database.clone(),
                collection: collection.clone(),
                query_form,
                query_pane_height: QUERY_PANE_MIN_H,
                query_height_manual: false,
                last_auto_query_h: QUERY_PANE_MIN_H,
                result_view_mode: ResultViewMode::Tree,
                query_result: None,
                selected_doc_index: None,
                selected_tree_path: None,
                tree_expanded_nodes: HashSet::new(),
                active_query_req: 0,
                is_loading: false,
                loading_text: String::new(),
            };
            self.tabs.push(tab);
            self.active_tab_index = Some(self.tabs.len() - 1);
        }

        self.ensure_collection_schema(ctx, &conn_id, &database, &collection);
        self.set_notice(lang.t(
            "已将历史语句载入查询栏，按 ⌘+Enter / F5 执行",
            "Loaded statement into query editor (press Cmd/Ctrl+Enter to run)",
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn find_server(&self, conn_id: &str) -> Option<&ConnectedServer> {
        self.servers
            .iter()
            .find(|s| s.session.connection_id == conn_id)
    }

    fn find_server_mut(&mut self, conn_id: &str) -> Option<&mut ConnectedServer> {
        self.servers
            .iter_mut()
            .find(|s| s.session.connection_id == conn_id)
    }

    fn active_tab(&self) -> Option<&QueryTab> {
        self.active_tab_index.and_then(|i| self.tabs.get(i))
    }

    fn spawn_test_connection(
        &mut self,
        ctx: &egui::Context,
        profile: ConnectionProfile,
        runtime_password: Option<String>,
    ) {
        let req_id = self.next_req_id();
        self.conn_dialog.active_test_req = req_id;
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let result = test_connection(&profile, runtime_password.as_deref())
                .await
                .map_err(|e| sanitize_error_message(&e.to_string()));
            let _ = tx.send(WorkerEvent::TestConnectionDone {
                request_id: req_id,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn start_connect(&mut self, ctx: &egui::Context, profile_id: &str) {
        if let Some(existing) = self.find_server_mut(profile_id) {
            existing.expanded = true;
            self.selected_server_id = Some(profile_id.to_string());
            self.conn_dialog.open = false;
            self.conn_dialog.connect_error = None;
            let lang = self.current_lang();
            self.set_notice(lang.t("已切换到已打开的连接", "Switched to active connection"));
            return;
        }

        let Some(profile) = self
            .config
            .connections
            .iter()
            .find(|c| c.id == profile_id)
            .cloned()
        else {
            let lang = self.current_lang();
            self.set_error(
                lang.t("未找到对应的连接配置", "Connection profile not found")
                    .to_string(),
            );
            return;
        };

        let cached_pw = self.session_passwords.get(&profile.id).map(|s| s.as_str());
        if profile.needs_password_prompt(cached_pw) {
            self.conn_dialog.prompt_for_profile_id = Some(profile.id.clone());
            self.conn_dialog.prompt_remember = false;
            return;
        }

        let runtime_pw = cached_pw
            .map(|s| s.to_string())
            .or_else(|| profile.password.clone());

        let lang = self.current_lang();
        let req_id = self.next_req_id();
        self.active_connect_req = req_id;
        self.active_connect_profile_id = Some(profile.id.clone());
        self.is_connecting = true;
        self.connecting_label = match lang {
            Language::Zh => format!("正在连接 {}...", profile.name),
            Language::En => format!("Connecting to {}...", profile.name),
        };
        self.global_error = None;
        self.status_notice = None;
        self.conn_dialog.connect_error = None;

        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let result = connect(&profile, runtime_pw.as_deref())
                .await
                .map_err(|e| sanitize_error_message(&e.to_string()));
            let _ = tx.send(WorkerEvent::Connected {
                request_id: req_id,
                profile_id: profile.id,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn disconnect_server(&mut self, conn_id: &str) {
        self.servers.retain(|s| s.session.connection_id != conn_id);
        self.invalidate_mcp_session(conn_id);
        self.session_passwords.remove(conn_id);
        self.sync_mcp_snapshot();

        if self.selected_server_id.as_deref() == Some(conn_id) {
            self.selected_server_id = self
                .servers
                .first()
                .map(|s| s.session.connection_id.clone());
        }

        let active_id = self.active_tab().map(|t| t.id);
        self.tabs.retain(|t| t.connection_id != conn_id);
        self.active_tab_index = active_id
            .and_then(|id| self.tabs.iter().position(|t| t.id == id))
            .or(if self.tabs.is_empty() { None } else { Some(0) });
        if self
            .selected_collection
            .as_ref()
            .is_some_and(|(cid, _, _)| cid == conn_id)
        {
            self.selected_collection = self.active_tab().map(|t| {
                (
                    t.connection_id.clone(),
                    t.database.clone(),
                    t.collection.clone(),
                )
            });
        }

        if self.doc_editor.open && self.doc_editor.connection_id == conn_id {
            self.doc_editor.open = false;
            self.doc_editor.is_dirty = false;
            self.doc_editor.saving = false;
        }
        if self.create_dialog.open && self.create_dialog.connection_id == conn_id {
            self.create_dialog.close();
        }
        if self.transfer_dialog.open && self.transfer_dialog.connection_id == conn_id {
            self.transfer_dialog.cancel_active();
            self.transfer_dialog.active_req_id = 0;
            self.transfer_dialog.cancel_flag = None;
            self.transfer_dialog.open = false;
            self.transfer_dialog.is_running = false;
        }
        if matches!(
            &self.confirm_action,
            Some(ConfirmAction::DeleteDocument { connection_id, .. }) if connection_id == conn_id
        ) {
            self.confirm_action = None;
        }

        self.schema_cache.retain(|(cid, _, _), _| cid != conn_id);
        self.schema_loading.retain(|(cid, _, _)| cid != conn_id);
        self.schema_req_ids.retain(|(cid, _, _), _| cid != conn_id);

        let lang = self.current_lang();
        self.set_notice(lang.t("已断开连接", "Disconnected"));
    }

    fn spawn_load_databases(&mut self, ctx: &egui::Context, conn_id: &str) {
        let req_id = self.next_req_id();
        let Some(server) = self.find_server_mut(conn_id) else {
            return;
        };
        server.db_req_id = req_id;
        server.loading_databases = true;
        let session = server.session.clone();
        let conn_id_owned = conn_id.to_string();

        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let result = session
                .list_databases()
                .await
                .map_err(|e| sanitize_error_message(&e.to_string()));
            let _ = tx.send(WorkerEvent::DatabasesLoaded {
                connection_id: conn_id_owned,
                request_id: req_id,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn spawn_load_collections(&mut self, ctx: &egui::Context, conn_id: &str, database: String) {
        let req_id = self.next_req_id();
        let Some(server) = self.find_server_mut(conn_id) else {
            return;
        };
        server.coll_req_ids.insert(database.clone(), req_id);
        server.loading_dbs.insert(database.clone());
        let session = server.session.clone();
        let conn_id_owned = conn_id.to_string();

        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let result = session
                .list_collections(&database)
                .await
                .map_err(|e| sanitize_error_message(&e.to_string()));
            let _ = tx.send(WorkerEvent::CollectionsLoaded {
                connection_id: conn_id_owned,
                request_id: req_id,
                database,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn sync_sidebar_after_collection_created(
        &mut self,
        ctx: &egui::Context,
        conn_id: &str,
        database: &str,
        collection: &str,
        created_database: bool,
    ) {
        let mut need_refresh_dbs = created_database;
        if let Some(server) = self.find_server_mut(conn_id) {
            server.expanded = true;
            server.expanded_dbs.insert(database.to_string());
            if !server.databases.iter().any(|d| d.name == database) {
                server.databases.push(DatabaseInfo {
                    name: database.to_string(),
                    size_on_disk: None,
                    empty: false,
                });
                server.databases.sort_by_key(|d| d.name.to_lowercase());
                need_refresh_dbs = true;
            }
            let colls = server
                .collections_by_db
                .entry(database.to_string())
                .or_default();
            if !colls.iter().any(|c| c.name == collection) {
                colls.push(CollectionInfo {
                    name: collection.to_string(),
                    collection_type: "collection".to_string(),
                });
                colls.sort_by_key(|c| c.name.to_lowercase());
            }
        }
        if need_refresh_dbs {
            self.spawn_load_databases(ctx, conn_id);
        }
        self.spawn_load_collections(ctx, conn_id, database.to_string());
    }

    fn open_or_focus_collection_tab(
        &mut self,
        ctx: &egui::Context,
        conn_id: String,
        database: String,
        collection: String,
        force_new_tab: bool,
    ) {
        self.selected_server_id = Some(conn_id.clone());
        self.selected_collection = Some((conn_id.clone(), database.clone(), collection.clone()));

        if !force_new_tab {
            if let Some(idx) = self.tabs.iter().position(|t| {
                t.connection_id == conn_id && t.database == database && t.collection == collection
            }) {
                self.active_tab_index = Some(idx);
                return;
            }
        }

        let conn_name = self
            .find_server(&conn_id)
            .map(|s| s.session.connection_name.clone())
            .unwrap_or_else(|| conn_id.clone());

        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;

        let query_form = QueryFormState::new(&collection, self.config.default_limit);
        let tab = QueryTab {
            id: tab_id,
            connection_id: conn_id,
            connection_name: conn_name,
            database,
            collection,
            query_form,
            query_pane_height: QUERY_PANE_MIN_H,
            query_height_manual: false,
            last_auto_query_h: QUERY_PANE_MIN_H,
            result_view_mode: ResultViewMode::Tree,
            query_result: None,
            selected_doc_index: None,
            selected_tree_path: None,
            tree_expanded_nodes: HashSet::new(),
            active_query_req: 0,
            is_loading: false,
            loading_text: String::new(),
        };

        self.tabs.push(tab);
        self.active_tab_index = Some(self.tabs.len() - 1);
        let tab_conn_id = self.tabs.last().unwrap().connection_id.clone();
        let tab_db = self.tabs.last().unwrap().database.clone();
        let tab_coll = self.tabs.last().unwrap().collection.clone();
        self.ensure_collection_schema(ctx, &tab_conn_id, &tab_db, &tab_coll);
        self.spawn_query_for_tab(ctx, tab_id);
    }

    fn ensure_collection_schema(
        &mut self,
        ctx: &egui::Context,
        conn_id: &str,
        database: &str,
        collection: &str,
    ) {
        if collection.is_empty() || database.is_empty() {
            return;
        }
        let key = (
            conn_id.to_string(),
            database.to_string(),
            collection.to_string(),
        );
        if self.schema_loading.contains(&key)
            || self.schema_cache.get(&key).is_some_and(|s| s.sampled)
        {
            return;
        }
        let Some(server) = self.find_server(conn_id) else {
            return;
        };
        if let Some(colls) = server.collections_by_db.get(database) {
            if !colls.iter().any(|c| c.name == collection) {
                return;
            }
        }
        let session = server.session.clone();
        let req_id = self.next_req_id();
        self.schema_req_ids.insert(key.clone(), req_id);
        self.schema_loading.insert(key);

        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        let conn_owned = conn_id.to_string();
        let db_owned = database.to_string();
        let coll_owned = collection.to_string();
        self.rt.spawn(async move {
            let result = sample_collection_schema(&session.client, &db_owned, &coll_owned)
                .await
                .map_err(|e| sanitize_error_message(&e.to_string()));
            let _ = tx.send(WorkerEvent::SchemaSampled {
                request_id: req_id,
                connection_id: conn_owned,
                database: db_owned,
                collection: coll_owned,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn invalidate_collection_schema(&mut self, conn_id: &str, database: &str, collection: &str) {
        let key = (
            conn_id.to_string(),
            database.to_string(),
            collection.to_string(),
        );
        if let Some(entry) = self.schema_cache.get_mut(&key) {
            entry.sampled = false;
        }
    }

    fn duplicate_tab(&mut self, ctx: &egui::Context, source_idx: usize) {
        let Some(src) = self.tabs.get(source_idx) else {
            return;
        };
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let new_tab = QueryTab {
            id: tab_id,
            connection_id: src.connection_id.clone(),
            connection_name: src.connection_name.clone(),
            database: src.database.clone(),
            collection: src.collection.clone(),
            query_form: src.query_form.clone_for_duplicate(),
            query_pane_height: src.query_pane_height,
            query_height_manual: src.query_height_manual,
            last_auto_query_h: src.last_auto_query_h,
            result_view_mode: src.result_view_mode,
            query_result: None,
            selected_doc_index: None,
            selected_tree_path: None,
            tree_expanded_nodes: HashSet::new(),
            active_query_req: 0,
            is_loading: false,
            loading_text: String::new(),
        };
        let insert_pos = (source_idx + 1).min(self.tabs.len());
        self.tabs.insert(insert_pos, new_tab);
        self.active_tab_index = Some(insert_pos);
        self.spawn_query_for_tab(ctx, tab_id);
    }

    fn close_tab_at(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let closed_id = self.tabs[idx].id;
        let closed_triple = (
            self.tabs[idx].connection_id.clone(),
            self.tabs[idx].database.clone(),
            self.tabs[idx].collection.clone(),
        );
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active_tab_index = None;
        } else if let Some(active) = self.active_tab_index {
            if active == idx {
                self.active_tab_index = Some(idx.min(self.tabs.len() - 1));
            } else if active > idx {
                self.active_tab_index = Some(active - 1);
            }
        }
        if self.selected_collection.as_ref() == Some(&closed_triple) {
            if let Some(t) = self.active_tab() {
                self.selected_collection = Some((
                    t.connection_id.clone(),
                    t.database.clone(),
                    t.collection.clone(),
                ));
            }
        }
        if self.doc_editor.open && self.doc_editor.tab_id == Some(closed_id) {
            self.doc_editor.open = false;
            self.doc_editor.is_dirty = false;
        }
    }

    fn spawn_query_for_tab(&mut self, ctx: &egui::Context, tab_id: u64) {
        let Some(tab_pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        let conn_id = self.tabs[tab_pos].connection_id.clone();
        let Some(session) = self.find_server(&conn_id).map(|s| s.session.clone()) else {
            return;
        };

        let lang = self.current_lang();
        let req_id = self.next_req_id();
        self.global_error = None;
        let tab = &mut self.tabs[tab_pos];
        tab.active_query_req = req_id;
        tab.is_loading = true;
        tab.loading_text = match lang {
            Language::Zh => format!("正在查询 {}.{}...", tab.database, tab.collection),
            Language::En => format!("Querying {}.{}...", tab.database, tab.collection),
        };

        let req = ShellQueryRequest {
            database: tab.database.clone(),
            default_collection: tab.collection.clone(),
            script: tab.query_form.script.clone(),
            default_limit: tab.query_form.limit,
            page_skip: tab.query_form.page_skip,
        };
        let conn_id_owned = tab.connection_id.clone();
        let conn_name_owned = tab.connection_name.clone();

        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let executed_at = Utc::now();
            let started = Instant::now();
            let (op, guessed_coll) = inspect_shell_statement(&req.script, &req.default_collection);
            let statement = if req.script.trim().is_empty() {
                default_find_statement(&req.default_collection)
            } else {
                sanitize_shell_statement(req.script.trim())
            };

            let result = execute_shell_query(&session.client, &req)
                .await
                .map_err(|e| sanitize_error_message(&e.to_string()));
            let elapsed_ms = match &result {
                Ok(r) => r.elapsed_ms as u64,
                Err(_) => started.elapsed().as_millis() as u64,
            };
            let (collection, success, result_count, error) = match &result {
                Ok(r) => (
                    r.collection.clone(),
                    true,
                    extract_query_result_count(op, r),
                    None,
                ),
                Err(e) => (guessed_coll, false, None, Some(e.clone())),
            };
            let log_entry = ExecutionLogEntry::new(
                executed_at,
                conn_id_owned,
                conn_name_owned,
                req.database.clone(),
                collection,
                op.to_string(),
                ExecutionSource::Query,
                statement,
                success,
                elapsed_ms,
                result_count,
                error,
            );

            let _ = tx.send(WorkerEvent::QueryFinished {
                tab_id,
                request_id: req_id,
                result,
                log_entry: Some(log_entry),
            });
            ctx_clone.request_repaint();
        });
    }

    fn process_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                WorkerEvent::TestConnectionDone { request_id, result } => {
                    if request_id != self.conn_dialog.active_test_req {
                        continue;
                    }
                    self.conn_dialog.test_status = match result {
                        Ok(ms) => TestStatus::Ok(ms),
                        Err(e) => TestStatus::Err(e),
                    };
                }
                WorkerEvent::Connected {
                    request_id,
                    profile_id,
                    result,
                } => {
                    if request_id != self.active_connect_req {
                        continue;
                    }
                    self.is_connecting = false;
                    self.active_connect_profile_id = None;
                    self.connecting_label.clear();
                    if !self.config.connections.iter().any(|c| c.id == profile_id) {
                        continue;
                    }
                    match result {
                        Ok(session) => {
                            if let Some(p) = self
                                .config
                                .connections
                                .iter_mut()
                                .find(|c| c.id == profile_id)
                            {
                                p.last_used_at = Some(Utc::now());
                            }
                            self.save_config();
                            self.conn_dialog.open = false;
                            self.conn_dialog.connect_error = None;
                            let conn_id = session.connection_id.clone();
                            let name = session.connection_name.clone();
                            self.upsert_mcp_session(session.clone());
                            if !self
                                .servers
                                .iter()
                                .any(|s| s.session.connection_id == conn_id)
                            {
                                self.servers.push(ConnectedServer::new(session));
                            }
                            self.selected_server_id = Some(conn_id.clone());
                            let lang = self.current_lang();
                            let notice = match lang {
                                Language::Zh => format!("已连接到 {name}"),
                                Language::En => format!("Connected to {name}"),
                            };
                            self.set_notice(notice);
                            self.spawn_load_databases(ctx, &conn_id);
                        }
                        Err(e) => {
                            self.conn_dialog.connect_error = Some(e.clone());
                            self.set_error(e);
                        }
                    }
                }
                WorkerEvent::DatabasesLoaded {
                    connection_id,
                    request_id,
                    result,
                } => {
                    let Some(server) = self.find_server_mut(&connection_id) else {
                        continue;
                    };
                    if request_id != server.db_req_id {
                        continue;
                    }
                    server.loading_databases = false;
                    match result {
                        Ok(dbs) => {
                            server.databases = dbs;
                        }
                        Err(e) => {
                            self.set_error(e);
                        }
                    }
                }
                WorkerEvent::CollectionsLoaded {
                    connection_id,
                    request_id,
                    database,
                    result,
                } => {
                    let Some(server) = self.find_server_mut(&connection_id) else {
                        continue;
                    };
                    if server.coll_req_ids.get(&database).copied() != Some(request_id) {
                        continue;
                    }
                    server.loading_dbs.remove(&database);
                    match result {
                        Ok(colls) => {
                            server.collections_by_db.insert(database, colls);
                        }
                        Err(e) => {
                            self.set_error(e);
                        }
                    }
                }
                WorkerEvent::QueryFinished {
                    tab_id,
                    request_id,
                    result,
                    log_entry,
                } => {
                    let is_create_collection = log_entry
                        .as_ref()
                        .is_some_and(|e| e.operation == "createCollection");
                    if let Some(entry) = log_entry {
                        self.record_execution_log(entry);
                    }
                    let Some(tab_pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
                        continue;
                    };
                    if self.tabs[tab_pos].active_query_req != request_id {
                        continue;
                    }
                    let tab_conn_id = self.tabs[tab_pos].connection_id.clone();
                    let tab = &mut self.tabs[tab_pos];
                    tab.is_loading = false;
                    tab.loading_text.clear();
                    match result {
                        Ok(res) => {
                            let is_empty = res.documents.is_empty();
                            let doc_len = res.documents.len();
                            let created_db_and_coll = if is_create_collection {
                                Some((res.database.clone(), res.collection.clone()))
                            } else {
                                None
                            };
                            if res.can_paginate && !is_empty {
                                let key = (
                                    tab.connection_id.clone(),
                                    res.database.clone(),
                                    res.collection.clone(),
                                );
                                self.schema_cache
                                    .entry(key)
                                    .or_default()
                                    .merge_document_items(&res.documents);
                            }
                            tab.query_result = Some(res);
                            tab.selected_doc_index = if is_empty { None } else { Some(0) };
                            tab.selected_tree_path =
                                if is_empty { None } else { Some("doc:0".to_string()) };
                            tab.tree_expanded_nodes.clear();
                            if !is_empty && doc_len <= 20 {
                                tab.tree_expanded_nodes.insert("doc:0".to_string());
                            }
                            if let Some((db_name, coll_name)) = created_db_and_coll {
                                self.sync_sidebar_after_collection_created(
                                    ctx,
                                    &tab_conn_id,
                                    &db_name,
                                    &coll_name,
                                    false,
                                );
                            }
                        }
                        Err(e) => {
                            tab.query_form.close_autocomplete();
                            let conn_name = tab.connection_name.clone();
                            let database = tab.database.clone();
                            let collection =
                                extract_collection_target(&tab.query_form.script, &tab.collection)
                                    .map(|d| d.name)
                                    .unwrap_or_else(|| tab.collection.clone());
                            self.global_error = None;
                            self.query_error_dialog.open_error(
                                conn_name,
                                database,
                                collection,
                                e,
                            );
                        }
                    }
                }
                WorkerEvent::DocumentSaved {
                    editor_session_id,
                    tab_id,
                    connection_id,
                    database,
                    collection,
                    notice,
                    result,
                    refresh_tab,
                    log_entry,
                } => {
                    if let Some(entry) = log_entry {
                        self.record_execution_log(entry);
                    }
                    let same_editor = self.doc_editor.session_id == editor_session_id;
                    if same_editor {
                        self.doc_editor.saving = false;
                    }
                    match result {
                        Ok(()) => {
                            if same_editor {
                                self.doc_editor.open = false;
                                self.doc_editor.is_dirty = false;
                            }
                            self.set_notice(notice);
                            if refresh_tab {
                                self.invalidate_collection_schema(
                                    &connection_id,
                                    &database,
                                    &collection,
                                );
                                self.ensure_collection_schema(
                                    ctx,
                                    &connection_id,
                                    &database,
                                    &collection,
                                );
                                if let Some(tid) = tab_id {
                                    if self.tabs.iter().any(|t| t.id == tid) {
                                        self.spawn_query_for_tab(ctx, tid);
                                    }
                                } else {
                                    let matching_tabs: Vec<u64> = self
                                        .tabs
                                        .iter()
                                        .filter(|t| {
                                            t.connection_id == connection_id
                                                && t.database == database
                                                && t.collection == collection
                                        })
                                        .map(|t| t.id)
                                        .collect();
                                    for tid in matching_tabs {
                                        self.spawn_query_for_tab(ctx, tid);
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            if same_editor {
                                self.doc_editor.validation_error = Some(e.clone());
                            }
                            self.set_error(e);
                        }
                    }
                }
                WorkerEvent::DocumentDeleted {
                    tab_id,
                    notice,
                    result,
                    log_entry,
                } => {
                    if let Some(entry) = log_entry {
                        self.record_execution_log(entry);
                    }
                    match result {
                        Ok(()) => {
                            self.set_notice(notice);
                            if let Some(t) = self.tabs.iter().find(|t| t.id == tab_id) {
                                let cid = t.connection_id.clone();
                                let db = t.database.clone();
                                let coll = t.collection.clone();
                                self.invalidate_collection_schema(&cid, &db, &coll);
                                self.ensure_collection_schema(ctx, &cid, &db, &coll);
                                self.spawn_query_for_tab(ctx, tab_id);
                            }
                        }
                        Err(e) => {
                            self.set_error(e);
                        }
                    }
                }
                WorkerEvent::SchemaSampled {
                    request_id,
                    connection_id,
                    database,
                    collection,
                    result,
                } => {
                    let key = (connection_id.clone(), database, collection);
                    if self.schema_req_ids.get(&key).copied() != Some(request_id)
                        || self.find_server(&connection_id).is_none()
                    {
                        continue;
                    }
                    self.schema_loading.remove(&key);
                    match result {
                        Ok(sampled) => {
                            self.schema_cache.entry(key).or_default().merge_schema(sampled);
                        }
                        Err(e) => {
                            tracing::debug!(error = %e, "Background schema sampling failed");
                            self.schema_cache.entry(key).or_default().sampled = true;
                        }
                    }
                }
                WorkerEvent::TransferProgress {
                    request_id,
                    progress,
                } => {
                    if self.transfer_dialog.active_req_id == request_id {
                        self.transfer_dialog.progress = progress;
                    }
                }
                WorkerEvent::ExportFinished { request_id, result } => {
                    if self.transfer_dialog.active_req_id != request_id {
                        continue;
                    }
                    self.transfer_dialog.is_running = false;
                    self.transfer_dialog.cancel_flag = None;
                    let lang = self.current_lang();
                    match result {
                        Ok(report) => {
                            let notice = match (report.cancelled, lang) {
                                (false, Language::Zh) => {
                                    format!("已导出 {} 条文档", report.exported_count)
                                }
                                (false, Language::En) => {
                                    format!("Exported {} documents", report.exported_count)
                                }
                                (true, Language::Zh) => {
                                    format!("已中止导出（已写入 {} 条）", report.exported_count)
                                }
                                (true, Language::En) => {
                                    format!("Export cancelled ({} written)", report.exported_count)
                                }
                            };
                            self.transfer_dialog.export_report = Some(report);
                            self.transfer_dialog.error = None;
                            self.set_notice(notice);
                        }
                        Err(e) => {
                            self.transfer_dialog.error = Some(e.clone());
                            self.set_error(e);
                        }
                    }
                }
                WorkerEvent::ImportFinished {
                    request_id,
                    connection_id,
                    database,
                    collection,
                    result,
                } => {
                    if self.transfer_dialog.active_req_id != request_id {
                        continue;
                    }
                    self.transfer_dialog.is_running = false;
                    self.transfer_dialog.cancel_flag = None;
                    let lang = self.current_lang();
                    match result {
                        Ok(report) => {
                            let mutated = report.inserted > 0 || report.updated > 0;
                            let notice = match (report.cancelled, lang) {
                                (false, Language::Zh) => format!(
                                    "导入完成：新增 {} 条 · 更新 {} 条 · 跳过 {} 条",
                                    report.inserted, report.updated, report.skipped_duplicates
                                ),
                                (false, Language::En) => format!(
                                    "Import done: {} inserted · {} updated · {} skipped",
                                    report.inserted, report.updated, report.skipped_duplicates
                                ),
                                (true, Language::Zh) => format!(
                                    "已中止导入：新增 {} 条 · 更新 {} 条",
                                    report.inserted, report.updated
                                ),
                                (true, Language::En) => format!(
                                    "Import cancelled: {} inserted · {} updated",
                                    report.inserted, report.updated
                                ),
                            };
                            self.transfer_dialog.import_report = Some(report);
                            self.transfer_dialog.error = None;
                            self.set_notice(notice);

                            if mutated {
                                self.invalidate_collection_schema(
                                    &connection_id,
                                    &database,
                                    &collection,
                                );
                                self.ensure_collection_schema(
                                    ctx,
                                    &connection_id,
                                    &database,
                                    &collection,
                                );
                                let matching_tabs: Vec<u64> = self
                                    .tabs
                                    .iter()
                                    .filter(|t| {
                                        t.connection_id == connection_id
                                            && t.database == database
                                            && t.collection == collection
                                    })
                                    .map(|t| t.id)
                                    .collect();
                                for tid in matching_tabs {
                                    self.spawn_query_for_tab(ctx, tid);
                                }
                            }
                        }
                        Err(e) => {
                            self.transfer_dialog.error = Some(e.clone());
                            self.set_error(e);
                        }
                    }
                }
                WorkerEvent::McpDatabasesLoaded {
                    request_id,
                    connection_id,
                    result,
                } => {
                    if self.mcp_db_req_ids.get(&connection_id).copied() != Some(request_id)
                        || !self.config.connections.iter().any(|c| c.id == connection_id)
                    {
                        continue;
                    }
                    self.mcp_dialog.loading_databases.remove(&connection_id);
                    match result {
                        Ok(dbs) => {
                            self.mcp_dialog.load_errors.remove(&connection_id);
                            self.mcp_dialog
                                .fetched_databases
                                .insert(connection_id, dbs);
                        }
                        Err(e) => {
                            self.mcp_dialog.load_errors.insert(connection_id, e);
                        }
                    }
                }
                WorkerEvent::CollectionCreated {
                    request_id,
                    connection_id,
                    database,
                    collection,
                    created_database,
                    result,
                    log_entry,
                } => {
                    if let Some(entry) = log_entry {
                        self.record_execution_log(entry);
                    }
                    if self.create_dialog.active_req_id != request_id {
                        continue;
                    }
                    self.create_dialog.is_submitting = false;
                    let lang = self.current_lang();
                    match result {
                        Ok(()) => {
                            self.create_dialog.close();
                            let notice = match (created_database, lang) {
                                (true, Language::Zh) => {
                                    format!("已创建数据库 {database} 及集合 {collection}")
                                }
                                (true, Language::En) => {
                                    format!(
                                        "Created database {database} with collection {collection}"
                                    )
                                }
                                (false, Language::Zh) => {
                                    format!("已创建集合 {database}.{collection}")
                                }
                                (false, Language::En) => {
                                    format!("Created collection {database}.{collection}")
                                }
                            };
                            self.set_notice(notice);
                            self.sync_sidebar_after_collection_created(
                                ctx,
                                &connection_id,
                                &database,
                                &collection,
                                created_database,
                            );
                            self.open_or_focus_collection_tab(
                                ctx,
                                connection_id,
                                database,
                                collection,
                                false,
                            );
                        }
                        Err(e) => {
                            self.create_dialog.error = Some(e.clone());
                            self.set_error(e);
                        }
                    }
                }
                WorkerEvent::McpLogEntry(entry) => {
                    self.record_execution_log(entry);
                }
            }
        }
    }

    fn open_edit_for_active_tab(&mut self, idx: usize) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(res) = &tab.query_result else {
            return;
        };
        let Some(item) = res.documents.get(idx) else {
            return;
        };
        let Some(id) = item.id.clone() else {
            let lang = self.current_lang();
            self.set_error(
                lang.t(
                    "该文档缺少 _id 字段，无法按 _id 编辑",
                    "Document has no _id field and cannot be edited by _id",
                )
                .to_string(),
            );
            return;
        };
        let conn_id = tab.connection_id.clone();
        let conn_name = tab.connection_name.clone();
        let tab_id = tab.id;
        let db = res.database.clone();
        let coll = res.collection.clone();
        let is_projected = res.is_projected;
        let orig_doc = item.document.clone();
        let pretty = item.pretty_json.clone();
        self.doc_editor.open_edit(
            conn_id,
            conn_name,
            Some(tab_id),
            db,
            coll,
            id,
            orig_doc,
            is_projected,
            pretty,
        );
    }

    fn request_delete_for_active_tab(&mut self, idx: usize) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(res) = &tab.query_result else {
            return;
        };
        let Some(item) = res.documents.get(idx) else {
            return;
        };
        let Some(id) = item.id.clone() else {
            let lang = self.current_lang();
            self.set_error(
                lang.t(
                    "该文档缺少 _id 字段，无法按 _id 删除",
                    "Document has no _id field and cannot be deleted by _id",
                )
                .to_string(),
            );
            return;
        };
        self.confirm_action = Some(ConfirmAction::DeleteDocument {
            connection_id: tab.connection_id.clone(),
            tab_id: tab.id,
            database: res.database.clone(),
            collection: res.collection.clone(),
            id,
        });
    }

    fn copy_json_for_active_tab(&mut self, ctx: &egui::Context, idx: usize) {
        let pretty = self
            .active_tab()
            .and_then(|t| t.query_result.as_ref())
            .and_then(|r| r.documents.get(idx))
            .map(|d| d.pretty_json.clone());
        if let Some(json) = pretty {
            ctx.copy_text(json);
            let lang = self.current_lang();
            self.set_notice(lang.t("已复制文档 JSON 到剪贴板", "Copied document JSON"));
        }
    }

    fn has_active_modal(&self) -> bool {
        self.query_error_dialog.open
            || self.confirm_action.is_some()
            || self.create_dialog.open
            || self.conn_dialog.prompt_for_profile_id.is_some()
            || self.conn_dialog.open
            || self.transfer_dialog.open
            || self.mcp_dialog.open
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.has_active_modal() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                if self.query_error_dialog.open {
                    self.query_error_dialog.close();
                } else if self.confirm_action.is_some() {
                    self.confirm_action = None;
                } else if self.create_dialog.open {
                    if !self.create_dialog.is_submitting {
                        self.create_dialog.close();
                    }
                } else if self.conn_dialog.prompt_for_profile_id.is_some() {
                    self.conn_dialog.prompt_for_profile_id = None;
                    self.conn_dialog.prompt_password.clear();
                } else if self.transfer_dialog.open {
                    if !self.transfer_dialog.is_running {
                        self.transfer_dialog.open = false;
                    }
                } else if self.mcp_dialog.open {
                    self.mcp_dialog.close();
                } else if self.conn_dialog.open {
                    self.conn_dialog.open = false;
                }
            }
            return;
        }

        if let Some(active_idx) = self.active_tab_index {
            let run_triggered = ctx.input_mut(|i| {
                i.consume_key(Modifiers::COMMAND, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::F5)
            });
            if run_triggered {
                if let Some(tab) = self.tabs.get_mut(active_idx) {
                    tab.query_form.close_autocomplete();
                    if !tab.is_loading {
                        tab.query_form.page_skip = 0;
                        let tid = tab.id;
                        self.spawn_query_for_tab(ctx, tid);
                    }
                }
                return;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W)) {
                self.close_tab_at(active_idx);
            }
        }
    }

    fn render_tab_bar(&mut self, ui: &mut Ui, theme: ThemeMode, lang: Language) {
        let mut switch_to: Option<usize> = None;
        let mut close_idx: Option<usize> = None;
        let mut close_others: Option<usize> = None;
        let mut close_all = false;
        let mut duplicate_idx: Option<usize> = None;

        let tab_h = 28.0_f32;
        let avail_w = ui.available_width().max(200.0);
        let tab_count = self.tabs.len().max(1);
        let tab_w = (avail_w / tab_count as f32).clamp(135.0, avail_w);

        Frame::new()
            .fill(tab_bar_bg(theme))
            .inner_margin(Margin::same(0))
            .show(ui, |ui| {
                ui.set_width(avail_w);
                ScrollArea::horizontal()
                    .id_salt("rumo_tab_bar_scroll")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;

                            let multi_server = self.servers.len() > 1;
                            for (idx, tab) in self.tabs.iter().enumerate() {
                                let is_active = self.active_tab_index == Some(idx);
                                let title = if multi_server {
                                    format!("{} · {} ({})", tab.collection, tab.database, tab.connection_name)
                                } else {
                                    format!("{} — {}", tab.collection, tab.database)
                                };
                                let hover = format!(
                                    "{} / {}.{}",
                                    tab.connection_name, tab.database, tab.collection
                                );

                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(tab_w, tab_h), Sense::click());
                                let resp = resp.on_hover_text(hover);

                                let close_rect = Rect::from_center_size(
                                    pos2(rect.min.x + 14.0, rect.center().y),
                                    vec2(15.0, 15.0),
                                );
                                let hover_close = resp
                                    .hover_pos()
                                    .is_some_and(|p| close_rect.contains(p));
                                let show_close = resp.hovered() || is_active;

                                if ui.is_rect_visible(rect) {
                                    let bg = if is_active {
                                        chrome_bg(theme)
                                    } else if resp.hovered() {
                                        hover_overlay(theme)
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    let p = ui.painter();
                                    if bg != Color32::TRANSPARENT {
                                        p.rect_filled(rect, 0.0_f32, bg);
                                    }

                                    let b_st = Stroke::new(1.0_f32, border_color(theme));
                                    if idx > 0 {
                                        p.line_segment(
                                            [
                                                pos2(rect.min.x, rect.min.y),
                                                pos2(rect.min.x, rect.max.y),
                                            ],
                                            b_st,
                                        );
                                    }
                                    if !is_active {
                                        p.line_segment(
                                            [
                                                pos2(rect.min.x, rect.max.y),
                                                pos2(rect.max.x, rect.max.y),
                                            ],
                                            b_st,
                                        );
                                    }

                                    if show_close {
                                        if hover_close {
                                            p.rect_filled(
                                                close_rect,
                                                egui::CornerRadius::same(4),
                                                hover_overlay(theme),
                                            );
                                        }
                                        p.text(
                                            close_rect.center(),
                                            Align2::CENTER_CENTER,
                                            "×",
                                            egui::FontId::proportional(13.0),
                                            if hover_close {
                                                text_color(theme)
                                            } else {
                                                muted_text_color(theme)
                                            },
                                        );
                                    }

                                    let fg = if is_active {
                                        text_color(theme)
                                    } else {
                                        muted_text_color(theme)
                                    };
                                    let text_clip = Rect::from_min_max(
                                        pos2(rect.min.x + 26.0, rect.min.y),
                                        pos2(rect.max.x - 16.0, rect.max.y),
                                    );
                                    let galley = p.layout_no_wrap(
                                        title,
                                        egui::FontId::proportional(12.2),
                                        fg,
                                    );
                                    let text_x = if galley.size().x <= text_clip.width() {
                                        text_clip.center().x - galley.size().x * 0.5
                                    } else {
                                        text_clip.min.x
                                    };
                                    p.with_clip_rect(text_clip).galley(
                                        pos2(text_x, rect.center().y - galley.size().y * 0.5),
                                        galley,
                                        fg,
                                    );
                                }

                                if resp.clicked() {
                                    let clicked_close = resp
                                        .interact_pointer_pos()
                                        .is_some_and(|p| close_rect.contains(p));
                                    if clicked_close {
                                        close_idx = Some(idx);
                                    } else {
                                        switch_to = Some(idx);
                                    }
                                }
                                if resp.middle_clicked() {
                                    close_idx = Some(idx);
                                }

                                resp.context_menu(|ui| {
                                    style_context_menu(ui, theme);
                                    if ui
                                        .button(lang.t("复制新标签页", "Duplicate Tab"))
                                        .clicked()
                                    {
                                        duplicate_idx = Some(idx);
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button(lang.t("关闭标签页", "Close Tab")).clicked() {
                                        close_idx = Some(idx);
                                        ui.close_menu();
                                    }
                                    if ui
                                        .button(lang.t("关闭其他标签页", "Close Other Tabs"))
                                        .clicked()
                                    {
                                        close_others = Some(idx);
                                        ui.close_menu();
                                    }
                                    if ui
                                        .button(lang.t("关闭全部标签页", "Close All Tabs"))
                                        .clicked()
                                    {
                                        close_all = true;
                                        ui.close_menu();
                                    }
                                });
                            }
                        });
                    });
            });

        if let Some(i) = switch_to {
            self.active_tab_index = Some(i);
            if let Some(t) = self.tabs.get(i) {
                self.selected_server_id = Some(t.connection_id.clone());
                self.selected_collection = Some((
                    t.connection_id.clone(),
                    t.database.clone(),
                    t.collection.clone(),
                ));
            }
        } else if let Some(i) = close_idx {
            self.close_tab_at(i);
        } else if let Some(keep_idx) = close_others {
            if let Some(keep_id) = self.tabs.get(keep_idx).map(|t| t.id) {
                self.tabs.retain(|t| t.id == keep_id);
                self.active_tab_index = if self.tabs.is_empty() { None } else { Some(0) };
                if let Some((cid, db, coll)) = self
                    .active_tab()
                    .map(|t| (t.connection_id.clone(), t.database.clone(), t.collection.clone()))
                {
                    self.selected_server_id = Some(cid.clone());
                    self.selected_collection = Some((cid, db, coll));
                }
                if self.doc_editor.open
                    && self
                        .doc_editor
                        .tab_id
                        .is_some_and(|tid| tid != keep_id)
                {
                    self.doc_editor.open = false;
                    self.doc_editor.is_dirty = false;
                    self.doc_editor.saving = false;
                }
            }
        } else if close_all {
            self.tabs.clear();
            self.active_tab_index = None;
            self.selected_collection = None;
            if self.doc_editor.open && self.doc_editor.tab_id.is_some() {
                self.doc_editor.open = false;
                self.doc_editor.is_dirty = false;
                self.doc_editor.saving = false;
            }
        } else if let Some(i) = duplicate_idx {
            let ctx = ui.ctx().clone();
            self.duplicate_tab(&ctx, i);
        }
    }
}

impl eframe::App for RumoApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_events(ctx);
        let theme = self.sync_theme(ctx);
        let lang = self.current_lang();
        self.sync_window_title(ctx, lang);
        self.handle_shortcuts(ctx);

        let connected_count = self.servers.len();
        let active_server_id = self
            .active_tab()
            .map(|t| t.connection_id.clone())
            .or_else(|| self.selected_server_id.clone())
            .or_else(|| self.servers.first().map(|s| s.session.connection_id.clone()));

        let active_conn_name = active_server_id
            .as_deref()
            .and_then(|id| self.find_server(id))
            .map(|s| s.session.connection_name.clone());

        let active_conn_label = active_server_id
            .as_deref()
            .and_then(|id| self.find_server(id))
            .map(|s| format!("{} ({})", s.session.connection_name, s.session.endpoint_display));

        let active_view_mode = self.active_tab().map(|t| t.result_view_mode);

        let mcp_toolbar_status = McpToolbarStatus {
            running: self.mcp_server.is_some(),
            has_error: self.mcp_error.is_some(),
            dialog_open: self.mcp_dialog.open,
            port: self
                .mcp_server
                .as_ref()
                .map(|s| s.port)
                .unwrap_or_else(|| self.config.mcp.effective_port()),
            writable_connections: self
                .config
                .mcp
                .writable_connection_count(&self.config.connections),
            authorized_connections: self
                .config
                .mcp
                .enabled_connection_count(&self.config.connections),
        };

        let tb = render_toolbar(
            ctx,
            connected_count,
            self.active_tab().is_some(),
            active_conn_name.as_deref(),
            active_view_mode,
            mcp_toolbar_status,
            self.execution_log_window.open,
            theme,
            self.config.theme,
            lang,
            self.config.language,
        );
        if tb.open_connections {
            self.conn_dialog
                .open_with(&self.config.connections, &self.session_passwords, lang);
        }
        if tb.open_mcp {
            self.mcp_dialog.open_with(&self.config.mcp);
        }
        if tb.open_execution_log {
            self.execution_log_window.open_or_focus();
        }
        if let Some(new_mode) = tb.set_view_mode {
            if let Some(idx) = self.active_tab_index {
                if let Some(tab) = self.tabs.get_mut(idx) {
                    tab.result_view_mode = new_mode;
                }
            }
        }
        if tb.disconnect_active {
            if let Some(id) = active_server_id.clone() {
                self.disconnect_server(&id);
            }
        }
        if tb.refresh {
            if let Some(id) = active_server_id.clone() {
                self.spawn_load_databases(ctx, &id);
            }
            if let Some(tab) = self.active_tab() {
                let tid = tab.id;
                let cid = tab.connection_id.clone();
                let db = tab.database.clone();
                let coll = tab.collection.clone();
                let detected_name = extract_collection_target(&tab.query_form.script, &coll)
                    .filter(|d| d.confirmed)
                    .map(|d| d.name);
                self.invalidate_collection_schema(&cid, &db, &coll);
                if let Some(det) = detected_name {
                    self.invalidate_collection_schema(&cid, &db, &det);
                    self.ensure_collection_schema(ctx, &cid, &db, &det);
                } else {
                    self.ensure_collection_schema(ctx, &cid, &db, &coll);
                }
                self.spawn_load_collections(ctx, &cid, db);
                self.spawn_query_for_tab(ctx, tid);
            }
        }
        if tb.new_document {
            if let Some(tab) = self.active_tab() {
                let cid = tab.connection_id.clone();
                let cname = tab.connection_name.clone();
                let tid = tab.id;
                let db = tab.database.clone();
                let coll = tab.collection.clone();
                self.doc_editor.open_insert(cid, cname, Some(tid), db, coll);
            }
        }
        if tb.cycle_theme {
            self.config.theme = self.config.theme.next();
            let _ = self.sync_theme(ctx);
            self.save_config();
        }
        if tb.cycle_language {
            self.config.language = self.config.language.next();
            self.save_config();
        }

        let tab_loading = self.active_tab().is_some_and(|t| t.is_loading);
        let status_is_loading = self.is_connecting || tab_loading;
        let status_loading_text = if self.is_connecting {
            self.connecting_label.clone()
        } else {
            self.active_tab()
                .map(|t| t.loading_text.clone())
                .unwrap_or_default()
        };
        let status_err = self.global_error.as_deref();

        let clear_err = render_status_bar(
            ctx,
            theme,
            lang,
            active_conn_label.as_deref(),
            connected_count,
            status_is_loading,
            &status_loading_text,
            self.status_notice.as_deref(),
            status_err,
        );
        if clear_err {
            self.global_error = None;
        }

        let selected_coll_ref = self
            .selected_collection
            .as_ref()
            .map(|(c, d, coll)| (c.as_str(), d.as_str(), coll.as_str()));
        let active_triple = self
            .active_tab()
            .map(|t| (t.connection_id.clone(), t.database.clone(), t.collection.clone()));
        let active_triple_ref = active_triple
            .as_ref()
            .map(|(c, d, coll)| (c.as_str(), d.as_str(), coll.as_str()));

        let sidebar_allow_kb = !self.has_active_modal();
        let sidebar_action = render_sidebar(
            ctx,
            theme,
            lang,
            &mut self.servers,
            self.selected_server_id.as_deref(),
            &self.config.connections,
            &mut self.sidebar_filter,
            selected_coll_ref,
            active_triple_ref,
            &mut self.sidebar_focused,
            sidebar_allow_kb,
        );
        match sidebar_action {
            SidebarAction::None => {}
            SidebarAction::OpenConnectionManager => {
                self.conn_dialog.open_with(
                    &self.config.connections,
                    &self.session_passwords,
                    lang,
                );
            }
            SidebarAction::QuickConnect(id) => {
                self.start_connect(ctx, &id);
            }
            SidebarAction::SelectServer(id) => {
                self.selected_server_id = Some(id);
                self.selected_collection = None;
            }
            SidebarAction::CreateDatabase(id) => {
                if let Some(server) = self.find_server(&id) {
                    let conn_name = server.session.connection_name.clone();
                    let existing_dbs = server.databases.iter().map(|d| d.name.clone()).collect();
                    self.create_dialog
                        .open_create_database(id, conn_name, existing_dbs);
                }
            }
            SidebarAction::RefreshDatabases(id) => {
                self.spawn_load_databases(ctx, &id);
            }
            SidebarAction::DisconnectServer(id) => {
                self.disconnect_server(&id);
            }
            SidebarAction::CreateCollection {
                connection_id,
                database,
            } => {
                if let Some(server) = self.find_server(&connection_id) {
                    let conn_name = server.session.connection_name.clone();
                    let existing_colls = server
                        .collections_by_db
                        .get(&database)
                        .map(|list| list.iter().map(|c| c.name.clone()).collect())
                        .unwrap_or_default();
                    self.create_dialog.open_create_collection(
                        connection_id,
                        conn_name,
                        database,
                        existing_colls,
                    );
                }
            }
            SidebarAction::LoadCollections {
                connection_id,
                database,
            } => {
                self.spawn_load_collections(ctx, &connection_id, database);
            }
            SidebarAction::SelectCollection {
                connection_id,
                database,
                collection,
            } => {
                self.selected_server_id = Some(connection_id.clone());
                self.selected_collection = Some((connection_id, database, collection));
            }
            SidebarAction::OpenCollection {
                connection_id,
                database,
                collection,
                force_new_tab,
            } => {
                self.open_or_focus_collection_tab(
                    ctx,
                    connection_id,
                    database,
                    collection,
                    force_new_tab,
                );
            }
            SidebarAction::NewDocument {
                connection_id,
                database,
                collection,
            } => {
                let conn_name = self
                    .find_server(&connection_id)
                    .map(|s| s.session.connection_name.clone())
                    .unwrap_or_else(|| connection_id.clone());
                let tid = self
                    .tabs
                    .iter()
                    .find(|t| {
                        t.connection_id == connection_id
                            && t.database == database
                            && t.collection == collection
                    })
                    .map(|t| t.id);
                self.doc_editor
                    .open_insert(connection_id, conn_name, tid, database, collection);
            }
            SidebarAction::ExportCollection {
                connection_id,
                database,
                collection,
            } => {
                let conn_name = self
                    .find_server(&connection_id)
                    .map(|s| s.session.connection_name.clone())
                    .unwrap_or_else(|| connection_id.clone());
                self.transfer_dialog
                    .open_export(connection_id, conn_name, database, collection);
            }
            SidebarAction::ImportCollection {
                connection_id,
                database,
                collection,
            } => {
                let conn_name = self
                    .find_server(&connection_id)
                    .map(|s| s.session.connection_name.clone())
                    .unwrap_or_else(|| connection_id.clone());
                self.transfer_dialog
                    .open_import(connection_id, conn_name, database, collection);
            }
        }

        let allow_keyboard_nav = !self.has_active_modal() && !self.sidebar_focused;

        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(canvas_bg(theme))
                    .inner_margin(Margin::same(0)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;

                if !self.tabs.is_empty() {
                    self.render_tab_bar(ui, theme, lang);
                }

                let Some(active_idx) = self.active_tab_index.filter(|&i| i < self.tabs.len())
                else {
                    ui.add_space(72.0);
                    ui.vertical_centered(|ui| {
                        ui.add(
                            egui::Image::new((self.logo_texture.id(), vec2(58.0, 58.0))),
                        );
                        ui.add_space(10.0);
                        let mut title_job = egui::text::LayoutJob::default();
                        let main_fmt = egui::TextFormat {
                            font_id: egui::FontId::proportional(17.5),
                            color: text_color(theme),
                            ..Default::default()
                        };
                        let muted_fmt = egui::TextFormat {
                            font_id: egui::FontId::proportional(14.5),
                            color: muted_text_color(theme),
                            ..Default::default()
                        };
                        let rust_color = match theme {
                            ThemeMode::Light => Color32::from_rgb(218, 92, 34),
                            ThemeMode::Dark => Color32::from_rgb(245, 132, 74),
                        };
                        let ru_fmt = egui::TextFormat {
                            font_id: egui::FontId::proportional(14.5),
                            color: rust_color,
                            ..Default::default()
                        };
                        let mo_color = robo_green(theme);
                        let mo_fmt = egui::TextFormat {
                            font_id: egui::FontId::proportional(14.5),
                            color: mo_color,
                            ..Default::default()
                        };
                        title_job.append("Rumo", 0.0, main_fmt);
                        title_job.append(" (", 0.0, muted_fmt.clone());
                        title_job.append("Ru", 0.0, ru_fmt);
                        title_job.append("st + ", 0.0, muted_fmt.clone());
                        title_job.append("Mo", 0.0, mo_fmt);
                        title_job.append("ngo)", 0.0, muted_fmt);
                        ui.label(title_job);
                        ui.add_space(6.0);
                        let tip = if self.servers.is_empty() {
                            lang.t(
                                "请点击左上角「连接」管理并连接一个或多个 MongoDB 实例",
                                "Click \"Connect\" to connect to one or more MongoDB servers",
                            )
                        } else {
                            lang.t(
                                "请从左侧「连接浏览」展开数据库并双击集合以打开标签页",
                                "Expand a database in the Explorer and double-click a collection to open a tab",
                            )
                        };
                        ui.label(RichText::new(tip).color(muted_text_color(theme)));
                        if self.servers.is_empty() {
                            ui.add_space(12.0);
                            if ui
                                .add(crate::ui::theme::primary_button(
                                    lang.t("打开连接管理器", "Open Connections"),
                                    theme,
                                ))
                                .clicked()
                            {
                                self.conn_dialog.open_with(
                                    &self.config.connections,
                                    &self.session_passwords,
                                    lang,
                                );
                            }
                        }
                    });
                    return;
                };

                let total_h = ui.available_height();
                let max_query_h = (total_h - 170.0).max(QUERY_PANE_MIN_H);
                let auto_max_h = max_query_h.min(QUERY_PANE_AUTO_MAX_H);

                let (conn_id, db, coll, detected_coll) = {
                    let tab = &self.tabs[active_idx];
                    let det = extract_collection_target(&tab.query_form.script, &tab.collection);
                    (
                        tab.connection_id.clone(),
                        tab.database.clone(),
                        tab.collection.clone(),
                        det,
                    )
                };
                if let Some(ref det) = detected_coll {
                    if det.confirmed {
                        self.ensure_collection_schema(ctx, &conn_id, &db, &det.name);
                    }
                }
                let available_collections: Vec<String> = self
                    .find_server(&conn_id)
                    .and_then(|s| s.collections_by_db.get(&db))
                    .map(|list| list.iter().map(|c| c.name.clone()).collect())
                    .unwrap_or_default();
                let schema_key = detected_coll
                    .as_ref()
                    .filter(|d| d.confirmed)
                    .map(|d| (conn_id.clone(), db.clone(), d.name.clone()));

                let (tab_id, conn_name, res_action, query_run_requested);
                {
                    let schema_ref = schema_key
                        .as_ref()
                        .and_then(|k| self.schema_cache.get(k));
                    let tab = &mut self.tabs[active_idx];
                    tab_id = tab.id;
                    conn_name = tab.connection_name.clone();
                    tab.query_pane_height = tab.query_pane_height.clamp(QUERY_PANE_MIN_H, max_query_h);

                    let q_out = render_query_bar(
                        ui,
                        tab.id,
                        &mut tab.query_form,
                        &tab.connection_name,
                        &tab.database,
                        &tab.collection,
                        detected_coll.as_ref(),
                        &available_collections,
                        schema_ref,
                        tab.is_loading,
                        tab.query_pane_height,
                        theme,
                        lang,
                    );
                    query_run_requested = q_out.run_requested;
                    let auto_h = q_out
                        .suggested_pane_height
                        .clamp(QUERY_PANE_MIN_H, auto_max_h);

                    if !tab.query_height_manual {
                        if (auto_h - tab.query_pane_height).abs() > 0.5 {
                            tab.query_pane_height = auto_h;
                            ctx.request_repaint();
                        }
                    } else if auto_h > tab.last_auto_query_h + 1.0 && auto_h > tab.query_pane_height {
                        tab.query_pane_height = auto_h;
                        ctx.request_repaint();
                    }
                    tab.last_auto_query_h = auto_h;

                    let (split_rect, split_resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), 4.0),
                        Sense::click_and_drag(),
                    );
                    if split_resp.hovered() || split_resp.dragged() {
                        ctx.set_cursor_icon(CursorIcon::ResizeVertical);
                    }
                    if split_resp.dragged() {
                        tab.query_pane_height =
                            (tab.query_pane_height + split_resp.drag_delta().y)
                                .clamp(QUERY_PANE_MIN_H, max_query_h);
                        tab.query_height_manual = true;
                    } else if split_resp.double_clicked() {
                        tab.query_height_manual = false;
                        tab.query_pane_height = auto_h;
                    }
                    let mid_y = split_rect.center().y;
                    ui.painter().line_segment(
                        [
                            pos2(split_rect.min.x, mid_y),
                            pos2(split_rect.max.x, mid_y),
                        ],
                        Stroke::new(1.0_f32, border_color(theme)),
                    );

                    res_action = render_result_view(
                        ui,
                        tab.id,
                        tab.query_result.as_ref(),
                        tab.result_view_mode,
                        &mut tab.query_form.limit,
                        &mut tab.selected_doc_index,
                        &mut tab.selected_tree_path,
                        &mut tab.tree_expanded_nodes,
                        tab.is_loading,
                        allow_keyboard_nav,
                        theme,
                        lang,
                    );
                }

                if query_run_requested {
                    if let Some(tab) = self.tabs.get_mut(active_idx) {
                        if !tab.is_loading {
                            tab.query_form.page_skip = 0;
                            let tid = tab.id;
                            self.spawn_query_for_tab(ctx, tid);
                        }
                    }
                }

                match res_action {
                    ResultAction::None => {}
                    ResultAction::NewDocument => {
                        self.doc_editor
                            .open_insert(conn_id, conn_name, Some(tab_id), db, coll);
                    }
                    ResultAction::EditDocument(idx) => {
                        self.open_edit_for_active_tab(idx);
                    }
                    ResultAction::DeleteDocument(idx) => {
                        self.request_delete_for_active_tab(idx);
                    }
                    ResultAction::CopyJson(idx) => {
                        self.copy_json_for_active_tab(ctx, idx);
                    }
                    ResultAction::CopiedField(kind) => {
                        let msg = match kind {
                            "name" => lang.t("已复制字段名", "Copied field name"),
                            _ => lang.t("已复制字段值", "Copied field value"),
                        };
                        self.set_notice(msg);
                    }
                    ResultAction::AddFilterCondition(entry) => {
                        if let Some(tab) = self.tabs.get_mut(active_idx) {
                            let merged = merge_condition_into_script(
                                &tab.query_form.script,
                                &tab.collection,
                                &entry,
                            );
                            tab.query_form.script = merged;
                            tab.query_form.format_error = None;
                            tab.query_form.close_autocomplete();
                        }
                        self.set_notice(lang.t(
                            "已添加条件到查询语句",
                            "Added condition to query",
                        ));
                        ctx.request_repaint();
                    }
                    ResultAction::PrevPage => {
                        if let Some(tab) = self.tabs.get_mut(active_idx) {
                            let step = tab
                                .query_result
                                .as_ref()
                                .map(|r| r.limit.max(1) as u64)
                                .unwrap_or_else(|| tab.query_form.limit.max(1) as u64);
                            tab.query_form.page_skip = tab.query_form.page_skip.saturating_sub(step);
                        }
                        self.spawn_query_for_tab(ctx, tab_id);
                    }
                    ResultAction::NextPage => {
                        if let Some(tab) = self.tabs.get_mut(active_idx) {
                            let step = tab
                                .query_result
                                .as_ref()
                                .map(|r| r.limit.max(1) as u64)
                                .unwrap_or_else(|| tab.query_form.limit.max(1) as u64);
                            tab.query_form.page_skip = tab.query_form.page_skip.saturating_add(step);
                        }
                        self.spawn_query_for_tab(ctx, tab_id);
                    }
                    ResultAction::Refresh => {
                        self.invalidate_collection_schema(&conn_id, &db, &coll);
                        if let Some(ref det) = detected_coll {
                            if det.confirmed {
                                self.invalidate_collection_schema(&conn_id, &db, &det.name);
                                self.ensure_collection_schema(ctx, &conn_id, &db, &det.name);
                            }
                        } else {
                            self.ensure_collection_schema(ctx, &conn_id, &db, &coll);
                        }
                        self.spawn_query_for_tab(ctx, tab_id);
                    }
                    ResultAction::LimitCommitted => {
                        if let Some(tab) = self.tabs.get_mut(active_idx) {
                            tab.query_form.page_skip = 0;
                        }
                        self.spawn_query_for_tab(ctx, tab_id);
                    }
                }
            });

        let editor_action = render_document_editor(
            ctx,
            &mut self.doc_editor,
            &self.app_icon,
            theme,
            self.config.theme,
            lang,
        );

        match editor_action {
            DocumentEditorAction::None => {}
            DocumentEditorAction::Close => {
                self.doc_editor.is_dirty = false;
            }
            DocumentEditorAction::SaveInsert {
                connection_id,
                tab_id,
                database,
                collection,
                json_text,
            } => {
                let editor_session_id = self.doc_editor.session_id;
                if let Some(session) = self.find_server(&connection_id).map(|s| s.session.clone()) {
                    let tx = self.tx.clone();
                    let ctx_clone = ctx.clone();
                    let notice = lang.t("文档新增成功", "Document inserted").to_string();
                    let conn_name = session.connection_name.clone();
                    self.rt.spawn(async move {
                        let executed_at = Utc::now();
                        let started = Instant::now();
                        let statement = format_insert_one_statement(&collection, &json_text);
                        let result =
                            insert_document(&session.client, &database, &collection, &json_text)
                                .await
                                .map(|_| ())
                                .map_err(|e| sanitize_error_message(&e.to_string()));
                        let elapsed_ms = started.elapsed().as_millis() as u64;
                        let log_entry = ExecutionLogEntry::new(
                            executed_at,
                            connection_id.clone(),
                            conn_name,
                            database.clone(),
                            collection.clone(),
                            "insertOne".to_string(),
                            ExecutionSource::InsertDocument,
                            statement,
                            result.is_ok(),
                            elapsed_ms,
                            if result.is_ok() { Some(1) } else { None },
                            result.as_ref().err().cloned(),
                        );
                        let _ = tx.send(WorkerEvent::DocumentSaved {
                            editor_session_id,
                            tab_id,
                            connection_id,
                            database,
                            collection,
                            notice,
                            result,
                            refresh_tab: true,
                            log_entry: Some(log_entry),
                        });
                        ctx_clone.request_repaint();
                    });
                } else {
                    let msg = lang
                        .t("连接已断开，无法插入文档", "Connection lost; cannot insert document")
                        .to_string();
                    self.doc_editor.saving = false;
                    self.doc_editor.validation_error = Some(msg.clone());
                    self.set_error(msg);
                }
            }
            DocumentEditorAction::SaveEdit {
                connection_id,
                tab_id,
                database,
                collection,
                original_id,
                original_doc,
                is_projected,
                json_text,
            } => {
                let editor_session_id = self.doc_editor.session_id;
                if let Some(session) = self.find_server(&connection_id).map(|s| s.session.clone()) {
                    let tx = self.tx.clone();
                    let ctx_clone = ctx.clone();
                    let updated_notice = lang.t("文档更新成功", "Document updated").to_string();
                    let unchanged_notice = lang
                        .t("文档未发生变化，未执行更新", "No changes detected, update skipped")
                        .to_string();
                    let conn_name = session.connection_name.clone();
                    self.rt.spawn(async move {
                        let executed_at = Utc::now();
                        let started = Instant::now();
                        let planned = describe_document_update_statement(
                            &collection,
                            original_id.as_ref(),
                            original_doc.as_ref(),
                            &json_text,
                        );
                        let outcome = update_document_safely(
                            &session.client,
                            &database,
                            &collection,
                            original_id.as_ref(),
                            original_doc.as_ref(),
                            is_projected,
                            &json_text,
                        )
                        .await
                        .map_err(|e| sanitize_error_message(&e.to_string()));
                        let elapsed_ms = started.elapsed().as_millis() as u64;
                        let (notice, refresh_tab, result, log_entry) = match outcome {
                            Ok(DocumentUpdateOutcome::Updated) => {
                                let (op, stmt) = planned.unwrap_or_else(|| {
                                    ("updateOne", json_text.trim().to_string())
                                });
                                let entry = ExecutionLogEntry::new(
                                    executed_at,
                                    connection_id.clone(),
                                    conn_name,
                                    database.clone(),
                                    collection.clone(),
                                    op.to_string(),
                                    ExecutionSource::UpdateDocument,
                                    stmt,
                                    true,
                                    elapsed_ms,
                                    Some(1),
                                    None,
                                );
                                (updated_notice, true, Ok(()), Some(entry))
                            }
                            Ok(DocumentUpdateOutcome::NoChanges) => {
                                (unchanged_notice, false, Ok(()), None)
                            }
                            Err(e) => {
                                let (op, stmt) = planned.unwrap_or_else(|| {
                                    ("updateOne", json_text.trim().to_string())
                                });
                                let entry = ExecutionLogEntry::new(
                                    executed_at,
                                    connection_id.clone(),
                                    conn_name,
                                    database.clone(),
                                    collection.clone(),
                                    op.to_string(),
                                    ExecutionSource::UpdateDocument,
                                    stmt,
                                    false,
                                    elapsed_ms,
                                    None,
                                    Some(e.clone()),
                                );
                                (updated_notice, false, Err(e), Some(entry))
                            }
                        };
                        let _ = tx.send(WorkerEvent::DocumentSaved {
                            editor_session_id,
                            tab_id,
                            connection_id,
                            database,
                            collection,
                            notice,
                            result,
                            refresh_tab,
                            log_entry,
                        });
                        ctx_clone.request_repaint();
                    });
                } else {
                    let msg = lang
                        .t("连接已断开，无法保存文档", "Connection lost; cannot save document")
                        .to_string();
                    self.doc_editor.saving = false;
                    self.doc_editor.validation_error = Some(msg.clone());
                    self.set_error(msg);
                }
            }
        }

        let has_top_modal = self.confirm_action.is_some() || self.query_error_dialog.open;
        let connected_ids: HashSet<String> = self
            .servers
            .iter()
            .map(|s| s.session.connection_id.clone())
            .collect();
        let conn_action = render_connection_dialog(
            ctx,
            &mut self.conn_dialog,
            &self.config.connections,
            &connected_ids,
            &self.session_passwords,
            self.is_connecting,
            has_top_modal,
            theme,
            lang,
        );
        match conn_action {
            ConnectionDialogAction::None => {}
            ConnectionDialogAction::SaveProfile {
                profile,
                runtime_password,
                and_connect,
            } => {
                let id = profile.id.clone();
                let new_name = profile.name.clone();
                let prev_pw = self.session_passwords.get(&id).cloned();
                let params_changed = self
                    .config
                    .connections
                    .iter()
                    .find(|c| c.id == id)
                    .is_some_and(|old| !old.connection_params_equal(&profile) || prev_pw != runtime_password);

                if let Some(existing) = self.config.connections.iter_mut().find(|c| c.id == id) {
                    *existing = profile;
                } else {
                    self.config.connections.push(profile);
                }

                if params_changed && and_connect && self.find_server(&id).is_some() {
                    self.disconnect_server(&id);
                } else if let Some(srv) = self.find_server_mut(&id) {
                    srv.session.connection_name = new_name.clone();
                    for tab in &mut self.tabs {
                        if tab.connection_id == id {
                            tab.connection_name = new_name.clone();
                        }
                    }
                }

                if let Some(pw) = runtime_password {
                    if !pw.is_empty() {
                        self.session_passwords.insert(id.clone(), pw);
                    } else {
                        self.session_passwords.remove(&id);
                    }
                } else {
                    self.session_passwords.remove(&id);
                }

                self.invalidate_mcp_session(&id);
                self.save_config();
                self.set_notice(lang.t("连接配置已保存", "Connection saved"));

                if and_connect {
                    self.start_connect(ctx, &id);
                }
            }
            ConnectionDialogAction::DeleteRequested(id) => {
                if let Some(p) = self.config.connections.iter().find(|c| c.id == id) {
                    self.confirm_action = Some(ConfirmAction::DeleteConnection {
                        connection_id: p.id.clone(),
                        connection_name: p.name.clone(),
                    });
                }
            }
            ConnectionDialogAction::TestConnection {
                profile,
                runtime_password,
            } => {
                self.spawn_test_connection(ctx, profile, runtime_password);
            }
            ConnectionDialogAction::ConnectSelected(id) => {
                self.start_connect(ctx, &id);
            }
            ConnectionDialogAction::SubmitPromptPassword {
                profile_id,
                password,
                remember,
            } => {
                if !password.is_empty() {
                    self.session_passwords
                        .insert(profile_id.clone(), password.clone());
                    self.sync_mcp_snapshot();
                    if remember {
                        if let Some(p) = self
                            .config
                            .connections
                            .iter_mut()
                            .find(|c| c.id == profile_id)
                        {
                            p.remember_password = true;
                            p.password = Some(password);
                        }
                        self.save_config();
                    }
                }
                self.start_connect(ctx, &profile_id);
            }
            ConnectionDialogAction::CancelPromptPassword => {}
        }

        let create_action = render_create_dialog(ctx, &mut self.create_dialog, theme, lang);
        match create_action {
            CreateDialogAction::None => {}
            CreateDialogAction::Cancel => {
                if !self.create_dialog.is_submitting {
                    self.create_dialog.close();
                }
            }
            CreateDialogAction::Submit {
                connection_id,
                database,
                collection,
                created_database,
            } => {
                if let Some(session) = self.find_server(&connection_id).map(|s| s.session.clone()) {
                    let req_id = self.next_req_id();
                    self.create_dialog.active_req_id = req_id;
                    self.create_dialog.is_submitting = true;
                    self.create_dialog.error = None;

                    let tx = self.tx.clone();
                    let ctx_clone = ctx.clone();
                    let conn_name = session.connection_name.clone();
                    self.rt.spawn(async move {
                        let executed_at = Utc::now();
                        let started = Instant::now();
                        let statement = format_create_collection_statement(&collection);
                        let result = session
                            .create_collection(&database, &collection)
                            .await
                            .map_err(|e| sanitize_error_message(&e.to_string()));
                        let elapsed_ms = started.elapsed().as_millis() as u64;
                        let log_entry = ExecutionLogEntry::new(
                            executed_at,
                            connection_id.clone(),
                            conn_name,
                            database.clone(),
                            collection.clone(),
                            "createCollection".to_string(),
                            ExecutionSource::CreateCollection,
                            statement,
                            result.is_ok(),
                            elapsed_ms,
                            None,
                            result.as_ref().err().cloned(),
                        );
                        let _ = tx.send(WorkerEvent::CollectionCreated {
                            request_id: req_id,
                            connection_id,
                            database,
                            collection,
                            created_database,
                            result,
                            log_entry: Some(log_entry),
                        });
                        ctx_clone.request_repaint();
                    });
                } else {
                    self.create_dialog.error = Some(
                        lang.t(
                            "连接已断开，请重新连接后再创建",
                            "Connection lost; reconnect before creating",
                        )
                        .to_string(),
                    );
                }
            }
        }

        let outcome = render_confirm_dialog(ctx, self.confirm_action.as_ref(), theme, lang);
        match outcome {
            ConfirmOutcome::None => {}
            ConfirmOutcome::Cancelled => {
                self.confirm_action = None;
            }
            ConfirmOutcome::Confirmed(ConfirmAction::DeleteConnection { connection_id, .. }) => {
                self.confirm_action = None;
                if self.active_connect_profile_id.as_deref() == Some(connection_id.as_str()) {
                    let _ = self.next_req_id();
                    self.active_connect_req = self.request_seq;
                    self.active_connect_profile_id = None;
                    self.is_connecting = false;
                    self.connecting_label.clear();
                }
                self.disconnect_server(&connection_id);
                self.invalidate_mcp_session(&connection_id);
                self.mcp_db_req_ids.remove(&connection_id);
                self.mcp_dialog.loading_databases.remove(&connection_id);
                self.mcp_dialog.custom_db_inputs.remove(&connection_id);
                self.mcp_dialog.fetched_databases.remove(&connection_id);
                self.mcp_dialog.load_errors.remove(&connection_id);
                self.mcp_dialog.expanded_connections.remove(&connection_id);
                self.config.connections.retain(|c| c.id != connection_id);
                self.session_passwords.remove(&connection_id);
                if self.conn_dialog.selected_id.as_deref() == Some(connection_id.as_str()) {
                    if let Some(first) = self.config.connections.first() {
                        let cached = self.session_passwords.get(&first.id).map(|s| s.as_str());
                        self.conn_dialog.load_profile_into_draft(first, cached);
                    } else {
                        self.conn_dialog.begin_new_draft(lang);
                    }
                }
                self.save_config();
                self.set_notice(lang.t("已删除连接配置", "Connection removed"));
            }
            ConfirmOutcome::Confirmed(ConfirmAction::DeleteDocument {
                connection_id,
                tab_id,
                database,
                collection,
                id,
            }) => {
                self.confirm_action = None;
                if let Some(session) = self.find_server(&connection_id).map(|s| s.session.clone()) {
                    let tx = self.tx.clone();
                    let ctx_clone = ctx.clone();
                    let notice = lang.t("文档已删除", "Document deleted").to_string();
                    let conn_name = session.connection_name.clone();
                    self.rt.spawn(async move {
                        let executed_at = Utc::now();
                        let started = Instant::now();
                        let statement = format_delete_one_statement(&collection, &id);
                        let result =
                            delete_document(&session.client, &database, &collection, &id)
                                .await
                                .map_err(|e| sanitize_error_message(&e.to_string()));
                        let elapsed_ms = started.elapsed().as_millis() as u64;
                        let log_entry = ExecutionLogEntry::new(
                            executed_at,
                            connection_id,
                            conn_name,
                            database,
                            collection,
                            "deleteOne".to_string(),
                            ExecutionSource::DeleteDocument,
                            statement,
                            result.is_ok(),
                            elapsed_ms,
                            if result.is_ok() { Some(1) } else { None },
                            result.as_ref().err().cloned(),
                        );
                        let _ = tx.send(WorkerEvent::DocumentDeleted {
                            tab_id,
                            notice,
                            result,
                            log_entry: Some(log_entry),
                        });
                        ctx_clone.request_repaint();
                    });
                } else {
                    self.set_error(
                        lang.t("连接已断开，无法删除文档", "Connection lost; cannot delete document")
                            .to_string(),
                    );
                }
            }
        }

        let has_top_modal = self.confirm_action.is_some() || self.query_error_dialog.open;
        let transfer_action = render_transfer_dialog(
            ctx,
            &mut self.transfer_dialog,
            has_top_modal,
            theme,
            lang,
        );
        match transfer_action {
            TransferDialogAction::None => {}
            TransferDialogAction::CancelRunning => {
                self.transfer_dialog.cancel_active();
            }
            TransferDialogAction::StartExport(opts) => {
                let conn_id = self.transfer_dialog.connection_id.clone();
                if let Some(session) = self.find_server(&conn_id).map(|s| s.session.clone()) {
                    let req_id = self.next_req_id();
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.transfer_dialog.active_req_id = req_id;
                    self.transfer_dialog.is_running = true;
                    self.transfer_dialog.cancel_flag = Some(Arc::clone(&cancel));
                    self.transfer_dialog.progress = TransferProgress::default();
                    self.transfer_dialog.export_report = None;
                    self.transfer_dialog.error = None;

                    let tx = self.tx.clone();
                    let tx_prog = self.tx.clone();
                    let ctx_clone = ctx.clone();
                    let ctx_prog = ctx.clone();
                    self.rt.spawn(async move {
                        let result = export_collection(&session.client, opts, cancel, |prog| {
                            let _ = tx_prog.send(WorkerEvent::TransferProgress {
                                request_id: req_id,
                                progress: prog,
                            });
                            ctx_prog.request_repaint();
                        })
                        .await
                        .map_err(|e| sanitize_error_message(&e.to_string()));
                        let _ = tx.send(WorkerEvent::ExportFinished {
                            request_id: req_id,
                            result,
                        });
                        ctx_clone.request_repaint();
                    });
                } else {
                    self.transfer_dialog.error = Some(
                        lang.t("连接已断开，请重新连接后再导出", "Connection lost; reconnect before exporting")
                            .to_string(),
                    );
                }
            }
            TransferDialogAction::StartImport(opts) => {
                let conn_id = self.transfer_dialog.connection_id.clone();
                let db = opts.database.clone();
                let coll = opts.collection.clone();
                if let Some(session) = self.find_server(&conn_id).map(|s| s.session.clone()) {
                    let req_id = self.next_req_id();
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.transfer_dialog.active_req_id = req_id;
                    self.transfer_dialog.is_running = true;
                    self.transfer_dialog.cancel_flag = Some(Arc::clone(&cancel));
                    self.transfer_dialog.progress = TransferProgress::default();
                    self.transfer_dialog.import_report = None;
                    self.transfer_dialog.error = None;

                    let tx = self.tx.clone();
                    let tx_prog = self.tx.clone();
                    let ctx_clone = ctx.clone();
                    let ctx_prog = ctx.clone();
                    self.rt.spawn(async move {
                        let result = import_collection(&session.client, opts, cancel, |prog| {
                            let _ = tx_prog.send(WorkerEvent::TransferProgress {
                                request_id: req_id,
                                progress: prog,
                            });
                            ctx_prog.request_repaint();
                        })
                        .await
                        .map_err(|e| sanitize_error_message(&e.to_string()));
                        let _ = tx.send(WorkerEvent::ImportFinished {
                            request_id: req_id,
                            connection_id: conn_id,
                            database: db,
                            collection: coll,
                            result,
                        });
                        ctx_clone.request_repaint();
                    });
                } else {
                    self.transfer_dialog.error = Some(
                        lang.t("连接已断开，请重新连接后再导入", "Connection lost; reconnect before importing")
                            .to_string(),
                    );
                }
            }
        }

        render_query_error_dialog(ctx, &mut self.query_error_dialog, theme, lang);

        let has_top_modal = self.confirm_action.is_some() || self.query_error_dialog.open;
        let mcp_action = render_mcp_dialog(
            ctx,
            &mut self.mcp_dialog,
            &mut self.config.mcp,
            &self.config.connections,
            &self.servers,
            self.mcp_server.is_some(),
            self.mcp_server.as_ref().map(|s| s.port),
            self.mcp_error.as_deref(),
            has_top_modal,
            theme,
            lang,
        );
        match mcp_action {
            McpDialogAction::None => {}
            McpDialogAction::ToggleEnabled { enable, port } => {
                self.config.mcp.port = port;
                self.config.mcp.enabled = enable;
                self.save_config();
                if enable {
                    self.start_mcp_server();
                    if let Some(handle) = &self.mcp_server {
                        let url = handle.endpoint_url();
                        let msg = match lang {
                            Language::Zh => format!("本地 MCP 服务已开启: {url}"),
                            Language::En => format!("Local MCP server started: {url}"),
                        };
                        self.set_notice(msg);
                    }
                } else {
                    self.stop_mcp_server();
                    self.set_notice(lang.t("本地 MCP 服务已关闭", "Local MCP server stopped"));
                }
            }
            McpDialogAction::ApplyPort(port) => {
                self.config.mcp.port = port;
                self.save_config();
                if self.config.mcp.enabled {
                    self.start_mcp_server();
                    if let Some(handle) = &self.mcp_server {
                        let url = handle.endpoint_url();
                        let msg = match lang {
                            Language::Zh => format!("MCP 端口已更新并重启: {url}"),
                            Language::En => format!("MCP restarted on {url}"),
                        };
                        self.set_notice(msg);
                    }
                }
            }
            McpDialogAction::ScopeChanged => {
                self.save_config();
            }
            McpDialogAction::LoadDatabases(conn_id) => {
                self.spawn_mcp_load_databases(ctx, &conn_id);
            }
            McpDialogAction::CopyUrl => {
                let url = self
                    .mcp_server
                    .as_ref()
                    .map(McpServerHandle::endpoint_url)
                    .unwrap_or_else(|| self.config.mcp.endpoint_url());
                ctx.copy_text(url);
                self.set_notice(lang.t("已复制 MCP 服务地址", "Copied MCP endpoint URL"));
            }
            McpDialogAction::CopyClientJson => {
                let port = self
                    .mcp_server
                    .as_ref()
                    .map(|s| s.port)
                    .unwrap_or_else(|| self.config.mcp.effective_port());
                let json = build_client_config_json_for_port(port);
                ctx.copy_text(json);
                self.set_notice(lang.t(
                    "已复制 MCP 客户端配置 JSON",
                    "Copied MCP client config JSON",
                ));
            }
        }

        let log_action = render_execution_log_window(
            ctx,
            &mut self.execution_log_window,
            &self.execution_logs,
            &connected_ids,
            &self.app_icon,
            theme,
            self.config.theme,
            lang,
        );
        match log_action {
            ExecutionLogAction::None => {}
            ExecutionLogAction::OpenInQueryTab {
                connection_id,
                database,
                collection,
                statement,
            } => {
                self.load_statement_into_query_tab(
                    ctx,
                    connection_id,
                    database,
                    collection,
                    statement,
                );
            }
            ExecutionLogAction::ClearDay(date) => {
                if let Err(e) = self.execution_log_store.clear_day(date) {
                    self.set_error(format!("{e}"));
                } else {
                    self.execution_logs
                        .retain(|entry| entry.local_date() != date);
                    let notice = match lang {
                        Language::Zh => {
                            format!("已清空 {} 的执行日志", date.format("%Y-%m-%d"))
                        }
                        Language::En => {
                            format!("Cleared execution logs for {}", date.format("%Y-%m-%d"))
                        }
                    };
                    self.set_notice(notice);
                }
            }
            ExecutionLogAction::ClearAll => {
                if let Err(e) = self.execution_log_store.clear_all() {
                    self.set_error(format!("{e}"));
                } else {
                    self.execution_logs.clear();
                    self.set_notice(lang.t("已清空全部执行日志", "Cleared all execution logs"));
                }
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.transfer_dialog.cancel_active();
        self.stop_mcp_server();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn make_test_app(ctx: &egui::Context) -> (RumoApp, tempfile::TempDir) {
        let dir = tempdir().expect("tempdir");
        let config_store = ConfigStore::with_path(dir.path().join("connections.json"));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, rx) = mpsc::channel();
        let app_icon = Arc::new(IconData {
            rgba: vec![0, 0, 0, 255],
            width: 1,
            height: 1,
        });
        let logo_img = ColorImage::from_rgba_unmultiplied([1, 1], &app_icon.rgba);
        let logo_texture = ctx.load_texture("test_logo", logo_img, TextureOptions::LINEAR);

        let app = RumoApp {
            rt,
            tx,
            rx,
            config_store,
            config: AppConfig::default(),
            system_lang: Language::Zh,
            applied_theme: Some(ThemeMode::Light),
            applied_window_theme: None,
            last_window_title: String::new(),
            app_icon,
            logo_texture,
            session_passwords: HashMap::new(),
            servers: Vec::new(),
            selected_server_id: None,
            selected_collection: None,
            sidebar_focused: false,
            sidebar_filter: String::new(),
            tabs: Vec::new(),
            active_tab_index: None,
            next_tab_id: 1,
            request_seq: 0,
            active_connect_req: 0,
            active_connect_profile_id: None,
            is_connecting: false,
            connecting_label: String::new(),
            status_notice: None,
            global_error: None,
            conn_dialog: ConnectionDialogState::default(),
            create_dialog: CreateDialogState::default(),
            doc_editor: DocumentEditorState::default(),
            confirm_action: None,
            transfer_dialog: TransferDialogState::default(),
            query_error_dialog: QueryErrorDialogState::default(),
            execution_log_store: ExecutionLogStore::with_dir(dir.path().join("execution_logs")),
            execution_logs: Vec::new(),
            next_log_seq: 1,
            execution_log_window: ExecutionLogWindowState::default(),
            mcp_dialog: McpDialogState::default(),
            mcp_state: Arc::new(McpSharedState::new(
                McpRuntimeSnapshot::default(),
                Arc::new(|_| {}),
            )),
            mcp_server: None,
            mcp_error: None,
            mcp_db_req_ids: HashMap::new(),
            schema_cache: HashMap::new(),
            schema_loading: HashSet::new(),
            schema_req_ids: HashMap::new(),
        };
        (app, dir)
    }

    #[test]
    fn query_execution_error_opens_modal_without_showing_in_status_bar() {
        let ctx = egui::Context::default();
        let (mut app, _dir) = make_test_app(&ctx);

        let mut query_form = QueryFormState::new("users", 50);
        query_form.script = "db.orders.find({ $badOp: 1 })".to_string();
        app.tabs.push(QueryTab {
            id: 1,
            connection_id: "conn-1".into(),
            connection_name: "local".into(),
            database: "shop".into(),
            collection: "users".into(),
            query_form,
            query_pane_height: QUERY_PANE_MIN_H,
            query_height_manual: false,
            last_auto_query_h: QUERY_PANE_MIN_H,
            result_view_mode: ResultViewMode::Tree,
            query_result: None,
            selected_doc_index: None,
            selected_tree_path: None,
            tree_expanded_nodes: HashSet::new(),
            active_query_req: 7,
            is_loading: true,
            loading_text: "正在查询 shop.users...".into(),
        });
        app.active_tab_index = Some(0);
        app.global_error = Some("旧的全局错误".into());

        let err_msg = "查询 `shop.orders` 失败: unknown top level operator: $badOp";
        app.tx
            .send(WorkerEvent::QueryFinished {
                tab_id: 1,
                request_id: 7,
                result: Err(err_msg.to_string()),
                log_entry: Some(ExecutionLogEntry::new(
                    Utc::now(),
                    "conn-1".into(),
                    "local".into(),
                    "shop".into(),
                    "orders".into(),
                    "find".into(),
                    ExecutionSource::Query,
                    "db.orders.find({ $badOp: 1 })".into(),
                    false,
                    9,
                    None,
                    Some(err_msg.to_string()),
                )),
            })
            .unwrap();

        app.process_events(&ctx);

        assert!(!app.tabs[0].is_loading);
        assert!(app.query_error_dialog.open);
        assert_eq!(app.query_error_dialog.connection_name, "local");
        assert_eq!(app.query_error_dialog.database, "shop");
        assert_eq!(app.query_error_dialog.collection, "orders");
        assert_eq!(app.query_error_dialog.message, err_msg);
        assert!(
            app.global_error.is_none(),
            "statement execution errors must not populate global_error / bottom status bar"
        );
        assert!(app.has_active_modal());

        let status_out = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
                ..Default::default()
            },
            |ctx| {
                let _ = render_status_bar(
                    ctx,
                    ThemeMode::Light,
                    Language::Zh,
                    Some("local (127.0.0.1:27017)"),
                    1,
                    false,
                    "",
                    app.status_notice.as_deref(),
                    app.global_error.as_deref(),
                );
            },
        );
        let status_texts: Vec<String> = status_out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) => Some(ts.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            status_texts
                .iter()
                .all(|t| !t.contains("$badOp") && !t.contains("错误:")),
            "bottom status bar must not show error text, got: {status_texts:?}"
        );

        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
                events: vec![egui::Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| {
                app.handle_shortcuts(ctx);
            },
        );
        assert!(!app.query_error_dialog.open);
        assert!(!app.has_active_modal());
        assert_eq!(app.execution_logs.len(), 1);
        assert!(!app.execution_logs[0].success);
        assert_eq!(app.execution_logs[0].statement, "db.orders.find({ $badOp: 1 })");
    }

    #[test]
    fn records_all_executed_statements_even_for_closed_or_superseded_tabs_and_opens_from_toolbar() {
        use chrono::{Local, NaiveDate, TimeZone};
        let ctx = egui::Context::default();
        let (mut app, _dir) = make_test_app(&ctx);

        let t1 = Local
            .with_ymd_and_hms(2026, 12, 23, 8, 0, 0)
            .earliest()
            .unwrap()
            .with_timezone(&Utc);
        let t2 = Local
            .with_ymd_and_hms(2026, 12, 24, 9, 30, 0)
            .earliest()
            .unwrap()
            .with_timezone(&Utc);
        let t3 = Local
            .with_ymd_and_hms(2026, 12, 24, 9, 31, 0)
            .earliest()
            .unwrap()
            .with_timezone(&Utc);

        app.tx
            .send(WorkerEvent::QueryFinished {
                tab_id: 999,
                request_id: 1,
                result: Ok(QueryResult {
                    database: "shop".into(),
                    collection: "orders".into(),
                    documents: vec![],
                    total_count: Some(0),
                    elapsed_ms: 8,
                    limit: 50,
                    skip: 0,
                    base_skip: 0,
                    can_paginate: true,
                    is_projected: false,
                    table_columns_cache: std::sync::OnceLock::new(),
                }),
                log_entry: Some(ExecutionLogEntry::new(
                    t2,
                    "conn-1".into(),
                    "local".into(),
                    "shop".into(),
                    "orders".into(),
                    "find".into(),
                    ExecutionSource::Query,
                    "db.orders.find({})".into(),
                    true,
                    8,
                    Some(0),
                    None,
                )),
            })
            .unwrap();

        app.tx
            .send(WorkerEvent::DocumentDeleted {
                tab_id: 999,
                notice: "文档已删除".into(),
                result: Ok(()),
                log_entry: Some(ExecutionLogEntry::new(
                    t1,
                    "conn-1".into(),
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
                )),
            })
            .unwrap();

        app.tx
            .send(WorkerEvent::QueryFinished {
                tab_id: 999,
                request_id: 2,
                result: Err("syntax error".into()),
                log_entry: Some(ExecutionLogEntry::new(
                    t3,
                    "conn-1".into(),
                    "local".into(),
                    "shop".into(),
                    "orders".into(),
                    "aggregate".into(),
                    ExecutionSource::Query,
                    "db.orders.aggregate([{ $bad: 1 }])".into(),
                    false,
                    2,
                    None,
                    Some("syntax error".into()),
                )),
            })
            .unwrap();

        app.process_events(&ctx);

        assert_eq!(app.execution_logs.len(), 3);
        assert_eq!(app.execution_logs[0].operation, "deleteOne");
        assert_eq!(app.execution_logs[1].operation, "find");
        assert_eq!(app.execution_logs[2].operation, "aggregate");
        assert!(!app.execution_logs[2].success);

        let persisted = app.execution_log_store.load_all().unwrap();
        assert_eq!(persisted.len(), 3);
        assert_eq!(persisted[0].local_date(), NaiveDate::from_ymd_opt(2026, 12, 23).unwrap());
        assert_eq!(persisted[1].local_date(), NaiveDate::from_ymd_opt(2026, 12, 24).unwrap());
        assert_eq!(persisted[2].local_date(), NaiveDate::from_ymd_opt(2026, 12, 24).unwrap());

        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1100.0, 720.0));
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let _ = render_toolbar(
                    ctx,
                    0,
                    false,
                    None,
                    None,
                    McpToolbarStatus::default(),
                    app.execution_log_window.open,
                    ThemeMode::Light,
                    ThemePreference::Light,
                    Language::Zh,
                    crate::i18n::LanguagePreference::Zh,
                );
            },
        );
        let toolbar_texts: Vec<&str> = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) => Some(ts.galley.text()),
                _ => None,
            })
            .collect();
        assert!(!toolbar_texts.contains(&"弹窗编辑"));
        assert!(!toolbar_texts.contains(&"侧边编辑"));
        let log_btn_rect = out
            .shapes
            .iter()
            .find_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) if ts.galley.text() == "执行日志" => {
                    Some(Rect::from_min_size(ts.pos, ts.galley.size()))
                }
                _ => None,
            })
            .expect("toolbar should render execution log button");
        let click = log_btn_rect.center();
        let mut opened = false;
        let _ = ctx.run(
            egui::RawInput {
                time: Some(0.5),
                screen_rect: Some(screen),
                events: vec![
                    egui::Event::PointerMoved(click),
                    egui::Event::PointerButton {
                        pos: click,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: click,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                let tb = render_toolbar(
                    ctx,
                    0,
                    false,
                    None,
                    None,
                    McpToolbarStatus::default(),
                    app.execution_log_window.open,
                    ThemeMode::Light,
                    ThemePreference::Light,
                    Language::Zh,
                    crate::i18n::LanguagePreference::Zh,
                );
                opened = tb.open_execution_log;
            },
        );
        assert!(opened, "clicking toolbar execution log button must trigger open_execution_log");
    }

    #[test]
    fn toolbar_mcp_button_opens_dialog_and_mcp_logs_persist() {
        let ctx = egui::Context::default();
        let (mut app, _dir) = make_test_app(&ctx);

        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1180.0, 720.0));
        let status = McpToolbarStatus {
            running: true,
            has_error: false,
            dialog_open: false,
            port: 27080,
            writable_connections: 0,
            authorized_connections: 1,
        };
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let _ = render_toolbar(
                    ctx,
                    0,
                    false,
                    None,
                    None,
                    status,
                    false,
                    ThemeMode::Light,
                    ThemePreference::Light,
                    Language::Zh,
                    crate::i18n::LanguagePreference::Zh,
                );
            },
        );
        let mcp_btn_rect = out
            .shapes
            .iter()
            .find_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) if ts.galley.text() == "MCP" => {
                    Some(Rect::from_min_size(ts.pos, ts.galley.size()))
                }
                _ => None,
            })
            .expect("toolbar should render MCP button");
        let click = mcp_btn_rect.center();
        let mut opened_mcp = false;
        let _ = ctx.run(
            egui::RawInput {
                time: Some(0.5),
                screen_rect: Some(screen),
                events: vec![
                    egui::Event::PointerMoved(click),
                    egui::Event::PointerButton {
                        pos: click,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: click,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                let tb = render_toolbar(
                    ctx,
                    0,
                    false,
                    None,
                    None,
                    status,
                    false,
                    ThemeMode::Light,
                    ThemePreference::Light,
                    Language::Zh,
                    crate::i18n::LanguagePreference::Zh,
                );
                opened_mcp = tb.open_mcp;
            },
        );
        assert!(opened_mcp, "clicking toolbar MCP button must trigger open_mcp");

        let entry = ExecutionLogEntry::new(
            Utc::now(),
            "c1".into(),
            "Local".into(),
            "shop".into(),
            "orders".into(),
            "find".into(),
            ExecutionSource::Mcp,
            "db.getCollection('orders').find({}).limit(20)".into(),
            true,
            7,
            Some(3),
            None,
        );
        app.tx.send(WorkerEvent::McpLogEntry(entry)).unwrap();
        app.process_events(&ctx);
        assert_eq!(app.execution_logs.len(), 1);
        assert_eq!(app.execution_logs[0].source, ExecutionSource::Mcp);
        let persisted = app.execution_log_store.load_all().unwrap();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].source, ExecutionSource::Mcp);
    }

    #[test]
    fn all_resizable_modal_dialogs_keep_stable_size_under_app_theme() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 840.0));
        let mut failures: Vec<String> = Vec::new();
        let mut run_25 = |label: &str, id: &str, mut draw: Box<dyn FnMut(&egui::Context)>| {
            let ctx = egui::Context::default();
            apply_theme(&ctx, ThemeMode::Light);
            let mut sizes = Vec::new();
            for i in 0..27 {
                let _ = ctx.run(
                    egui::RawInput {
                        time: Some(i as f64 * 0.05),
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| draw(ctx),
                );
                if let Some(rect) = ctx.memory(|m| m.area_rect(egui::Id::new(id))) {
                    sizes.push(rect.size());
                }
            }
            if sizes.len() < 25 {
                failures.push(format!("{label} ({id}) did not render"));
                return;
            }
            let start = sizes[2];
            let end = *sizes.last().unwrap();
            if (end.x - start.x).abs() >= 0.5 {
                failures.push(format!(
                    "{label} ({id}) WIDTH crept: start={}, end={} (frame0={})",
                    start.x, end.x, sizes[0].x
                ));
            }
            if (end.y - start.y).abs() >= 0.5 {
                failures.push(format!(
                    "{label} ({id}) HEIGHT crept: start={}, end={} (frame0={})",
                    start.y, end.y, sizes[0].y
                ));
            }
        };

        for lang in [Language::Zh, Language::En] {
            let tag = match lang {
                Language::Zh => "zh",
                Language::En => "en",
            };

            {
                let mut mcp = crate::config::McpConfig::default();
                mcp.set_connection_enabled("c1", true);
                mcp.set_connection_allow_write("c1", true);
                let mut dialog = McpDialogState::default();
                dialog.open_with(&mcp);
                let conns = vec![ConnectionProfile {
                    id: "c1".into(),
                    name: "Dev".into(),
                    ..Default::default()
                }];
                run_25(
                    &format!("mcp_dialog[{tag}]"),
                    "rumo_mcp_dialog",
                    Box::new(move |ctx| {
                        let _ = render_mcp_dialog(
                            ctx,
                            &mut dialog,
                            &mut mcp,
                            &conns,
                            &[],
                            true,
                            Some(27080),
                            None,
                            false,
                            ThemeMode::Light,
                            lang,
                        );
                    }),
                );
            }

            {
                let mut dialog = ConnectionDialogState::default();
                let conns = vec![ConnectionProfile::default()];
                let empty_ids = HashSet::new();
                let empty_pws = HashMap::new();
                dialog.open_with(&conns, &empty_pws, lang);
                run_25(
                    &format!("conn_manager_host[{tag}]"),
                    "rumo_conn_manager_modal",
                    Box::new(move |ctx| {
                        let _ = render_connection_dialog(
                            ctx,
                            &mut dialog,
                            &conns,
                            &empty_ids,
                            &empty_pws,
                            false,
                            false,
                            ThemeMode::Light,
                            lang,
                        );
                    }),
                );
            }

            {
                let mut dialog = ConnectionDialogState::default();
                let mut profile = ConnectionProfile::default();
                profile.mode = crate::config::ConnectionMode::Uri;
                profile.uri = "mongodb://alice:secret@127.0.0.1:27017/mydb?authSource=admin".into();
                let conns = vec![profile];
                let empty_ids = HashSet::new();
                let empty_pws = HashMap::new();
                dialog.open_with(&conns, &empty_pws, lang);
                run_25(
                    &format!("conn_manager_uri[{tag}]"),
                    "rumo_conn_manager_modal",
                    Box::new(move |ctx| {
                        let _ = render_connection_dialog(
                            ctx,
                            &mut dialog,
                            &conns,
                            &empty_ids,
                            &empty_pws,
                            false,
                            false,
                            ThemeMode::Light,
                            lang,
                        );
                    }),
                );
            }

            {
                let conns = vec![ConnectionProfile {
                    id: "c1".into(),
                    name: "Prod".into(),
                    ..Default::default()
                }];
                let mut dialog = ConnectionDialogState {
                    prompt_for_profile_id: Some("c1".into()),
                    ..Default::default()
                };
                let empty_ids = HashSet::new();
                let empty_pws = HashMap::new();
                run_25(
                    &format!("password_prompt[{tag}]"),
                    "rumo_password_prompt_modal",
                    Box::new(move |ctx| {
                        let _ = render_connection_dialog(
                            ctx,
                            &mut dialog,
                            &conns,
                            &empty_ids,
                            &empty_pws,
                            false,
                            false,
                            ThemeMode::Light,
                            lang,
                        );
                    }),
                );
            }

            {
                let action = ConfirmAction::DeleteConnection {
                    connection_id: "c1".into(),
                    connection_name: "Dev".into(),
                };
                run_25(
                    &format!("confirm_dialog[{tag}]"),
                    "rumo_confirm_modal",
                    Box::new(move |ctx| {
                        let _ = render_confirm_dialog(ctx, Some(&action), ThemeMode::Light, lang);
                    }),
                );
            }

            {
                let mut dialog = TransferDialogState::default();
                dialog.open_export("c1".into(), "Dev".into(), "shop".into(), "orders".into());
                run_25(
                    &format!("transfer_export[{tag}]"),
                    "rumo_transfer_modal",
                    Box::new(move |ctx| {
                        let _ = render_transfer_dialog(
                            ctx,
                            &mut dialog,
                            false,
                            ThemeMode::Light,
                            lang,
                        );
                    }),
                );
            }

            {
                let mut dialog = TransferDialogState::default();
                dialog.open_import("c1".into(), "Dev".into(), "shop".into(), "orders".into());
                run_25(
                    &format!("transfer_import[{tag}]"),
                    "rumo_transfer_modal",
                    Box::new(move |ctx| {
                        let _ = render_transfer_dialog(
                            ctx,
                            &mut dialog,
                            false,
                            ThemeMode::Light,
                            lang,
                        );
                    }),
                );
            }

            {
                let mut dialog = QueryErrorDialogState::default();
                dialog.open_error(
                    "Dev".into(),
                    "shop".into(),
                    "orders".into(),
                    "unknown top level operator: $badOp ".repeat(10),
                );
                run_25(
                    &format!("query_error[{tag}]"),
                    "rumo_query_error_modal",
                    Box::new(move |ctx| {
                        render_query_error_dialog(ctx, &mut dialog, ThemeMode::Light, lang);
                    }),
                );
            }

            {
                let mut dialog = CreateDialogState::default();
                dialog.open_create_database("c1".into(), "Dev".into(), vec!["shop".into()]);
                dialog.error = Some("Database creation failed: authorization error".into());
                run_25(
                    &format!("create_database[{tag}]"),
                    "rumo_create_database_modal",
                    Box::new(move |ctx| {
                        let _ = render_create_dialog(ctx, &mut dialog, ThemeMode::Light, lang);
                    }),
                );
            }

            {
                let mut dialog = CreateDialogState::default();
                dialog.open_create_collection(
                    "c1".into(),
                    "Dev".into(),
                    "shop".into(),
                    vec!["orders".into()],
                );
                run_25(
                    &format!("create_collection[{tag}]"),
                    "rumo_create_collection_modal",
                    Box::new(move |ctx| {
                        let _ = render_create_dialog(ctx, &mut dialog, ThemeMode::Light, lang);
                    }),
                );
            }

            {
                let icon = Arc::new(IconData {
                    rgba: vec![0, 0, 0, 255],
                    width: 1,
                    height: 1,
                });
                let mut editor = DocumentEditorState::default();
                editor.open_insert(
                    "c1".into(),
                    "Dev".into(),
                    Some(1),
                    "shop".into(),
                    "orders".into(),
                );
                run_25(
                    &format!("doc_editor[{tag}]"),
                    "rumo_doc_editor_modal",
                    Box::new(move |ctx| {
                        let _ = render_document_editor(
                            ctx,
                            &mut editor,
                            &icon,
                            ThemeMode::Light,
                            ThemePreference::Light,
                            lang,
                        );
                    }),
                );
            }

            {
                let icon = Arc::new(IconData {
                    rgba: vec![0, 0, 0, 255],
                    width: 1,
                    height: 1,
                });
                let connected: HashSet<String> = ["c1".to_string()].into_iter().collect();
                let mut log_win = ExecutionLogWindowState::default();
                log_win.open = true;
                let entries = vec![ExecutionLogEntry::new(
                    Utc::now(),
                    "c1".into(),
                    "Dev".into(),
                    "shop".into(),
                    "orders".into(),
                    "find".into(),
                    ExecutionSource::Query,
                    "db.getCollection('orders').find({ status: 'paid' }).sort({ createdAt: -1 })"
                        .into(),
                    false,
                    18,
                    None,
                    Some("unknown operator: $badOp".into()),
                )];
                run_25(
                    &format!("execution_log_with_entry[{tag}]"),
                    "rumo_execution_log_embedded_window",
                    Box::new(move |ctx| {
                        let _ = render_execution_log_window(
                            ctx,
                            &mut log_win,
                            &entries,
                            &connected,
                            &icon,
                            ThemeMode::Light,
                            ThemePreference::Light,
                            lang,
                        );
                    }),
                );
            }
        }

        assert!(
            failures.is_empty(),
            "Modal size stability failures:\n{}",
            failures.join("\n")
        );
    }

    #[test]
    fn collection_created_event_expands_sidebar_opens_tab_and_logs() {
        let ctx = egui::Context::default();
        let (mut app, _dir) = make_test_app(&ctx);

        let client = app
            .rt
            .block_on(async {
                let opts =
                    mongodb::options::ClientOptions::parse("mongodb://127.0.0.1:27017").await?;
                mongodb::Client::with_options(opts)
            })
            .unwrap();
        let session = MongoSession {
            client,
            connection_id: "c1".into(),
            connection_name: "Dev".into(),
            endpoint_display: "127.0.0.1:27017".into(),
            default_database: None,
        };
        app.servers.push(ConnectedServer::new(session));

        app.create_dialog
            .open_create_database("c1".into(), "Dev".into(), vec![]);
        app.create_dialog.active_req_id = 42;
        app.create_dialog.is_submitting = true;

        let log_entry = ExecutionLogEntry::new(
            Utc::now(),
            "c1".into(),
            "Dev".into(),
            "analytics".into(),
            "events".into(),
            "createCollection".into(),
            ExecutionSource::CreateCollection,
            "db.createCollection('events')".into(),
            true,
            12,
            None,
            None,
        );
        app.tx
            .send(WorkerEvent::CollectionCreated {
                request_id: 42,
                connection_id: "c1".into(),
                database: "analytics".into(),
                collection: "events".into(),
                created_database: true,
                result: Ok(()),
                log_entry: Some(log_entry),
            })
            .unwrap();

        app.process_events(&ctx);

        assert!(!app.create_dialog.open);
        assert!(!app.create_dialog.is_submitting);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].database, "analytics");
        assert_eq!(app.tabs[0].collection, "events");
        assert_eq!(app.active_tab_index, Some(0));

        let srv = app.find_server("c1").unwrap();
        assert!(srv.expanded);
        assert!(srv.expanded_dbs.contains("analytics"));
        assert!(srv.databases.iter().any(|d| d.name == "analytics"));
        assert!(srv
            .collections_by_db
            .get("analytics")
            .is_some_and(|list| list.iter().any(|c| c.name == "events")));

        assert_eq!(app.execution_logs.len(), 1);
        assert_eq!(app.execution_logs[0].source, ExecutionSource::CreateCollection);
        assert_eq!(app.execution_logs[0].operation, "createCollection");
    }
}

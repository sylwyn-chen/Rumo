use egui::{pos2, Frame, Margin, Stroke, TopBottomPanel, Ui};

use crate::config::{ThemeMode, ThemePreference};
use crate::i18n::{Language, LanguagePreference};
use crate::ui::icons::{toolbar_item, toolbar_item_with_dot, IconKind, TOOLBAR_ITEM_W};
use crate::ui::result_view::ResultViewMode;
use crate::ui::theme::{border_color, chrome_bg, error_color, robo_green};

#[derive(Debug, Clone, Copy, Default)]
pub struct McpToolbarStatus {
    pub running: bool,
    pub has_error: bool,
    pub dialog_open: bool,
    pub port: u16,
    pub writable_connections: usize,
    pub authorized_connections: usize,
}

pub struct ToolbarActions {
    pub open_connections: bool,
    pub disconnect_active: bool,
    pub refresh: bool,
    pub new_document: bool,
    pub open_mcp: bool,
    pub open_execution_log: bool,
    pub cycle_theme: bool,
    pub cycle_language: bool,
    pub set_view_mode: Option<ResultViewMode>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_toolbar(
    ctx: &egui::Context,
    connected_count: usize,
    has_active_tab: bool,
    active_connection_name: Option<&str>,
    view_mode: Option<ResultViewMode>,
    mcp_status: McpToolbarStatus,
    execution_log_open: bool,
    theme: ThemeMode,
    theme_pref: ThemePreference,
    lang: Language,
    lang_pref: LanguagePreference,
) -> ToolbarActions {
    let mut actions = ToolbarActions {
        open_connections: false,
        disconnect_active: false,
        refresh: false,
        new_document: false,
        open_mcp: false,
        open_execution_log: false,
        cycle_theme: false,
        cycle_language: false,
        set_view_mode: None,
    };

    let gap = 4.0_f32;

    TopBottomPanel::top("rumo_toolbar")
        .exact_height(50.0)
        .frame(
            Frame::new()
                .fill(chrome_bg(theme))
                .inner_margin(Margin::symmetric(12, 4)),
        )
        .show(ctx, |ui: &mut Ui| {
            let full = ui.max_rect();
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = gap;

                if toolbar_item(ui, IconKind::Connect, lang.t("连接", "Connect"), true, false, theme)
                    .on_hover_text(lang.t("打开连接窗口", "Open connection window"))
                    .clicked()
                {
                    actions.open_connections = true;
                }
                if toolbar_item(
                    ui,
                    IconKind::Disconnect,
                    lang.t("断开", "Disconnect"),
                    active_connection_name.is_some(),
                    false,
                    theme,
                )
                .on_hover_text(lang.t("断开当前连接", "Disconnect current server"))
                .clicked()
                {
                    actions.disconnect_active = true;
                }
                if toolbar_item(
                    ui,
                    IconKind::Refresh,
                    lang.t("刷新", "Refresh"),
                    connected_count > 0,
                    false,
                    theme,
                )
                .on_hover_text(lang.t("刷新数据库与当前查询", "Refresh databases and query"))
                .clicked()
                {
                    actions.refresh = true;
                }
                if toolbar_item(
                    ui,
                    IconKind::InsertDoc,
                    lang.t("新建文档", "Insert"),
                    has_active_tab,
                    false,
                    theme,
                )
                .on_hover_text(lang.t("向当前集合插入文档", "Insert a document"))
                .clicked()
                {
                    actions.new_document = true;
                }

                let center_w = TOOLBAR_ITEM_W * 3.0 + gap * 2.0;
                let right_w = TOOLBAR_ITEM_W * 4.0 + gap * 3.0;
                let used = ui.cursor().min.x - full.min.x;
                let ideal = full.width() * 0.5 - center_w * 0.5 - used;
                let max_space = (ui.available_width() - center_w - right_w - 8.0).max(8.0);
                ui.add_space(ideal.clamp(8.0, max_space));

                let has_view = view_mode.is_some();
                let cur = view_mode.unwrap_or_default();
                for (mode, icon, zh, en) in [
                    (ResultViewMode::Tree, IconKind::TreeView, "树形", "Tree"),
                    (ResultViewMode::Table, IconKind::TableView, "表格", "Table"),
                    (ResultViewMode::Json, IconKind::TextView, "JSON", "JSON"),
                ] {
                    if toolbar_item(
                        ui,
                        icon,
                        lang.t(zh, en),
                        has_view,
                        has_view && cur == mode,
                        theme,
                    )
                    .clicked()
                    {
                        actions.set_view_mode = Some(mode);
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = gap;

                    let (lang_label, lang_tip) = match lang_pref {
                        LanguagePreference::System => (
                            lang.t("语言:自动", "Lang: Auto"),
                            lang.t("跟随系统语言", "Follow system language"),
                        ),
                        LanguagePreference::Zh => ("中文", "中文"),
                        LanguagePreference::En => ("English", "English"),
                    };
                    if toolbar_item(ui, IconKind::Globe, lang_label, true, false, theme)
                        .on_hover_text(format!(
                            "{lang_tip} · {}",
                            lang.t("点击切换", "click to cycle")
                        ))
                        .clicked()
                    {
                        actions.cycle_language = true;
                    }

                    let (theme_icon, theme_label) = match theme_pref {
                        ThemePreference::System => (IconKind::ThemeAuto, lang.t("自动", "Auto")),
                        ThemePreference::Light => (IconKind::ThemeSun, lang.t("浅色", "Light")),
                        ThemePreference::Dark => (IconKind::ThemeMoon, lang.t("深色", "Dark")),
                    };
                    if toolbar_item(ui, theme_icon, theme_label, true, false, theme)
                        .on_hover_text(lang.t(
                            "外观：跟随系统 → 浅色 → 深色",
                            "Appearance: Auto → Light → Dark",
                        ))
                        .clicked()
                    {
                        actions.cycle_theme = true;
                    }

                    if toolbar_item(
                        ui,
                        IconKind::ExecutionLog,
                        lang.t("执行日志", "Logs"),
                        true,
                        execution_log_open,
                        theme,
                    )
                    .on_hover_text(lang.t(
                        "打开语句执行日志独立窗口（按时间顺序查看，支持按天过滤）",
                        "Open execution log window (chronological history with day filter)",
                    ))
                    .clicked()
                    {
                        actions.open_execution_log = true;
                    }

                    let mcp_dot = if mcp_status.running {
                        Some(robo_green(theme))
                    } else if mcp_status.has_error {
                        Some(error_color(theme))
                    } else {
                        None
                    };
                    let mcp_tip = if mcp_status.running {
                        match (lang, mcp_status.writable_connections) {
                            (Language::Zh, 0) => format!(
                                "MCP 运行中 · 127.0.0.1:{} · 只读 · 已授权 {} 个连接",
                                mcp_status.port, mcp_status.authorized_connections
                            ),
                            (Language::Zh, w) => format!(
                                "MCP 运行中 · 127.0.0.1:{} · 已授权 {} 个连接（{} 个可写）",
                                mcp_status.port, mcp_status.authorized_connections, w
                            ),
                            (Language::En, 0) => format!(
                                "MCP running · 127.0.0.1:{} · Read-Only · {} connections authorized",
                                mcp_status.port, mcp_status.authorized_connections
                            ),
                            (Language::En, w) => format!(
                                "MCP running · 127.0.0.1:{} · {} authorized ({} writable)",
                                mcp_status.port, mcp_status.authorized_connections, w
                            ),
                        }
                    } else if mcp_status.has_error {
                        lang.t(
                            "MCP 启动失败 · 点击查看详情并配置",
                            "MCP failed to start · click to inspect and configure",
                        )
                        .to_string()
                    } else {
                        lang.t(
                            "MCP 服务已关闭 · 点击配置并开启",
                            "MCP server is off · click to configure",
                        )
                        .to_string()
                    };
                    if toolbar_item_with_dot(
                        ui,
                        IconKind::Mcp,
                        "MCP",
                        true,
                        mcp_status.dialog_open,
                        mcp_dot,
                        theme,
                    )
                    .on_hover_text(mcp_tip)
                    .clicked()
                    {
                        actions.open_mcp = true;
                    }
                });
            });

            let y = full.max.y + 4.0 - 0.5;
            let screen = ui.ctx().screen_rect();
            ui.painter().line_segment(
                [pos2(screen.min.x, y), pos2(screen.max.x, y)],
                Stroke::new(1.0_f32, border_color(theme)),
            );
        });

    actions
}

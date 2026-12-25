use std::collections::{BTreeSet, HashMap, HashSet};

use egui::{
    pos2, vec2, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui, Window,
};

use crate::config::{
    ConnectionProfile, McpConfig, McpDatabaseScope, ThemeMode, DEFAULT_MCP_PORT,
};
use crate::i18n::Language;
use crate::ui::icons::{paint_icon_opt, IconKind};
use crate::ui::sidebar::ConnectedServer;
use crate::ui::theme::{
    accent_color, alert_frame, border_color, canvas_bg, card_frame, compact_button, error_color,
    hover_overlay, modal_title, muted_text_color, pill_badge, render_modal_backdrop, robo_green,
    secondary_button, subtle_surface, text_color,
};

#[derive(Debug, Clone, Default)]
pub struct McpDialogState {
    pub open: bool,
    pub port_input: String,
    pub port_error: Option<String>,
    pub expanded_connections: HashSet<String>,
    pub fetched_databases: HashMap<String, Vec<String>>,
    pub loading_databases: HashSet<String>,
    pub load_errors: HashMap<String, String>,
    pub custom_db_inputs: HashMap<String, String>,
    pub copied_kind: Option<&'static str>,
}

impl McpDialogState {
    pub fn open_with(&mut self, mcp: &McpConfig) {
        self.open = true;
        self.port_input = mcp.effective_port().to_string();
        self.port_error = None;
        self.copied_kind = None;
        self.load_errors.clear();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.port_error = None;
        self.copied_kind = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpDialogAction {
    None,
    ToggleEnabled { enable: bool, port: u16 },
    ApplyPort(u16),
    ScopeChanged,
    LoadDatabases(String),
    CopyUrl,
    CopyClientJson,
}

fn parse_port_input(raw: &str, lang: Language) -> Result<u16, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_MCP_PORT);
    }
    match trimmed.parse::<u16>() {
        Ok(p) if p >= 1024 => Ok(p),
        Ok(_) => Err(lang
            .t("端口号范围应为 1024 - 65535", "Port must be between 1024 and 65535")
            .to_string()),
        Err(_) => Err(lang
            .t("请输入有效的端口号（1024 - 65535）", "Enter a valid port (1024 - 65535)")
            .to_string()),
    }
}

fn render_toggle_switch(
    ui: &mut Ui,
    on: bool,
    has_error: bool,
    theme: ThemeMode,
) -> egui::Response {
    let desired_size = vec2(34.0, 19.0);
    let (rect, resp) = ui.allocate_exact_size(desired_size, Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let radius = rect.height() * 0.5;
        let bg = if on {
            if has_error {
                error_color(theme)
            } else {
                robo_green(theme)
            }
        } else {
            subtle_surface(theme)
        };
        p.rect_filled(rect, CornerRadius::same(radius.round() as u8), bg);
        if !on {
            p.rect_stroke(
                rect,
                CornerRadius::same(radius.round() as u8),
                Stroke::new(1.0_f32, border_color(theme)),
                egui::StrokeKind::Inside,
            );
        }
        let knob_r = radius - 2.2;
        let knob_x = if on {
            rect.max.x - radius
        } else {
            rect.min.x + radius
        };
        p.circle_filled(pos2(knob_x, rect.center().y), knob_r, Color32::WHITE);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn collect_known_databases(
    profile: &ConnectionProfile,
    mcp: &McpConfig,
    servers: &[ConnectedServer],
    dialog: &McpDialogState,
) -> (Vec<String>, bool) {
    let mut set = BTreeSet::new();
    let mut has_live_list = false;

    if let Some(srv) = servers
        .iter()
        .find(|s| s.session.connection_id == profile.id)
    {
        if !srv.databases.is_empty() {
            has_live_list = true;
            for db in &srv.databases {
                set.insert(db.name.clone());
            }
        }
    }

    if let Some(fetched) = dialog.fetched_databases.get(&profile.id) {
        if !fetched.is_empty() {
            has_live_list = true;
            for db in fetched {
                set.insert(db.clone());
            }
        }
    }

    if let Some(scope) = mcp.scope_for(&profile.id) {
        if let McpDatabaseScope::Selected(dbs) = &scope.databases {
            for db in dbs {
                set.insert(db.clone());
            }
        }
    }

    let def_db = profile.default_database.trim();
    if !def_db.is_empty() {
        set.insert(def_db.to_string());
    }

    (set.into_iter().collect(), has_live_list)
}

#[allow(clippy::too_many_arguments)]
pub fn render_mcp_dialog(
    ctx: &egui::Context,
    dialog: &mut McpDialogState,
    mcp: &mut McpConfig,
    connections: &[ConnectionProfile],
    servers: &[ConnectedServer],
    server_running: bool,
    running_port: Option<u16>,
    server_error: Option<&str>,
    backgrounded: bool,
    theme: ThemeMode,
    lang: Language,
) -> McpDialogAction {
    if !dialog.open {
        return McpDialogAction::None;
    }

    if !backgrounded {
        render_modal_backdrop(ctx, "mcp_dialog_backdrop", theme);
    }

    let mut action = McpDialogAction::None;
    let mut keep_open = dialog.open;
    let mut close_clicked = false;

    let screen = ctx.screen_rect();
    let min_w = 480.0_f32;
    let min_h = 380.0_f32;
    let default_w = (screen.width() - 120.0).clamp(500.0, 560.0);
    let default_h = (screen.height() - 120.0).clamp(440.0, 520.0);
    let default_pos = pos2(
        (screen.center().x - default_w * 0.5).max(screen.min.x + 12.0),
        (screen.center().y - default_h * 0.5).max(screen.min.y + 12.0),
    );

    let muted = muted_text_color(theme);
    let green = robo_green(theme);
    let accent = accent_color(theme);
    let warn_color = crate::ui::theme::warning_color(theme);

    Window::new(modal_title(lang.t("本地 MCP 服务", "Local MCP Server")))
        .id(egui::Id::new("rumo_mcp_dialog"))
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(true)
        .movable(true)
        .constrain(true)
        .order(if backgrounded {
            egui::Order::Middle
        } else {
            egui::Order::Foreground
        })
        .default_pos(default_pos)
        .default_size([default_w, default_h])
        .min_size([min_w, min_h])
        .max_size([
            (screen.width() - 24.0).max(min_w),
            (screen.height() - 24.0).max(min_h),
        ])
        .show(ctx, |ui| {
            if backgrounded {
                ui.disable();
            }
            card_frame(theme).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let dot_color = if server_running {
                        green
                    } else if server_error.is_some() {
                        error_color(theme)
                    } else {
                        muted
                    };
                    let (dot_rect, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
                    ui.painter()
                        .circle_filled(dot_rect.center(), 4.0, dot_color);

                    let status_text = if server_running {
                        lang.t("运行中", "Running")
                    } else if server_error.is_some() {
                        lang.t("启动失败", "Error")
                    } else {
                        lang.t("已关闭", "Stopped")
                    };
                    ui.label(RichText::new(status_text).strong().color(text_color(theme)));

                    let endpoint = running_port
                        .map(|p| format!("http://127.0.0.1:{p}/mcp"))
                        .unwrap_or_else(|| mcp.endpoint_url());
                    ui.label(
                        RichText::new(&endpoint)
                            .monospace()
                            .small()
                            .color(muted),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let bind_failed = mcp.enabled && !server_running && server_error.is_some();
                        let toggle_resp =
                            render_toggle_switch(ui, mcp.enabled, bind_failed, theme);
                        if toggle_resp.clicked() {
                            dialog.copied_kind = None;
                            let target_enable = !mcp.enabled;
                            if target_enable {
                                match parse_port_input(&dialog.port_input, lang) {
                                    Ok(port) => {
                                        dialog.port_error = None;
                                        dialog.port_input = port.to_string();
                                        action = McpDialogAction::ToggleEnabled {
                                            enable: true,
                                            port,
                                        };
                                    }
                                    Err(err) => {
                                        dialog.port_error = Some(err);
                                    }
                                }
                            } else {
                                dialog.port_error = None;
                                action = McpDialogAction::ToggleEnabled {
                                    enable: false,
                                    port: mcp.effective_port(),
                                };
                            }
                        }
                        if bind_failed {
                            if ui
                                .add(compact_button(lang.t("重试", "Retry"), theme))
                                .clicked()
                            {
                                dialog.copied_kind = None;
                                match parse_port_input(&dialog.port_input, lang) {
                                    Ok(port) => {
                                        dialog.port_error = None;
                                        dialog.port_input = port.to_string();
                                        action = McpDialogAction::ToggleEnabled {
                                            enable: true,
                                            port,
                                        };
                                    }
                                    Err(err) => dialog.port_error = Some(err),
                                }
                            }
                            ui.label(
                                RichText::new(lang.t("启动失败", "Failed"))
                                    .small()
                                    .color(error_color(theme)),
                            );
                        } else {
                            let switch_label = if mcp.enabled {
                                lang.t("已开启", "On")
                            } else {
                                lang.t("已关闭", "Off")
                            };
                            ui.label(RichText::new(switch_label).small().color(muted));
                        }
                    });
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(lang.t("端口", "Port")).small().color(muted));
                    ui.label(RichText::new("127.0.0.1 :").monospace().small().color(muted));
                    let port_resp = ui.add(
                        TextEdit::singleline(&mut dialog.port_input)
                            .font(FontId::monospace(12.0))
                            .desired_width(64.0)
                            .char_limit(5),
                    );
                    let port_dirty = dialog.port_input.trim() != mcp.effective_port().to_string();
                    if port_resp.changed() || !port_dirty {
                        dialog.port_error = None;
                    }
                    let enter_pressed =
                        port_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if port_dirty {
                        let apply_clicked = ui
                            .add(compact_button(lang.t("应用", "Apply"), theme))
                            .clicked();
                        if apply_clicked || enter_pressed {
                            match parse_port_input(&dialog.port_input, lang) {
                                Ok(p) => {
                                    dialog.port_error = None;
                                    dialog.copied_kind = None;
                                    dialog.port_input = p.to_string();
                                    action = McpDialogAction::ApplyPort(p);
                                }
                                Err(err) => dialog.port_error = Some(err),
                            }
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let json_label = if dialog.copied_kind == Some("json") {
                            lang.t("已复制 JSON ✓", "Copied JSON ✓")
                        } else {
                            lang.t("复制配置 JSON", "Copy Config JSON")
                        };
                        if ui.add(compact_button(json_label, theme)).clicked() {
                            dialog.copied_kind = Some("json");
                            action = McpDialogAction::CopyClientJson;
                        }

                        let url_label = if dialog.copied_kind == Some("url") {
                            lang.t("已复制地址 ✓", "Copied URL ✓")
                        } else {
                            lang.t("复制地址", "Copy URL")
                        };
                        if ui.add(compact_button(url_label, theme)).clicked() {
                            dialog.copied_kind = Some("url");
                            action = McpDialogAction::CopyUrl;
                        }
                    });
                });

                if let Some(err) = dialog.port_error.as_deref().or(server_error) {
                    ui.add_space(6.0);
                    alert_frame(error_color(theme), theme).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                RichText::new(err).small().color(error_color(theme)),
                            )
                            .wrap(),
                        );
                    });
                }
            });

            ui.add_space(10.0);

            let auth_count = mcp.enabled_connection_count(connections);
            let write_count = mcp.writable_connection_count(connections);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(lang.t("作用域与权限（连接与数据库）", "Scope & Permissions"))
                        .strong()
                        .color(text_color(theme)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let badge_text = match (lang, write_count) {
                        (Language::Zh, 0) => format!("已授权 {auth_count} 个连接"),
                        (Language::Zh, w) => format!("已授权 {auth_count} 个连接 · {w} 可写"),
                        (Language::En, 0) => format!("{auth_count} authorized"),
                        (Language::En, w) => format!("{auth_count} authorized · {w} writable"),
                    };
                    let (bg, fg) = if auth_count > 0 {
                        (
                            Color32::from_rgba_unmultiplied(
                                green.r(),
                                green.g(),
                                green.b(),
                                if theme == ThemeMode::Light { 24 } else { 42 },
                            ),
                            green,
                        )
                    } else {
                        (subtle_surface(theme), muted)
                    };
                    pill_badge(ui, &badge_text, bg, fg);
                });
            });

            if write_count > 0 {
                ui.add_space(4.0);
                alert_frame(warn_color, theme).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(lang.t(
                                "标记为「可写」的连接允许执行新增、更新、删除；空条件的批量删除与跨作用域写入仍会被拦截。",
                                "Writable connections allow insert, update, and delete; empty-filter bulk deletes and out-of-scope writes remain blocked.",
                            ))
                            .small()
                            .color(warn_color),
                        )
                        .wrap(),
                    );
                });
            }

            ui.add_space(4.0);

            const FOOTER_GAP_H: f32 = 10.0;
            const FOOTER_ROW_H: f32 = 24.0;
            const FOOTER_TOTAL_H: f32 = FOOTER_GAP_H + FOOTER_ROW_H;

            let avail_w = ui.available_width();
            let list_outer_h = (ui.available_height() - FOOTER_TOTAL_H).max(96.0);

            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;

                ui.allocate_ui_with_layout(
                    vec2(avail_w, list_outer_h),
                    Layout::top_down(Align::Min),
                    |ui| {
                        let inner_h = (list_outer_h - 14.0).max(60.0);
                        Frame::new()
                            .fill(canvas_bg(theme))
                            .stroke(Stroke::new(1.0_f32, border_color(theme)))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_width((avail_w - 18.0).max(100.0));
                                ui.set_min_height(inner_h);
                                ui.set_max_height(inner_h);
                                ui.spacing_mut().item_spacing.y = 6.0;
                                if connections.is_empty() {
                                    ui.centered_and_justified(|ui| {
                                        ui.label(
                                            RichText::new(lang.t(
                                                "暂无已保存的连接，请先在「连接」窗口中添加 MongoDB 实例。",
                                                "No saved connections yet. Add a MongoDB connection first.",
                                            ))
                                            .small()
                                            .color(muted),
                                        );
                                    });
                                } else {
                                    ScrollArea::vertical()
                                        .id_salt("mcp_scope_scroll")
                                        .min_scrolled_height(0.0)
                                        .max_height(inner_h)
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            for profile in connections {
                                                render_connection_scope_row(
                                                    ui,
                                                    dialog,
                                                    mcp,
                                                    profile,
                                                    servers,
                                                    theme,
                                                    lang,
                                                    accent,
                                                    green,
                                                    warn_color,
                                                    muted,
                                                    &mut action,
                                                );
                                            }
                                        });
                                }
                            });
                    },
                );

                ui.add_space(FOOTER_GAP_H);

                ui.allocate_ui_with_layout(
                    vec2(avail_w, FOOTER_ROW_H),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if ui
                            .add(secondary_button(lang.t("完成", "Done"), theme))
                            .clicked()
                        {
                            close_clicked = true;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let hint = lang.t(
                                "仅本机 127.0.0.1 直连 · 修改实时生效 · 下次启动自动恢复开关状态",
                                "Localhost 127.0.0.1 only · live reload · remembers state on restart",
                            );
                            ui.add(
                                egui::Label::new(RichText::new(hint).small().color(muted))
                                    .truncate(),
                            )
                            .on_hover_text(hint);
                        });
                    },
                );
            });
        });

    if !backgrounded && (!keep_open || close_clicked) {
        dialog.close();
    }

    action
}

fn permission_toggle_pill(
    ui: &mut Ui,
    allow_write: bool,
    warn_color: Color32,
    muted: Color32,
    theme: ThemeMode,
    lang: Language,
) -> egui::Response {
    let label = if allow_write {
        lang.t("可写", "Writable")
    } else {
        lang.t("只读", "Read-Only")
    };
    let (bg, stroke_col, fg) = if allow_write {
        let alpha = if theme == ThemeMode::Light { 26 } else { 44 };
        (
            Color32::from_rgba_unmultiplied(warn_color.r(), warn_color.g(), warn_color.b(), alpha),
            Color32::from_rgba_unmultiplied(warn_color.r(), warn_color.g(), warn_color.b(), 110),
            warn_color,
        )
    } else {
        (subtle_surface(theme), border_color(theme), muted)
    };
    let resp = ui.add(
        egui::Button::new(RichText::new(label).small().color(fg))
            .fill(bg)
            .stroke(Stroke::new(1.0_f32, stroke_col))
            .corner_radius(CornerRadius::same(4))
            .min_size(vec2(42.0, 19.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(if allow_write {
        lang.t(
            "当前允许写入，点击切回只读",
            "Writable; click to switch back to Read-Only",
        )
    } else {
        lang.t(
            "当前为只读，点击切换为可写",
            "Read-Only; click to allow writes on this connection",
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn render_connection_scope_row(
    ui: &mut Ui,
    dialog: &mut McpDialogState,
    mcp: &mut McpConfig,
    profile: &ConnectionProfile,
    servers: &[ConnectedServer],
    theme: ThemeMode,
    lang: Language,
    accent: Color32,
    green: Color32,
    warn_color: Color32,
    muted: Color32,
    action: &mut McpDialogAction,
) {
    let conn_id = profile.id.clone();
    let is_expanded = dialog.expanded_connections.contains(&conn_id);
    let is_loading = dialog.loading_databases.contains(&conn_id);
    let is_connected = servers
        .iter()
        .any(|s| s.session.connection_id == conn_id);
    let (known_dbs, has_live_list) = collect_known_databases(profile, mcp, servers, dialog);

    let scope_enabled = mcp.is_connection_enabled(&conn_id);
    let scope_mode = mcp
        .scope_for(&conn_id)
        .filter(|s| s.allows_any_database())
        .map(|s| s.databases.clone());
    let is_all = matches!(&scope_mode, Some(McpDatabaseScope::All));
    let is_partial = matches!(&scope_mode, Some(McpDatabaseScope::Selected(_)));

    let row_spacing_x = 6.0_f32;
    let chevron_w = 16.0_f32;

    ui.push_id(&conn_id, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = row_spacing_x;

            let (chev_rect, chev_resp) =
                ui.allocate_exact_size(vec2(chevron_w, 20.0), Sense::click());
            if chev_resp.hovered() {
                ui.painter()
                    .rect_filled(chev_rect, CornerRadius::same(4), hover_overlay(theme));
            }
            let icon_rect = Rect::from_center_size(chev_rect.center(), vec2(11.0, 11.0));
            paint_icon_opt(
                ui.painter(),
                icon_rect,
                if is_expanded {
                    IconKind::ChevronDown
                } else {
                    IconKind::ChevronRight
                },
                theme,
                None,
            );
            if chev_resp.clicked() {
                if is_expanded {
                    dialog.expanded_connections.remove(&conn_id);
                } else {
                    dialog.expanded_connections.insert(conn_id.clone());
                    if !has_live_list && !is_loading {
                        *action = McpDialogAction::LoadDatabases(conn_id.clone());
                    }
                }
            }

            let mut all_checked = is_all;
            let cb_resp = ui.add(
                egui::Checkbox::new(&mut all_checked, "").indeterminate(is_partial),
            );
            if cb_resp.changed() {
                if all_checked {
                    mcp.set_all_databases(&conn_id);
                } else {
                    mcp.set_connection_enabled(&conn_id, false);
                }
                *action = McpDialogAction::ScopeChanged;
            }

            let name_text = if scope_enabled {
                RichText::new(&profile.name).strong().color(text_color(theme))
            } else {
                RichText::new(&profile.name).color(text_color(theme))
            };
            if ui
                .add(egui::Label::new(name_text).sense(Sense::click()))
                .on_hover_text(profile.display_endpoint())
                .clicked()
            {
                if is_expanded {
                    dialog.expanded_connections.remove(&conn_id);
                } else {
                    dialog.expanded_connections.insert(conn_id.clone());
                    if !has_live_list && !is_loading {
                        *action = McpDialogAction::LoadDatabases(conn_id.clone());
                    }
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if is_loading {
                    ui.add(egui::Spinner::new().size(12.0));
                } else {
                    let btn_label = if has_live_list || is_connected {
                        lang.t("刷新库", "Refresh")
                    } else {
                        lang.t("加载库", "Load DBs")
                    };
                    if ui
                        .add(compact_button(btn_label, theme))
                        .on_hover_text(lang.t(
                            "获取该连接下的数据库列表以按库勾选",
                            "Fetch databases for this connection",
                        ))
                        .clicked()
                    {
                        dialog.expanded_connections.insert(conn_id.clone());
                        *action = McpDialogAction::LoadDatabases(conn_id.clone());
                    }
                }

                match &scope_mode {
                    Some(McpDatabaseScope::All) => {
                        let bg = Color32::from_rgba_unmultiplied(
                            green.r(),
                            green.g(),
                            green.b(),
                            if theme == ThemeMode::Light { 24 } else { 42 },
                        );
                        pill_badge(ui, lang.t("全部数据库", "All DBs"), bg, green);
                    }
                    Some(McpDatabaseScope::Selected(dbs)) => {
                        let bg = Color32::from_rgba_unmultiplied(
                            accent.r(),
                            accent.g(),
                            accent.b(),
                            if theme == ThemeMode::Light { 22 } else { 42 },
                        );
                        let lbl = match lang {
                            Language::Zh => format!("已选 {} 个库", dbs.len()),
                            Language::En => format!("{} DBs", dbs.len()),
                        };
                        pill_badge(ui, &lbl, bg, accent);
                    }
                    None => {}
                }

                if scope_enabled {
                    let conn_writable = mcp.is_connection_writable(&conn_id);
                    if permission_toggle_pill(ui, conn_writable, warn_color, muted, theme, lang)
                        .clicked()
                    {
                        mcp.set_connection_allow_write(&conn_id, !conn_writable);
                        *action = McpDialogAction::ScopeChanged;
                    }
                }
            });
        });

        if is_expanded {
            if has_live_list {
                dialog.load_errors.remove(&conn_id);
            }
            if let Some(err) = dialog.load_errors.get(&conn_id) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = row_spacing_x;
                    ui.allocate_exact_size(vec2(chevron_w, 16.0), Sense::hover());
                    ui.label(RichText::new(err).small().color(error_color(theme)));
                });
            }

            for db in &known_dbs {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = row_spacing_x;
                    ui.allocate_exact_size(vec2(chevron_w, 18.0), Sense::hover());
                    let mut db_checked = mcp.is_database_allowed(&conn_id, db);
                    if ui
                        .checkbox(
                            &mut db_checked,
                            RichText::new(db).small().color(text_color(theme)),
                        )
                        .changed()
                    {
                        mcp.toggle_database(&conn_id, db, &known_dbs, has_live_list);
                        *action = McpDialogAction::ScopeChanged;
                    }
                });
            }

            if !has_live_list && !is_loading {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = row_spacing_x;
                    ui.allocate_exact_size(vec2(chevron_w, 20.0), Sense::hover());
                    let input = dialog
                        .custom_db_inputs
                        .entry(conn_id.clone())
                        .or_default();
                    let resp = ui.add(
                        TextEdit::singleline(input)
                            .font(FontId::proportional(11.5))
                            .hint_text(lang.t(
                                "输入数据库名后回车添加，或点击右侧「加载库」",
                                "Type database name to allow, or click 'Load DBs'",
                            ))
                            .desired_width(260.0),
                    );
                    let enter =
                        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let add_clicked = ui
                        .add(compact_button(lang.t("添加", "Add"), theme))
                        .clicked();
                    if (enter || add_clicked) && !input.trim().is_empty() {
                        let db_name = input.trim().to_string();
                        input.clear();
                        let scope = mcp.ensure_scope_mut(&conn_id);
                        scope.enabled = true;
                        match &mut scope.databases {
                            McpDatabaseScope::All => {
                                scope.databases = McpDatabaseScope::Selected(vec![db_name]);
                            }
                            McpDatabaseScope::Selected(list) => {
                                if !list.iter().any(|d| d == &db_name) {
                                    list.push(db_name);
                                    list.sort();
                                }
                            }
                        }
                        *action = McpDialogAction::ScopeChanged;
                    }
                });
            }

            ui.add_space(4.0);
        }

        ui.separator();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_dialog_renders_and_switches_read_only_to_allow_write() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 720.0));

        let mut mcp = McpConfig::default();
        mcp.set_connection_enabled("c1", true);
        let mut dialog = McpDialogState::default();
        dialog.open_with(&mcp);
        dialog.expanded_connections.insert("c1".into());
        dialog
            .fetched_databases
            .insert("c1".into(), vec!["shop".into(), "analytics".into()]);

        let conns = vec![ConnectionProfile {
            id: "c1".into(),
            name: "Dev Mongo".into(),
            host: "127.0.0.1".into(),
            port: 27017,
            ..Default::default()
        }];

        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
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
                    Language::Zh,
                );
            },
        );
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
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
                    Language::Zh,
                );
            },
        );

        let texts: Vec<&str> = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) => Some(ts.galley.text()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"运行中"));
        assert!(texts.contains(&"Dev Mongo"));
        assert!(!texts.contains(&"127.0.0.1:27017"));
        assert!(texts.contains(&"shop"));
        assert!(texts.contains(&"analytics"));

        let find_text_pos = |needle: &str| {
            out.shapes.iter().find_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) if ts.galley.text() == needle => Some(ts.pos),
                _ => None,
            })
        };
        let conn_pos = find_text_pos("Dev Mongo").expect("connection label");
        let analytics_pos = find_text_pos("analytics").expect("analytics label");
        let shop_pos = find_text_pos("shop").expect("shop label");
        assert!(
            (shop_pos.x - analytics_pos.x).abs() < 0.5,
            "database checkboxes should stack vertically in a single aligned column"
        );
        assert!(
            shop_pos.y > analytics_pos.y + 10.0 && analytics_pos.y > conn_pos.y + 10.0,
            "connection and databases should render on separate vertical rows"
        );

        let mut checkbox_rects: Vec<Rect> = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Rect(rs)
                    if (rs.rect.width() - rs.rect.height()).abs() < 1.0
                        && rs.rect.width() >= 10.0
                        && rs.rect.width() <= 20.0
                        && rs.rect.min.y >= conn_pos.y - 6.0
                        && rs.rect.max.y <= shop_pos.y + 20.0 =>
                {
                    Some(rs.rect)
                }
                _ => None,
            })
            .collect();
        checkbox_rects.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
        assert!(
            checkbox_rects.len() >= 3,
            "expected connection + 2 database checkbox rects, got {}",
            checkbox_rects.len()
        );
        let base_x = checkbox_rects[0].min.x;
        for r in &checkbox_rects {
            assert!(
                (r.min.x - base_x).abs() < 0.5,
                "checkbox left edge {r:?} should vertically align with connection checkbox x={base_x}"
            );
        }

        assert!(!mcp.is_connection_writable("c1"));
        let perm_rect = out
            .shapes
            .iter()
            .find_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) if ts.galley.text() == "只读" => {
                    Some(Rect::from_min_size(ts.pos, ts.galley.size()))
                }
                _ => None,
            })
            .expect("per-connection read-only pill should be rendered");
        let click = perm_rect.center();
        let mut action = McpDialogAction::None;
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
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: click,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                action = render_mcp_dialog(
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
                    Language::Zh,
                );
            },
        );
        assert_eq!(action, McpDialogAction::ScopeChanged);
        assert!(mcp.is_connection_writable("c1"));
    }

    #[test]
    fn parse_port_validates_bounds() {
        assert_eq!(parse_port_input("", Language::Zh).unwrap(), DEFAULT_MCP_PORT);
        assert_eq!(parse_port_input("27081", Language::En).unwrap(), 27081);
        assert!(parse_port_input("80", Language::En).is_err());
        assert!(parse_port_input("99999", Language::En).is_err());
        assert!(parse_port_input("abc", Language::En).is_err());
    }

    #[test]
    fn mcp_dialog_height_stays_stable_across_frames_and_after_shrinking() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply_theme(&ctx, ThemeMode::Light);
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 820.0));

        let mut mcp = McpConfig::default();
        mcp.set_connection_enabled("c1", true);
        mcp.set_connection_allow_write("c1", true);
        let mut dialog = McpDialogState::default();
        dialog.open_with(&mcp);
        dialog.expanded_connections.insert("c1".into());
        dialog.fetched_databases.insert(
            "c1".into(),
            (0..8).map(|i| format!("database_{i}")).collect(),
        );
        let conns = vec![ConnectionProfile {
            id: "c1".into(),
            name: "Local Mongo".into(),
            host: "127.0.0.1".into(),
            port: 27017,
            ..Default::default()
        }];

        let measure_window_height = |ctx: &egui::Context,
                                     dialog: &mut McpDialogState,
                                     mcp: &mut McpConfig,
                                     t: f64|
         -> f32 {
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(t),
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    let _ = render_mcp_dialog(
                        ctx,
                        dialog,
                        mcp,
                        &conns,
                        &[],
                        true,
                        Some(27080),
                        None,
                        false,
                        ThemeMode::Light,
                        Language::Zh,
                    );
                },
            );
            ctx.memory(|m| m.area_rect(egui::Id::new("rumo_mcp_dialog")))
                .expect("rumo_mcp_dialog area_rect should exist")
                .height()
        };

        let _ = measure_window_height(&ctx, &mut dialog, &mut mcp, 0.0);
        let h_start = measure_window_height(&ctx, &mut dialog, &mut mcp, 0.1);
        let mut h_end = h_start;
        for step in 1..=25 {
            h_end = measure_window_height(&ctx, &mut dialog, &mut mcp, 0.1 + step as f64 * 0.05);
        }
        assert!(
            (h_end - h_start).abs() < 0.5,
            "MCP dialog height drifted over 25 frames: start={h_start}, end={h_end}"
        );

        let win_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("rumo_mcp_dialog")))
            .unwrap();
        let drag_start = pos2(win_rect.center().x, win_rect.max.y - 2.0);
        let drag_end = pos2(win_rect.center().x, win_rect.min.y + 410.0);
        for (idx, events) in [
            vec![
                egui::Event::PointerMoved(drag_start),
                egui::Event::PointerButton {
                    pos: drag_start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerMoved(drag_end)],
            vec![egui::Event::PointerButton {
                pos: drag_end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(2.0 + idx as f64 * 0.05),
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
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
                        Language::Zh,
                    );
                },
            );
        }

        let h_after_shrink = measure_window_height(&ctx, &mut dialog, &mut mcp, 2.5);
        let mut h_after_wait = h_after_shrink;
        for step in 1..=25 {
            h_after_wait =
                measure_window_height(&ctx, &mut dialog, &mut mcp, 2.5 + step as f64 * 0.05);
        }
        assert!(
            (h_after_wait - h_after_shrink).abs() < 0.5,
            "MCP dialog grew back after user shrank it: after_shrink={h_after_shrink}, after_25_frames={h_after_wait}"
        );
    }

    #[test]
    fn mcp_dialog_shows_manual_db_input_with_default_db_and_clears_stale_errors() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 720.0));
        let mut mcp = McpConfig::default();
        let mut dialog = McpDialogState::default();
        dialog
            .load_errors
            .insert("c1".into(), "old stale error".into());
        dialog.open_with(&mcp);
        assert!(dialog.load_errors.is_empty(), "open_with must clear stale load_errors");

        dialog.expanded_connections.insert("c1".into());
        let conns = vec![ConnectionProfile {
            id: "c1".into(),
            name: "Dev".into(),
            default_database: "app".into(),
            ..Default::default()
        }];

        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let _ = render_mcp_dialog(
                    ctx,
                    &mut dialog,
                    &mut mcp,
                    &conns,
                    &[],
                    false,
                    None,
                    None,
                    false,
                    ThemeMode::Light,
                    Language::En,
                );
            },
        );
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let _ = render_mcp_dialog(
                    ctx,
                    &mut dialog,
                    &mut mcp,
                    &conns,
                    &[],
                    false,
                    None,
                    None,
                    false,
                    ThemeMode::Light,
                    Language::En,
                );
            },
        );
        let texts: Vec<&str> = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) => Some(ts.galley.text()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"app"));
        assert!(
            texts.contains(&"Add"),
            "manual DB add control must remain available when live DB list has not been loaded"
        );
    }
}

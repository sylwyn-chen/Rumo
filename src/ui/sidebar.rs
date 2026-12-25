use std::collections::{HashMap, HashSet};

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Frame, Id, Key, Margin, Modifiers, Rect,
    RichText, ScrollArea, Sense, SidePanel, Stroke, Ui,
};

use crate::config::{ConnectionProfile, ThemeMode};
use crate::i18n::Language;
use crate::mongo::{CollectionInfo, DatabaseInfo, MongoSession};
use crate::ui::icons::{flat_toolbar_button, paint_icon_opt, IconKind};
use crate::ui::theme::{
    border_color, hover_overlay, muted_text_color, row_selected_bg, row_selected_unfocused_bg,
    search_field, selected_text_color, sidebar_bg, style_context_menu, text_color,
};

pub struct ConnectedServer {
    pub session: MongoSession,
    pub expanded: bool,
    pub databases: Vec<DatabaseInfo>,
    pub loading_databases: bool,
    pub collections_by_db: HashMap<String, Vec<CollectionInfo>>,
    pub expanded_dbs: HashSet<String>,
    pub loading_dbs: HashSet<String>,
    pub db_req_id: u64,
    pub coll_req_ids: HashMap<String, u64>,
}

impl ConnectedServer {
    pub fn new(session: MongoSession) -> Self {
        Self {
            session,
            expanded: true,
            databases: Vec::new(),
            loading_databases: false,
            collections_by_db: HashMap::new(),
            expanded_dbs: HashSet::new(),
            loading_dbs: HashSet::new(),
            db_req_id: 0,
            coll_req_ids: HashMap::new(),
        }
    }
}

pub enum SidebarAction {
    None,
    OpenConnectionManager,
    QuickConnect(String),
    SelectServer(String),
    CreateDatabase(String),
    RefreshDatabases(String),
    DisconnectServer(String),
    CreateCollection {
        connection_id: String,
        database: String,
    },
    LoadCollections {
        connection_id: String,
        database: String,
    },
    SelectCollection {
        connection_id: String,
        database: String,
        collection: String,
    },
    OpenCollection {
        connection_id: String,
        database: String,
        collection: String,
        force_new_tab: bool,
    },
    NewDocument {
        connection_id: String,
        database: String,
        collection: String,
    },
    ExportCollection {
        connection_id: String,
        database: String,
        collection: String,
    },
    ImportCollection {
        connection_id: String,
        database: String,
        collection: String,
    },
}

fn collect_visible_collections(
    servers: &[ConnectedServer],
    query: &str,
) -> Vec<(String, String, String)> {
    let mut visible = Vec::new();
    for server in servers {
        if !server.expanded {
            continue;
        }
        let conn_id = &server.session.connection_id;
        for db in &server.databases {
            let db_matches = query.is_empty() || db.name.to_lowercase().contains(query);
            let loaded = server.collections_by_db.get(&db.name);
            let matching: Vec<&CollectionInfo> = loaded
                .map(|list| {
                    list.iter()
                        .filter(|c| {
                            query.is_empty()
                                || db_matches
                                || c.name.to_lowercase().contains(query)
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !query.is_empty() && !db_matches && matching.is_empty() {
                continue;
            }
            let is_open = server.expanded_dbs.contains(&db.name)
                || (!query.is_empty() && !matching.is_empty());
            if !is_open || server.loading_dbs.contains(&db.name) {
                continue;
            }
            for coll in matching {
                visible.push((conn_id.clone(), db.name.clone(), coll.name.clone()));
            }
        }
    }
    visible
}

#[allow(clippy::too_many_arguments)]
pub fn render_sidebar(
    ctx: &egui::Context,
    theme: ThemeMode,
    lang: Language,
    servers: &mut [ConnectedServer],
    selected_server_id: Option<&str>,
    saved_connections: &[ConnectionProfile],
    filter_text: &mut String,
    selected_collection: Option<(&str, &str, &str)>,
    active_target: Option<(&str, &str, &str)>,
    sidebar_focused: &mut bool,
    allow_keyboard_nav: bool,
) -> SidebarAction {
    let mut action = SidebarAction::None;

    SidePanel::left("rumo_sidebar")
        .resizable(true)
        .default_width(240.0)
        .width_range(190.0..=440.0)
        .frame(
            Frame::new()
                .fill(sidebar_bg(theme))
                .stroke(Stroke::new(1.0_f32, border_color(theme)))
                .inner_margin(Margin::same(0)),
        )
        .show(ctx, |ui| {
            let panel_rect = ui.max_rect();
            let clicked_in_sidebar = if allow_keyboard_nav {
                let pressed_pos = ctx.input(|i| {
                    if i.pointer.primary_pressed() || i.pointer.secondary_pressed() {
                        i.pointer.interact_pos()
                    } else {
                        None
                    }
                });
                if let Some(pos) = pressed_pos {
                    if panel_rect.contains(pos) {
                        *sidebar_focused = true;
                        true
                    } else {
                        if !ctx.memory(|m| m.any_popup_open()) {
                            *sidebar_focused = false;
                        }
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            let filter_id_key = Id::new("rumo_sidebar_filter_id");
            let prev_filter_id: Option<Id> = ctx.data(|d| d.get_temp(filter_id_key));
            let filter_had_focus =
                prev_filter_id.is_some_and(|id| ctx.memory(|m| m.has_focus(id)));
            let non_sidebar_wants_kb = ctx.wants_keyboard_input() && !filter_had_focus;
            if !clicked_in_sidebar && non_sidebar_wants_kb {
                *sidebar_focused = false;
            }

            let query = filter_text.trim().to_lowercase();
            let visible_collections = collect_visible_collections(servers, &query);
            let mut effective_selected: Option<(String, String, String)> =
                selected_collection.map(|(c, d, n)| (c.to_string(), d.to_string(), n.to_string()));
            let mut scroll_to_collection: Option<(String, String, String)> = None;

            let can_handle_kb = allow_keyboard_nav
                && *sidebar_focused
                && !non_sidebar_wants_kb
                && !visible_collections.is_empty();
            if can_handle_kb {
                let cur_idx = effective_selected.as_ref().and_then(|sel| {
                    visible_collections
                        .iter()
                        .position(|item| item == sel)
                });
                let key_down = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
                let key_up = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
                let key_enter = cur_idx.is_some()
                    && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));

                if key_down {
                    let next_idx = match cur_idx {
                        Some(i) => (i + 1).min(visible_collections.len() - 1),
                        None => 0,
                    };
                    let target = visible_collections[next_idx].clone();
                    effective_selected = Some(target.clone());
                    scroll_to_collection = Some(target.clone());
                    action = SidebarAction::SelectCollection {
                        connection_id: target.0,
                        database: target.1,
                        collection: target.2,
                    };
                } else if key_up {
                    let prev_idx = match cur_idx {
                        Some(i) => i.saturating_sub(1),
                        None => 0,
                    };
                    let target = visible_collections[prev_idx].clone();
                    effective_selected = Some(target.clone());
                    scroll_to_collection = Some(target.clone());
                    action = SidebarAction::SelectCollection {
                        connection_id: target.0,
                        database: target.1,
                        collection: target.2,
                    };
                } else if key_enter {
                    if let Some(i) = cur_idx {
                        let target = visible_collections[i].clone();
                        scroll_to_collection = Some(target.clone());
                        action = SidebarAction::OpenCollection {
                            connection_id: target.0,
                            database: target.1,
                            collection: target.2,
                            force_new_tab: false,
                        };
                    }
                }
            }

            let filter_resp = Frame::new()
                .inner_margin(Margin {
                    left: 10,
                    right: 10,
                    top: 10,
                    bottom: 2,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    search_field(ui, filter_text, lang.t("筛选", "Filter"), theme)
                })
                .inner;
            ctx.data_mut(|d| d.insert_temp(filter_id_key, filter_resp.id));
            if filter_resp.has_focus() {
                *sidebar_focused = true;
            } else if clicked_in_sidebar {
                if let Some(focused) = ctx.memory(|m| m.focused()) {
                    if focused != filter_resp.id {
                        ctx.memory_mut(|m| m.surrender_focus(focused));
                    }
                }
            }

            let sidebar_visual_focused = allow_keyboard_nav && *sidebar_focused;

            ScrollArea::vertical()
                .id_salt("sidebar_tree_scroll")
                .auto_shrink([false, false])
                .show_viewport(ui, |ui, viewport| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let scroll_origin_y = ui.cursor().min.y;
                    let vis_min = viewport.min.y - 48.0;
                    let vis_max = viewport.max.y + 48.0;
                    let query = filter_text.trim().to_lowercase();
                    let connected_ids: HashSet<String> = servers
                        .iter()
                        .map(|s| s.session.connection_id.clone())
                        .collect();

                    if !servers.is_empty() {
                        ui.add_space(6.0);
                        sidebar_section_row(
                            ui,
                            lang.t("连接", "Connections"),
                            theme,
                            |ui| {
                                if let Some(sel) = selected_server_id.or_else(|| {
                                    servers.first().map(|s| s.session.connection_id.as_str())
                                }) {
                                    if flat_toolbar_button(
                                        ui,
                                        IconKind::Refresh,
                                        "",
                                        true,
                                        false,
                                        theme,
                                    )
                                    .on_hover_text(lang.t("刷新数据库", "Refresh databases"))
                                    .clicked()
                                    {
                                        action =
                                            SidebarAction::RefreshDatabases(sel.to_string());
                                    }
                                    if flat_toolbar_button(
                                        ui,
                                        IconKind::Plus,
                                        "",
                                        true,
                                        false,
                                        theme,
                                    )
                                    .on_hover_text(lang.t("新建数据库…", "Create database…"))
                                    .clicked()
                                    {
                                        action =
                                            SidebarAction::CreateDatabase(sel.to_string());
                                    }
                                }
                            },
                        );
                    }

                    for server in servers.iter_mut() {
                        let conn_id = server.session.connection_id.clone();
                        let is_sel_server = selected_server_id == Some(conn_id.as_str())
                            && effective_selected.is_none();
                        let root = source_row(
                            ui,
                            0,
                            Some(server.expanded),
                            IconKind::Server,
                            &server.session.connection_name,
                            None,
                            is_sel_server,
                            sidebar_visual_focused,
                            true,
                            theme,
                        )
                        .on_hover_text(&server.session.endpoint_display);

                        if root.clicked() {
                            server.expanded = !server.expanded;
                            action = SidebarAction::SelectServer(conn_id.clone());
                        }
                        root.context_menu(|ui| {
                            style_context_menu(ui, theme);
                            if ui
                                .button(lang.t("新建数据库…", "Create Database…"))
                                .clicked()
                            {
                                action = SidebarAction::CreateDatabase(conn_id.clone());
                                ui.close_menu();
                            }
                            if ui.button(lang.t("刷新数据库", "Refresh Databases")).clicked() {
                                action = SidebarAction::RefreshDatabases(conn_id.clone());
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button(lang.t("断开连接", "Disconnect")).clicked() {
                                action = SidebarAction::DisconnectServer(conn_id.clone());
                                ui.close_menu();
                            }
                        });

                        if !server.expanded {
                            continue;
                        }

                        if server.databases.is_empty() {
                            let msg = if server.loading_databases {
                                lang.t("正在加载…", "Loading…")
                            } else {
                                lang.t("没有数据库", "No databases")
                            };
                            hint_row(ui, 1, msg, server.loading_databases, theme);
                            continue;
                        }

                        for db in &server.databases {
                            let db_matches =
                                query.is_empty() || db.name.to_lowercase().contains(&query);
                            let loaded = server.collections_by_db.get(&db.name);
                            let matching: Vec<&CollectionInfo> = loaded
                                .map(|list| {
                                    list.iter()
                                        .filter(|c| {
                                            query.is_empty()
                                                || db_matches
                                                || c.name.to_lowercase().contains(&query)
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            if !query.is_empty() && !db_matches && matching.is_empty() {
                                continue;
                            }

                            let is_open = server.expanded_dbs.contains(&db.name)
                                || (!query.is_empty() && !matching.is_empty());
                            let suffix = loaded
                                .map(|l| l.len().to_string())
                                .or_else(|| db.size_on_disk.filter(|s| *s > 0).map(format_bytes));
                            let is_active_db = active_target
                                .is_some_and(|(c, d, _)| c == conn_id && d == db.name);

                            let db_resp = source_row(
                                ui,
                                1,
                                Some(is_open),
                                IconKind::Database,
                                &db.name,
                                suffix.as_deref(),
                                false,
                                sidebar_visual_focused,
                                is_active_db,
                                theme,
                            );
                            if db_resp.clicked() {
                                if server.expanded_dbs.contains(&db.name) {
                                    server.expanded_dbs.remove(&db.name);
                                } else {
                                    server.expanded_dbs.insert(db.name.clone());
                                    if !server.collections_by_db.contains_key(&db.name) {
                                        action = SidebarAction::LoadCollections {
                                            connection_id: conn_id.clone(),
                                            database: db.name.clone(),
                                        };
                                    }
                                }
                            }
                            db_resp.context_menu(|ui| {
                                style_context_menu(ui, theme);
                                if ui
                                    .button(lang.t("新建集合…", "Create Collection…"))
                                    .clicked()
                                {
                                    action = SidebarAction::CreateCollection {
                                        connection_id: conn_id.clone(),
                                        database: db.name.clone(),
                                    };
                                    ui.close_menu();
                                }
                                if ui.button(lang.t("刷新集合", "Refresh Collections")).clicked() {
                                    server.expanded_dbs.insert(db.name.clone());
                                    action = SidebarAction::LoadCollections {
                                        connection_id: conn_id.clone(),
                                        database: db.name.clone(),
                                    };
                                    ui.close_menu();
                                }
                            });

                            if !is_open {
                                continue;
                            }

                            if server.loading_dbs.contains(&db.name) {
                                hint_row(ui, 2, lang.t("正在加载…", "Loading…"), true, theme);
                                continue;
                            }
                            let Some(colls) = loaded else {
                                continue;
                            };
                            if colls.is_empty() {
                                hint_row(ui, 2, lang.t("没有集合", "No collections"), false, theme);
                            }

                            const COLL_ROW_H: f32 = 24.0;
                            let mut skipped_coll_h = 0.0_f32;
                            for coll in matching {
                                let should_scroll = scroll_to_collection
                                    .as_ref()
                                    .is_some_and(|(c, d, n)| {
                                        c == &conn_id && d == &db.name && n == &coll.name
                                    });
                                let row_top = (ui.cursor().min.y - scroll_origin_y) + skipped_coll_h;
                                if !should_scroll
                                    && (row_top + COLL_ROW_H < vis_min || row_top > vis_max)
                                {
                                    skipped_coll_h += COLL_ROW_H;
                                    continue;
                                }
                                if skipped_coll_h > 0.0 {
                                    ui.allocate_space(vec2(1.0, skipped_coll_h));
                                    skipped_coll_h = 0.0;
                                }
                                let selected = effective_selected.as_ref().is_some_and(|(c, d, n)| {
                                    c == &conn_id && d == &db.name && n == &coll.name
                                });
                                let is_active_coll = active_target.is_some_and(|(c, d, n)| {
                                    c == conn_id && d == db.name && n == coll.name
                                });
                                let icon = if coll.collection_type == "view" {
                                    IconKind::View
                                } else {
                                    IconKind::Collection
                                };
                                let c_resp = source_row(
                                    ui,
                                    2,
                                    None,
                                    icon,
                                    &coll.name,
                                    None,
                                    selected,
                                    sidebar_visual_focused,
                                    is_active_coll,
                                    theme,
                                );
                                if should_scroll {
                                    c_resp.scroll_to_me(None);
                                }
                                let select_action = || SidebarAction::SelectCollection {
                                    connection_id: conn_id.clone(),
                                    database: db.name.clone(),
                                    collection: coll.name.clone(),
                                };
                                let open_action = |force: bool| SidebarAction::OpenCollection {
                                    connection_id: conn_id.clone(),
                                    database: db.name.clone(),
                                    collection: coll.name.clone(),
                                    force_new_tab: force,
                                };
                                if c_resp.double_clicked() {
                                    action = open_action(false);
                                } else if c_resp.clicked() || c_resp.secondary_clicked() {
                                    action = select_action();
                                }
                                c_resp.context_menu(|ui| {
                                    style_context_menu(ui, theme);
                                    if ui.button(lang.t("打开", "Open")).clicked() {
                                        action = open_action(false);
                                        ui.close_menu();
                                    }
                                    if ui
                                        .button(lang.t("在新标签页打开", "Open in New Tab"))
                                        .clicked()
                                    {
                                        action = open_action(true);
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button(lang.t("新建文档…", "Insert Document…")).clicked()
                                    {
                                        action = SidebarAction::NewDocument {
                                            connection_id: conn_id.clone(),
                                            database: db.name.clone(),
                                            collection: coll.name.clone(),
                                        };
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button(lang.t("导出数据…", "Export…")).clicked() {
                                        action = SidebarAction::ExportCollection {
                                            connection_id: conn_id.clone(),
                                            database: db.name.clone(),
                                            collection: coll.name.clone(),
                                        };
                                        ui.close_menu();
                                    }
                                    if coll.collection_type != "view"
                                        && ui.button(lang.t("导入数据…", "Import…")).clicked()
                                    {
                                        action = SidebarAction::ImportCollection {
                                            connection_id: conn_id.clone(),
                                            database: db.name.clone(),
                                            collection: coll.name.clone(),
                                        };
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button(lang.t("刷新", "Refresh")).clicked() {
                                        action = SidebarAction::LoadCollections {
                                            connection_id: conn_id.clone(),
                                            database: db.name.clone(),
                                        };
                                        ui.close_menu();
                                    }
                                });
                            }
                            if skipped_coll_h > 0.0 {
                                ui.allocate_space(vec2(1.0, skipped_coll_h));
                            }
                        }
                    }

                    let favorites: Vec<&ConnectionProfile> = saved_connections
                        .iter()
                        .filter(|p| !connected_ids.contains(&p.id))
                        .filter(|p| query.is_empty() || p.name.to_lowercase().contains(&query))
                        .collect();

                    ui.add_space(10.0);
                    sidebar_section_row(ui, lang.t("收藏", "Favorites"), theme, |ui| {
                        if flat_toolbar_button(ui, IconKind::Plus, "", true, false, theme)
                            .on_hover_text(lang.t("管理连接…", "Manage connections…"))
                            .clicked()
                        {
                            action = SidebarAction::OpenConnectionManager;
                        }
                    });

                    if favorites.is_empty() {
                        if saved_connections.is_empty() {
                            hint_row(
                                ui,
                                0,
                                lang.t("点击 + 新建连接", "Click + to add a connection"),
                                false,
                                theme,
                            );
                        }
                    } else {
                        for profile in favorites {
                            let resp = source_row(
                                ui,
                                0,
                                None,
                                IconKind::Server,
                                &profile.name,
                                None,
                                false,
                                sidebar_visual_focused,
                                false,
                                theme,
                            )
                            .on_hover_text(format!(
                                "{}\n{}",
                                profile.display_endpoint(),
                                lang.t("单击连接", "Click to connect")
                            ));
                            if resp.clicked() {
                                action = SidebarAction::QuickConnect(profile.id.clone());
                            }
                        }
                    }
                    ui.add_space(10.0);
                });
        });

    action
}

fn sidebar_section_row(
    ui: &mut Ui,
    title: &str,
    theme: ThemeMode,
    right_btn: impl FnOnce(&mut Ui),
) {
    let w = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(w, 26.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(14.0);
            ui.label(
                RichText::new(title.to_uppercase())
                    .size(10.5)
                    .strong()
                    .color(muted_text_color(theme)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                right_btn(ui);
            });
        },
    );
    ui.add_space(2.0);
}

fn hint_row(ui: &mut Ui, depth: usize, text: &str, spinner: bool, theme: ThemeMode) {
    ui.horizontal(|ui| {
        ui.set_height(22.0);
        ui.add_space(28.0 + depth as f32 * 14.0);
        if spinner {
            ui.add(egui::Spinner::new().size(11.0));
        }
        ui.label(RichText::new(text).small().color(muted_text_color(theme)));
    });
}

#[allow(clippy::too_many_arguments)]
fn source_row(
    ui: &mut Ui,
    depth: usize,
    expanded: Option<bool>,
    icon: IconKind,
    label: &str,
    suffix: Option<&str>,
    selected: bool,
    focused: bool,
    bold: bool,
    theme: ThemeMode,
) -> egui::Response {
    let h = 24.0_f32;
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());

    if ui.is_rect_visible(rect) {
        let pill = Rect::from_min_max(
            pos2(rect.min.x + 8.0, rect.min.y + 1.0),
            pos2(rect.max.x - 8.0, rect.max.y - 1.0),
        );
        let p = ui.painter();
        let active_selected = selected && focused;
        if active_selected {
            p.rect_filled(pill, CornerRadius::same(5), row_selected_bg(theme));
        } else if selected {
            p.rect_filled(pill, CornerRadius::same(5), row_selected_unfocused_bg(theme));
        } else if resp.hovered() {
            p.rect_filled(pill, CornerRadius::same(5), hover_overlay(theme));
        }

        let fg = if active_selected {
            selected_text_color(theme)
        } else {
            text_color(theme)
        };
        let tint = active_selected.then_some(fg);
        let x0 = pill.min.x + 4.0 + depth as f32 * 14.0;
        let cy = rect.center().y;

        if let Some(open) = expanded {
            let ar = Rect::from_center_size(pos2(x0 + 5.0, cy), vec2(10.5, 10.5));
            let kind = if open {
                IconKind::ChevronDown
            } else {
                IconKind::ChevronRight
            };
            paint_icon_opt(p, ar, kind, theme, tint);
        }

        let icon_rect = Rect::from_center_size(pos2(x0 + 19.0, cy), vec2(14.5, 14.5));
        paint_icon_opt(p, icon_rect, icon, theme, tint);

        let text_x = x0 + 31.0;
        let suffix_w = if suffix.is_some() { 46.0 } else { 4.0 };
        let clip = Rect::from_min_max(
            pos2(text_x, rect.min.y),
            pos2((pill.max.x - suffix_w).max(text_x + 16.0), rect.max.y),
        );
        let font = if bold {
            FontId::proportional(12.2)
        } else {
            FontId::proportional(12.1)
        };
        p.with_clip_rect(clip)
            .text(pos2(text_x, cy), Align2::LEFT_CENTER, label, font, fg);

        if let Some(suf) = suffix {
            let c = if active_selected {
                Color32::from_white_alpha(200)
            } else {
                muted_text_color(theme)
            };
            p.text(
                pos2(pill.max.x - 8.0, cy),
                Align2::RIGHT_CENTER,
                suf,
                FontId::proportional(11.0),
                c,
            );
        }
    }

    resp
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, RawInput};
    use mongodb::options::{ClientOptions, ServerAddress};

    fn make_test_server() -> ConnectedServer {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let client = rt.block_on(async {
            let opts = ClientOptions::builder()
                .hosts(vec![ServerAddress::Tcp {
                    host: "127.0.0.1".to_string(),
                    port: Some(27017),
                }])
                .build();
            mongodb::Client::with_options(opts).expect("client")
        });
        let session = MongoSession {
            client,
            connection_id: "conn-1".to_string(),
            connection_name: "Local".to_string(),
            endpoint_display: "127.0.0.1:27017".to_string(),
            default_database: None,
        };
        let mut srv = ConnectedServer::new(session);
        srv.databases = vec![DatabaseInfo {
            name: "shop".to_string(),
            size_on_disk: Some(4096),
            empty: false,
        }];
        srv.expanded_dbs.insert("shop".to_string());
        srv.collections_by_db.insert(
            "shop".to_string(),
            vec![
                CollectionInfo {
                    name: "orders".to_string(),
                    collection_type: "collection".to_string(),
                },
                CollectionInfo {
                    name: "users".to_string(),
                    collection_type: "collection".to_string(),
                },
            ],
        );
        srv
    }

    fn find_text_pos(out: &egui::FullOutput, label: &str) -> egui::Pos2 {
        out.shapes
            .iter()
            .find_map(|cs| match &cs.shape {
                egui::epaint::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("label '{label}' not found in sidebar output"))
    }

    fn click_events(pos: egui::Pos2, button: PointerButton, time: f64) -> RawInput {
        RawInput {
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            events: vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos,
                    button,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn collection_single_click_selects_and_double_click_opens() {
        let ctx = egui::Context::default();
        let mut servers = vec![make_test_server()];
        let mut filter = String::new();
        let mut sidebar_focused = false;

        let run_frame = |raw: RawInput,
                         servers: &mut [ConnectedServer],
                         filter: &mut String,
                         sel: Option<(&str, &str, &str)>,
                         focused: &mut bool|
         -> (SidebarAction, egui::FullOutput) {
            let mut act = SidebarAction::None;
            let out = ctx.run(raw, |ctx| {
                act = render_sidebar(
                    ctx,
                    ThemeMode::Dark,
                    Language::Zh,
                    servers,
                    Some("conn-1"),
                    &[],
                    filter,
                    sel,
                    None,
                    focused,
                    true,
                );
            });
            (act, out)
        };

        let init_raw = RawInput {
            time: Some(0.0),
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        let (_, init_out) = run_frame(init_raw, &mut servers, &mut filter, None, &mut sidebar_focused);
        let orders_pos = find_text_pos(&init_out, "orders");
        let users_pos = find_text_pos(&init_out, "users");

        let (act1, _) = run_frame(
            click_events(orders_pos, PointerButton::Primary, 1.0),
            &mut servers,
            &mut filter,
            None,
            &mut sidebar_focused,
        );
        assert!(sidebar_focused);
        let selected_coll = match act1 {
            SidebarAction::SelectCollection {
                connection_id,
                database,
                collection,
            } => {
                assert_eq!(connection_id, "conn-1");
                assert_eq!(database, "shop");
                assert_eq!(collection, "orders");
                Some((connection_id, database, collection))
            }
            _ => panic!("expected SelectCollection on single click"),
        };

        let sel_ref = selected_coll
            .as_ref()
            .map(|(c, d, n)| (c.as_str(), d.as_str(), n.as_str()));
        let (act2, _) = run_frame(
            click_events(orders_pos, PointerButton::Primary, 3.0),
            &mut servers,
            &mut filter,
            sel_ref,
            &mut sidebar_focused,
        );
        assert!(matches!(
            act2,
            SidebarAction::SelectCollection { ref collection, .. } if collection == "orders"
        ));

        let (act3, _) = run_frame(
            click_events(orders_pos, PointerButton::Primary, 3.15),
            &mut servers,
            &mut filter,
            sel_ref,
            &mut sidebar_focused,
        );
        assert!(matches!(
            act3,
            SidebarAction::OpenCollection {
                ref collection,
                force_new_tab: false,
                ..
            } if collection == "orders"
        ));

        let (act4, _) = run_frame(
            click_events(users_pos, PointerButton::Primary, 3.25),
            &mut servers,
            &mut filter,
            sel_ref,
            &mut sidebar_focused,
        );
        assert!(matches!(
            act4,
            SidebarAction::SelectCollection { ref collection, .. } if collection == "users"
        ));

        let (act5, _) = run_frame(
            click_events(users_pos, PointerButton::Secondary, 5.0),
            &mut servers,
            &mut filter,
            sel_ref,
            &mut sidebar_focused,
        );
        assert!(matches!(
            act5,
            SidebarAction::SelectCollection { ref collection, .. } if collection == "users"
        ));
    }

    fn key_input(key: Key, time: f64, screen_h: f32) -> RawInput {
        RawInput {
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, screen_h))),
            events: vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn sidebar_keyboard_nav_moves_collections_opens_on_enter_and_respects_focus() {
        use crate::mongo::DocumentItem;
        use crate::ui::result_tree::render_result_tree;
        use mongodb::bson::doc;

        let ctx = egui::Context::default();
        let mut srv = make_test_server();
        srv.databases.push(DatabaseInfo {
            name: "analytics".to_string(),
            size_on_disk: Some(1024),
            empty: false,
        });
        srv.expanded_dbs.insert("analytics".to_string());
        srv.collections_by_db.insert(
            "analytics".to_string(),
            vec![CollectionInfo {
                name: "events".to_string(),
                collection_type: "collection".to_string(),
            }],
        );
        let mut servers = vec![srv];
        let mut filter = String::new();
        let mut sidebar_focused = false;
        let mut selected_coll: Option<(String, String, String)> = None;

        let docs: Vec<DocumentItem> = (0..5_i32)
            .map(|i| DocumentItem::from_document(doc! { "_id": i, "k": format!("v{i}") }))
            .collect();
        let mut doc_sel = Some(0);
        let mut tree_path = Some("doc:0".to_string());
        let mut tree_exp = HashSet::new();

        let run_both = |raw: RawInput,
                        servers: &mut [ConnectedServer],
                        filter: &mut String,
                        selected_coll: &mut Option<(String, String, String)>,
                        sidebar_focused: &mut bool,
                        doc_sel: &mut Option<usize>,
                        tree_path: &mut Option<String>,
                        tree_exp: &mut HashSet<String>|
         -> (SidebarAction, egui::FullOutput) {
            let mut act = SidebarAction::None;
            let out = ctx.run(raw, |ctx| {
                let sel_ref = selected_coll
                    .as_ref()
                    .map(|(c, d, n)| (c.as_str(), d.as_str(), n.as_str()));
                act = render_sidebar(
                    ctx,
                    ThemeMode::Dark,
                    Language::Zh,
                    servers,
                    Some("conn-1"),
                    &[],
                    filter,
                    sel_ref,
                    None,
                    sidebar_focused,
                    true,
                );
                if let SidebarAction::SelectCollection {
                    ref connection_id,
                    ref database,
                    ref collection,
                } = act
                {
                    *selected_coll =
                        Some((connection_id.clone(), database.clone(), collection.clone()));
                }
                let result_allow_kb = !*sidebar_focused;
                egui::CentralPanel::default().show(ctx, |ui| {
                    render_result_tree(
                        ui,
                        1,
                        &docs,
                        doc_sel,
                        tree_path,
                        tree_exp,
                        0,
                        result_allow_kb,
                        ThemeMode::Dark,
                        Language::Zh,
                    );
                });
            });
            (act, out)
        };

        let init_raw = RawInput {
            time: Some(0.0),
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        let (_, init_out) = run_both(
            init_raw,
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
            &mut doc_sel,
            &mut tree_path,
            &mut tree_exp,
        );
        let orders_pos = find_text_pos(&init_out, "orders");

        let _ = run_both(
            click_events(orders_pos, PointerButton::Primary, 1.0),
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
            &mut doc_sel,
            &mut tree_path,
            &mut tree_exp,
        );
        assert!(sidebar_focused);
        assert_eq!(
            selected_coll,
            Some((
                "conn-1".to_string(),
                "shop".to_string(),
                "orders".to_string()
            ))
        );
        assert_eq!(doc_sel, Some(0));

        let _ = run_both(
            key_input(Key::ArrowDown, 1.5, 600.0),
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
            &mut doc_sel,
            &mut tree_path,
            &mut tree_exp,
        );
        assert_eq!(
            selected_coll,
            Some((
                "conn-1".to_string(),
                "shop".to_string(),
                "users".to_string()
            ))
        );
        assert_eq!(doc_sel, Some(0));

        let _ = run_both(
            key_input(Key::ArrowDown, 2.0, 600.0),
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
            &mut doc_sel,
            &mut tree_path,
            &mut tree_exp,
        );
        assert_eq!(
            selected_coll,
            Some((
                "conn-1".to_string(),
                "analytics".to_string(),
                "events".to_string()
            ))
        );
        assert_eq!(doc_sel, Some(0));

        let _ = run_both(
            key_input(Key::ArrowUp, 2.5, 600.0),
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
            &mut doc_sel,
            &mut tree_path,
            &mut tree_exp,
        );
        assert_eq!(
            selected_coll,
            Some((
                "conn-1".to_string(),
                "shop".to_string(),
                "users".to_string()
            ))
        );

        let (enter_act, _) = run_both(
            key_input(Key::Enter, 3.0, 600.0),
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
            &mut doc_sel,
            &mut tree_path,
            &mut tree_exp,
        );
        assert!(matches!(
            enter_act,
            SidebarAction::OpenCollection {
                ref database,
                ref collection,
                force_new_tab: false,
                ..
            } if database == "shop" && collection == "users"
        ));

        let _ = run_both(
            click_events(pos2(500.0, 200.0), PointerButton::Primary, 4.0),
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
            &mut doc_sel,
            &mut tree_path,
            &mut tree_exp,
        );
        assert!(!sidebar_focused);

        let (act_after_unfocus, _) = run_both(
            key_input(Key::ArrowDown, 4.5, 600.0),
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
            &mut doc_sel,
            &mut tree_path,
            &mut tree_exp,
        );
        assert!(matches!(act_after_unfocus, SidebarAction::None));
        assert_eq!(
            selected_coll,
            Some((
                "conn-1".to_string(),
                "shop".to_string(),
                "users".to_string()
            ))
        );
        assert_eq!(doc_sel, Some(1));

        let (enter_unfocused, _) = run_both(
            key_input(Key::Enter, 5.0, 600.0),
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
            &mut doc_sel,
            &mut tree_path,
            &mut tree_exp,
        );
        assert!(matches!(enter_unfocused, SidebarAction::None));
    }

    #[test]
    fn sidebar_long_collection_list_scrolls_smoothly_and_never_jumps_at_bottom() {
        let ctx = egui::Context::default();
        let mut srv = make_test_server();
        srv.collections_by_db.insert(
            "shop".to_string(),
            (0..40)
                .map(|i| CollectionInfo {
                    name: format!("coll_{i:02}"),
                    collection_type: "collection".to_string(),
                })
                .collect(),
        );
        let mut servers = vec![srv];
        let mut filter = String::new();
        let mut sidebar_focused = true;
        let mut selected_coll = Some((
            "conn-1".to_string(),
            "shop".to_string(),
            "coll_00".to_string(),
        ));
        let screen_h = 260.0_f32;

        let run = |raw: RawInput,
                   servers: &mut [ConnectedServer],
                   filter: &mut String,
                   sel: &mut Option<(String, String, String)>,
                   focused: &mut bool|
         -> Vec<(String, f32)> {
            let out = ctx.run(raw, |ctx| {
                let sel_ref = sel
                    .as_ref()
                    .map(|(c, d, n)| (c.as_str(), d.as_str(), n.as_str()));
                let act = render_sidebar(
                    ctx,
                    ThemeMode::Dark,
                    Language::Zh,
                    servers,
                    Some("conn-1"),
                    &[],
                    filter,
                    sel_ref,
                    None,
                    focused,
                    true,
                );
                if let SidebarAction::SelectCollection {
                    connection_id,
                    database,
                    collection,
                } = act
                {
                    *sel = Some((connection_id, database, collection));
                }
            });
            fn collect_colls(shape: &egui::epaint::Shape, out: &mut Vec<(String, f32)>) {
                match shape {
                    egui::epaint::Shape::Text(t) if t.galley.text().starts_with("coll_") => {
                        out.push((t.galley.text().to_string(), t.pos.y));
                    }
                    egui::epaint::Shape::Vec(v) => {
                        for child in v {
                            collect_colls(child, out);
                        }
                    }
                    _ => {}
                }
            }
            let mut rows = Vec::new();
            for cs in &out.shapes {
                collect_colls(&cs.shape, &mut rows);
            }
            rows
        };

        let idle = |t: f64| RawInput {
            time: Some(t),
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, screen_h))),
            ..Default::default()
        };

        let _ = run(idle(0.0), &mut servers, &mut filter, &mut selected_coll, &mut sidebar_focused);
        let mut t = 1.0;
        for _ in 0..42 {
            let _ = run(
                key_input(Key::ArrowDown, t, screen_h),
                &mut servers,
                &mut filter,
                &mut selected_coll,
                &mut sidebar_focused,
            );
            t += 0.1;
            let _ = run(
                idle(t),
                &mut servers,
                &mut filter,
                &mut selected_coll,
                &mut sidebar_focused,
            );
            t += 0.1;
        }
        assert_eq!(
            selected_coll.as_ref().map(|(_, _, n)| n.as_str()),
            Some("coll_39")
        );

        let baseline = run(
            idle(t),
            &mut servers,
            &mut filter,
            &mut selected_coll,
            &mut sidebar_focused,
        );
        assert!(
            baseline.iter().any(|(name, _)| name == "coll_39"),
            "expected coll_39 scrolled into view, got: {baseline:?}"
        );

        for _ in 0..5 {
            t += 0.1;
            let after_key = run(
                key_input(Key::ArrowDown, t, screen_h),
                &mut servers,
                &mut filter,
                &mut selected_coll,
                &mut sidebar_focused,
            );
            t += 0.1;
            let after_idle = run(
                idle(t),
                &mut servers,
                &mut filter,
                &mut selected_coll,
                &mut sidebar_focused,
            );
            assert_eq!(after_key, baseline, "sidebar jumped on ArrowDown at bottom");
            assert_eq!(after_idle, baseline, "sidebar bounced on idle frame at bottom");
        }
    }

    #[test]
    fn sidebar_filter_focus_supports_arrows_and_enter_and_external_editor_focus_does_not_conflict()
    {
        let ctx = egui::Context::default();
        let mut servers = vec![make_test_server()];
        let mut filter = String::new();
        let mut external_text = String::from("db.orders.find({})");
        let mut sidebar_focused = false;
        let mut selected_coll: Option<(String, String, String)> = None;
        let ext_editor_id = Id::new("test_external_query_editor");

        let run_frame = |raw: RawInput,
                         servers: &mut [ConnectedServer],
                         filter: &mut String,
                         external_text: &mut String,
                         selected_coll: &mut Option<(String, String, String)>,
                         sidebar_focused: &mut bool|
         -> (SidebarAction, egui::FullOutput) {
            let mut act = SidebarAction::None;
            let out = ctx.run(raw, |ctx| {
                let sel_ref = selected_coll
                    .as_ref()
                    .map(|(c, d, n)| (c.as_str(), d.as_str(), n.as_str()));
                act = render_sidebar(
                    ctx,
                    ThemeMode::Dark,
                    Language::Zh,
                    servers,
                    Some("conn-1"),
                    &[],
                    filter,
                    sel_ref,
                    None,
                    sidebar_focused,
                    true,
                );
                if let SidebarAction::SelectCollection {
                    ref connection_id,
                    ref database,
                    ref collection,
                } = act
                {
                    *selected_coll =
                        Some((connection_id.clone(), database.clone(), collection.clone()));
                }
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add(egui::TextEdit::multiline(external_text).id(ext_editor_id));
                });
            });
            (act, out)
        };

        let init_raw = RawInput {
            time: Some(0.0),
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        let (_, init_out) = run_frame(
            init_raw,
            &mut servers,
            &mut filter,
            &mut external_text,
            &mut selected_coll,
            &mut sidebar_focused,
        );
        let orders_pos = find_text_pos(&init_out, "orders");

        let _ = run_frame(
            click_events(pos2(80.0, 20.0), PointerButton::Primary, 1.0),
            &mut servers,
            &mut filter,
            &mut external_text,
            &mut selected_coll,
            &mut sidebar_focused,
        );
        assert!(sidebar_focused);

        let mut type_raw = RawInput {
            time: Some(1.2),
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        type_raw.events.push(Event::Text("us".to_string()));
        let _ = run_frame(
            type_raw,
            &mut servers,
            &mut filter,
            &mut external_text,
            &mut selected_coll,
            &mut sidebar_focused,
        );
        assert_eq!(filter, "us");

        let _ = run_frame(
            key_input(Key::ArrowDown, 1.4, 600.0),
            &mut servers,
            &mut filter,
            &mut external_text,
            &mut selected_coll,
            &mut sidebar_focused,
        );
        assert_eq!(
            selected_coll.as_ref().map(|(_, _, n)| n.as_str()),
            Some("users")
        );

        let (enter_act, _) = run_frame(
            key_input(Key::Enter, 1.6, 600.0),
            &mut servers,
            &mut filter,
            &mut external_text,
            &mut selected_coll,
            &mut sidebar_focused,
        );
        assert!(matches!(
            enter_act,
            SidebarAction::OpenCollection { ref collection, .. } if collection == "users"
        ));

        filter.clear();
        ctx.memory_mut(|m| m.request_focus(ext_editor_id));
        let (ext_enter, _) = run_frame(
            key_input(Key::Enter, 2.0, 600.0),
            &mut servers,
            &mut filter,
            &mut external_text,
            &mut selected_coll,
            &mut sidebar_focused,
        );
        assert!(!sidebar_focused);
        assert!(matches!(ext_enter, SidebarAction::None));

        let _ = run_frame(
            click_events(orders_pos, PointerButton::Primary, 3.0),
            &mut servers,
            &mut filter,
            &mut external_text,
            &mut selected_coll,
            &mut sidebar_focused,
        );
        assert!(sidebar_focused);
        assert!(!ctx.memory(|m| m.has_focus(ext_editor_id)));
        assert_eq!(
            selected_coll.as_ref().map(|(_, _, n)| n.as_str()),
            Some("orders")
        );

        let _ = run_frame(
            key_input(Key::ArrowDown, 3.2, 600.0),
            &mut servers,
            &mut filter,
            &mut external_text,
            &mut selected_coll,
            &mut sidebar_focused,
        );
        assert_eq!(
            selected_coll.as_ref().map(|(_, _, n)| n.as_str()),
            Some("users")
        );
    }
}

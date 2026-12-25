use std::collections::{HashMap, HashSet};

use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Window,
};
use uuid::Uuid;

use crate::config::{ConnectionMode, ConnectionProfile, ThemeMode};
use crate::i18n::Language;
use crate::ui::icons::{paint_icon_opt, small_icon_button, IconKind};
use crate::ui::theme::{
    accent_color, alert_frame, border_color, compact_button, error_color, hover_overlay,
    modal_title, muted_text_color, primary_button, render_modal_backdrop, robo_green,
    row_selected_bg, secondary_button, segmented_control, selected_text_color, sidebar_bg,
    success_color, text_color,
};

#[derive(Debug, Clone)]
pub enum TestStatus {
    Idle,
    Testing,
    Ok(u128),
    Err(String),
}

pub struct ConnectionDialogState {
    pub open: bool,
    pub selected_id: Option<String>,
    pub draft: ConnectionProfile,
    pub is_new_draft: bool,
    pub password_input: String,
    pub show_password: bool,
    pub test_status: TestStatus,
    pub active_test_req: u64,
    pub connect_error: Option<String>,
    pub prompt_for_profile_id: Option<String>,
    pub prompt_password: String,
    pub prompt_remember: bool,
}

impl Default for ConnectionDialogState {
    fn default() -> Self {
        Self {
            open: false,
            selected_id: None,
            draft: ConnectionProfile::default(),
            is_new_draft: true,
            password_input: String::new(),
            show_password: false,
            test_status: TestStatus::Idle,
            active_test_req: 0,
            connect_error: None,
            prompt_for_profile_id: None,
            prompt_password: String::new(),
            prompt_remember: false,
        }
    }
}

impl ConnectionDialogState {
    pub fn open_with(
        &mut self,
        connections: &[ConnectionProfile],
        session_passwords: &HashMap<String, String>,
        lang: Language,
    ) {
        self.open = true;
        self.test_status = TestStatus::Idle;
        self.active_test_req = self.active_test_req.wrapping_add(1);
        self.connect_error = None;
        self.prompt_for_profile_id = None;

        if let Some(sel) = self
            .selected_id
            .as_deref()
            .and_then(|id| connections.iter().find(|c| c.id == id))
        {
            self.load_profile_into_draft(sel, session_passwords.get(&sel.id).map(|s| s.as_str()));
        } else if let Some(first) = connections.first() {
            self.load_profile_into_draft(
                first,
                session_passwords.get(&first.id).map(|s| s.as_str()),
            );
        } else {
            self.begin_new_draft(lang);
        }
    }

    pub fn load_profile_into_draft(
        &mut self,
        profile: &ConnectionProfile,
        session_pw: Option<&str>,
    ) {
        self.selected_id = Some(profile.id.clone());
        self.draft = profile.clone();
        self.is_new_draft = false;
        if profile.mode == ConnectionMode::Uri && profile.uri_has_password() {
            self.password_input.clear();
        } else {
            self.password_input = profile
                .password
                .clone()
                .or_else(|| session_pw.map(|s| s.to_string()))
                .unwrap_or_default();
        }
        self.show_password = false;
        self.test_status = TestStatus::Idle;
        self.active_test_req = self.active_test_req.wrapping_add(1);
        self.connect_error = None;
    }

    pub fn begin_new_draft(&mut self, lang: Language) {
        let p = ConnectionProfile {
            name: lang.t("本地 MongoDB", "Local MongoDB").to_string(),
            ..Default::default()
        };
        self.selected_id = None;
        self.draft = p;
        self.is_new_draft = true;
        self.password_input.clear();
        self.show_password = false;
        self.test_status = TestStatus::Idle;
        self.active_test_req = self.active_test_req.wrapping_add(1);
        self.connect_error = None;
    }

    pub fn begin_clone_draft(
        &mut self,
        profile: &ConnectionProfile,
        session_pw: Option<&str>,
        lang: Language,
    ) {
        let mut cloned = profile.clone();
        cloned.id = Uuid::new_v4().to_string();
        cloned.name = format!("{} {}", profile.name, lang.t("(副本)", "(Copy)"));
        cloned.last_used_at = None;
        self.selected_id = None;
        self.draft = cloned;
        self.is_new_draft = true;
        if profile.mode == ConnectionMode::Uri && profile.uri_has_password() {
            self.password_input.clear();
        } else {
            self.password_input = profile
                .password
                .clone()
                .or_else(|| session_pw.map(|s| s.to_string()))
                .unwrap_or_default();
        }
        self.show_password = false;
        self.test_status = TestStatus::Idle;
        self.active_test_req = self.active_test_req.wrapping_add(1);
        self.connect_error = None;
    }

    fn build_effective_draft(&self) -> (ConnectionProfile, Option<String>) {
        let mut profile = self.draft.clone();
        profile.uri = crate::uri_util::clean_uri_input(&profile.uri);
        if profile.name.trim().is_empty() {
            profile.name = profile.display_endpoint();
        }
        let runtime_pw = match profile.mode {
            ConnectionMode::HostPort => {
                if self.password_input.is_empty() {
                    None
                } else {
                    Some(self.password_input.clone())
                }
            }
            ConnectionMode::Uri => {
                if profile.uri_has_password() {
                    profile.extract_uri_password()
                } else if !self.password_input.is_empty() {
                    Some(self.password_input.clone())
                } else {
                    None
                }
            }
        };

        if profile.remember_password {
            if profile.mode == ConnectionMode::HostPort {
                profile.password = runtime_pw.clone();
            } else if profile.uri_has_password() {
                profile.password = None;
            } else {
                profile.password = runtime_pw.clone();
            }
        } else {
            profile.password = None;
            profile.uri = crate::config::store::strip_password_from_uri(&profile.uri);
        }
        (profile, runtime_pw)
    }
}

pub enum ConnectionDialogAction {
    None,
    SaveProfile {
        profile: ConnectionProfile,
        runtime_password: Option<String>,
        and_connect: bool,
    },
    DeleteRequested(String),
    TestConnection {
        profile: ConnectionProfile,
        runtime_password: Option<String>,
    },
    ConnectSelected(String),
    SubmitPromptPassword {
        profile_id: String,
        password: String,
        remember: bool,
    },
    CancelPromptPassword,
}

#[allow(clippy::too_many_arguments)]
pub fn render_connection_dialog(
    ctx: &egui::Context,
    state: &mut ConnectionDialogState,
    connections: &[ConnectionProfile],
    connected_ids: &HashSet<String>,
    session_passwords: &HashMap<String, String>,
    is_connecting: bool,
    backgrounded: bool,
    theme: ThemeMode,
    lang: Language,
) -> ConnectionDialogAction {
    let mut action = ConnectionDialogAction::None;
    let screen = ctx.screen_rect();

    if !backgrounded && (state.open || state.prompt_for_profile_id.is_some()) {
        render_modal_backdrop(ctx, "conn_dialog_backdrop", theme);
    }

    if let Some(target_id) = state.prompt_for_profile_id.clone() {
        let conn_name = connections
            .iter()
            .find(|c| c.id == target_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "MongoDB".to_string());
        let min_w = 340.0_f32;
        let min_h = 150.0_f32;
        let default_w = (screen.width() - 96.0).clamp(360.0, 420.0);
        let default_h = 168.0_f32;
        let default_pos = pos2(
            (screen.center().x - default_w * 0.5).max(screen.min.x + 12.0),
            (screen.center().y - default_h * 0.5).max(screen.min.y + 12.0),
        );

        Window::new(modal_title(lang.t("输入连接密码", "Enter Password")))
            .id(egui::Id::new("rumo_password_prompt_modal"))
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
                let prompt_text = match lang {
                    Language::Zh => format!("连接「{conn_name}」未保存密码，请输入本次连接密码："),
                    Language::En => {
                        format!("Connection \"{conn_name}\" has no saved password. Enter password:")
                    }
                };
                ui.add(egui::Label::new(prompt_text).wrap());
                ui.add_space(8.0);
                let resp = ui.add(
                    TextEdit::singleline(&mut state.prompt_password)
                        .password(true)
                        .hint_text(lang.t("密码", "Password"))
                        .desired_width(f32::INFINITY),
                );
                resp.request_focus();
                ui.add_space(6.0);
                ui.checkbox(
                    &mut state.prompt_remember,
                    lang.t(
                        "记住密码（保存到本地配置文件）",
                        "Remember password (save to local config)",
                    ),
                );
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let extra = (ui.available_height() - 24.0).max(10.0);
                    ui.add_space(extra);
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 24.0),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui
                                .add(primary_button(lang.t("连接", "Connect"), theme))
                                .clicked()
                                || enter
                            {
                                action = ConnectionDialogAction::SubmitPromptPassword {
                                    profile_id: target_id.clone(),
                                    password: state.prompt_password.clone(),
                                    remember: state.prompt_remember,
                                };
                                state.prompt_for_profile_id = None;
                                state.prompt_password.clear();
                            }
                            if ui
                                .add(secondary_button(
                                    lang.t("取消 (Esc)", "Cancel (Esc)"),
                                    theme,
                                ))
                                .clicked()
                            {
                                action = ConnectionDialogAction::CancelPromptPassword;
                                state.prompt_for_profile_id = None;
                                state.prompt_password.clear();
                            }
                        },
                    );
                });
            });
        return action;
    }

    if !state.open {
        return action;
    }

    let mut titlebar_open = true;
    let min_w = 580.0_f32;
    let min_h = 400.0_f32;
    let default_w = (screen.width() - 96.0).clamp(660.0, 820.0);
    let default_h = (screen.height() - 104.0).clamp(450.0, 540.0);
    let default_pos = pos2(
        (screen.center().x - default_w * 0.5).max(screen.min.x + 12.0),
        (screen.center().y - default_h * 0.5).max(screen.min.y + 12.0),
    );

    Window::new(modal_title(lang.t("连接管理", "Connections")))
        .id(egui::Id::new("rumo_conn_manager_modal"))
        .open(&mut titlebar_open)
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
            action = render_two_pane_body(
                ui,
                state,
                connections,
                connected_ids,
                session_passwords,
                is_connecting,
                theme,
                lang,
            );
        });

    if !backgrounded && !titlebar_open {
        state.open = false;
    }
    action
}

#[allow(clippy::too_many_arguments)]
fn render_two_pane_body(
    ui: &mut Ui,
    state: &mut ConnectionDialogState,
    connections: &[ConnectionProfile],
    connected_ids: &HashSet<String>,
    session_passwords: &HashMap<String, String>,
    is_connecting: bool,
    theme: ThemeMode,
    lang: Language,
) -> ConnectionDialogAction {
    let mut action = ConnectionDialogAction::None;

    let avail = ui.available_size();
    let total_w = avail.x.max(540.0);
    let total_h = avail.y.max(360.0);
    let left_w = (total_w * 0.28).clamp(176.0, 260.0);
    let gap_w = 16.0_f32;
    let right_w = (total_w - left_w - gap_w).max(340.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;

        ui.allocate_ui_with_layout(
            vec2(left_w, total_h),
            Layout::top_down(Align::Min),
            |ui| {
                Frame::new()
                    .fill(sidebar_bg(theme))
                    .stroke(Stroke::new(1.0_f32, border_color(theme)))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::same(0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let inner_w = left_w - 2.0;
                        let inner_h = (total_h - 2.0).max(260.0);
                        let header_h = 28.0_f32;
                        let footer_h = 28.0_f32;
                        let list_h = (inner_h - header_h - footer_h).max(120.0);

                        ui.allocate_ui_with_layout(
                            vec2(inner_w, header_h),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add_space(12.0);
                                ui.label(
                                    RichText::new(lang.t("收藏", "Favorites").to_uppercase())
                                        .size(10.5)
                                        .strong()
                                        .color(muted_text_color(theme)),
                                );
                            },
                        );

                        ScrollArea::vertical()
                            .id_salt("conn_two_pane_left_scroll")
                            .max_height(list_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(inner_w);
                                ui.spacing_mut().item_spacing.y = 1.0;

                                if connections.is_empty() {
                                    ui.add_space(28.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new(lang.t("暂无收藏连接", "No favorites"))
                                                .small()
                                                .color(muted_text_color(theme)),
                                        );
                                    });
                                }

                                for profile in connections {
                                    let selected = !state.is_new_draft
                                        && state.selected_id.as_deref()
                                            == Some(profile.id.as_str());
                                    let is_online = connected_ids.contains(&profile.id);
                                    let resp =
                                        favorite_row(ui, inner_w, profile, selected, is_online, theme);
                                    if resp.clicked() {
                                        let cached =
                                            session_passwords.get(&profile.id).map(|s| s.as_str());
                                        state.load_profile_into_draft(profile, cached);
                                    }
                                    if resp.double_clicked() {
                                        let cached =
                                            session_passwords.get(&profile.id).map(|s| s.as_str());
                                        state.load_profile_into_draft(profile, cached);
                                        action = ConnectionDialogAction::ConnectSelected(
                                            profile.id.clone(),
                                        );
                                    }
                                }
                            });

                        let sep = ui.available_rect_before_wrap();
                        ui.painter().line_segment(
                            [pos2(sep.min.x, sep.min.y), pos2(sep.max.x, sep.min.y)],
                            Stroke::new(1.0_f32, border_color(theme)),
                        );
                        ui.allocate_ui_with_layout(
                            vec2(inner_w, footer_h - 1.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add_space(6.0);
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if small_icon_button(ui, IconKind::Plus, true, theme)
                                    .on_hover_text(lang.t("新建连接", "New Connection"))
                                    .clicked()
                                {
                                    state.begin_new_draft(lang);
                                }
                                let selected_existing = if state.is_new_draft {
                                    None
                                } else {
                                    state
                                        .selected_id
                                        .as_deref()
                                        .and_then(|id| connections.iter().find(|c| c.id == id))
                                };
                                if small_icon_button(
                                    ui,
                                    IconKind::Minus,
                                    selected_existing.is_some(),
                                    theme,
                                )
                                .on_hover_text(lang.t("删除选中连接", "Remove Selected"))
                                .clicked()
                                {
                                    if let Some(p) = selected_existing {
                                        action =
                                            ConnectionDialogAction::DeleteRequested(p.id.clone());
                                    }
                                }
                                if small_icon_button(
                                    ui,
                                    IconKind::Copy,
                                    selected_existing.is_some(),
                                    theme,
                                )
                                .on_hover_text(lang.t("复制连接", "Duplicate Connection"))
                                .clicked()
                                {
                                    if let Some(p) = selected_existing {
                                        let cached =
                                            session_passwords.get(&p.id).map(|s| s.as_str());
                                        state.begin_clone_draft(p, cached, lang);
                                    }
                                }
                            },
                        );
                    });
            },
        );

        ui.add_space(gap_w);

        ui.allocate_ui_with_layout(
            vec2(right_w, total_h),
            Layout::top_down(Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;

                ui.allocate_ui_with_layout(
                    vec2(right_w, 28.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let heading = if state.is_new_draft {
                            lang.t("新建连接", "New Connection")
                        } else {
                            state.draft.name.as_str()
                        };
                        ui.add(
                            egui::Label::new(RichText::new(heading).strong().size(15.0)).truncate(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let cur_idx = match state.draft.mode {
                                ConnectionMode::HostPort => 0,
                                ConnectionMode::Uri => 1,
                            };
                            let items = [lang.t("标准", "Standard"), "URI"];
                            if let Some(next_idx) =
                                segmented_control(ui, "conn_mode_seg", &items, cur_idx, theme)
                            {
                                state.draft.mode = if next_idx == 0 {
                                    ConnectionMode::HostPort
                                } else {
                                    ConnectionMode::Uri
                                };
                            }
                        });
                    },
                );

                ui.add_space(10.0);

                const HEADER_H: f32 = 28.0;
                const FEEDBACK_SLOT_H: f32 = 64.0;
                const FOOTER_H: f32 = 24.0;
                const FIXED_CHROME_H: f32 =
                    HEADER_H + 10.0 + 8.0 + FEEDBACK_SLOT_H + 10.0 + 10.0 + FOOTER_H;
                let form_h = (total_h - FIXED_CHROME_H).max(120.0);
                let label_w = 74.0_f32;
                let field_w = (right_w - label_w - 22.0).max(200.0);

                ScrollArea::vertical()
                    .id_salt("conn_two_pane_form_scroll")
                    .min_scrolled_height(0.0)
                    .max_height(form_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(right_w);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        render_form_rows(ui, state, label_w, field_w, theme, lang);
                    });

                ui.add_space(8.0);
                ui.allocate_ui_with_layout(
                    vec2(right_w, FEEDBACK_SLOT_H),
                    Layout::bottom_up(Align::Min),
                    |ui| {
                        ui.set_width(right_w);
                        render_feedback_banners(
                            ui,
                            state,
                            is_connecting,
                            FEEDBACK_SLOT_H,
                            theme,
                            lang,
                        );
                    },
                );

                ui.add_space(10.0);
                let sep = ui.available_rect_before_wrap();
                ui.painter().line_segment(
                    [pos2(sep.min.x, sep.min.y), pos2(sep.max.x, sep.min.y)],
                    Stroke::new(1.0_f32, border_color(theme)),
                );
                ui.add_space(10.0);

                ui.allocate_ui_with_layout(
                    vec2(right_w, FOOTER_H),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let is_testing = matches!(state.test_status, TestStatus::Testing);
                        if ui
                            .add_enabled(
                                !is_connecting && !is_testing,
                                secondary_button(lang.t("测试连接", "Test"), theme),
                            )
                            .clicked()
                        {
                            let (profile, runtime_pw) = state.build_effective_draft();
                            state.test_status = TestStatus::Testing;
                            state.connect_error = None;
                            action = ConnectionDialogAction::TestConnection {
                                profile,
                                runtime_password: runtime_pw,
                            };
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui
                                .add_enabled(
                                    !is_connecting,
                                    primary_button(lang.t("连接", "Connect"), theme),
                                )
                                .clicked()
                            {
                                let (profile, runtime_pw) = state.build_effective_draft();
                                state.draft = profile.clone();
                                state.selected_id = Some(profile.id.clone());
                                state.is_new_draft = false;
                                state.connect_error = None;
                                action = ConnectionDialogAction::SaveProfile {
                                    profile,
                                    runtime_password: runtime_pw,
                                    and_connect: true,
                                };
                            }
                            if ui
                                .add(secondary_button(lang.t("保存", "Save"), theme))
                                .clicked()
                            {
                                let (profile, runtime_pw) = state.build_effective_draft();
                                state.draft = profile.clone();
                                state.selected_id = Some(profile.id.clone());
                                state.is_new_draft = false;
                                state.connect_error = None;
                                action = ConnectionDialogAction::SaveProfile {
                                    profile,
                                    runtime_password: runtime_pw,
                                    and_connect: false,
                                };
                            }
                            if ui
                                .add(secondary_button(lang.t("关闭 (Esc)", "Close (Esc)"), theme))
                                .clicked()
                            {
                                state.open = false;
                            }
                        });
                    },
                );
            },
        );
    });

    action
}

fn form_row(ui: &mut Ui, label_w: f32, label: &str, content: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.allocate_ui_with_layout(
            vec2(label_w, 26.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.label(label);
            },
        );
        content(ui);
    });
    ui.add_space(8.0);
}

fn render_form_rows(
    ui: &mut Ui,
    state: &mut ConnectionDialogState,
    label_w: f32,
    field_w: f32,
    theme: ThemeMode,
    lang: Language,
) {
    let profile = &mut state.draft;

    form_row(ui, label_w, lang.t("名称", "Name"), |ui| {
        ui.add(
            TextEdit::singleline(&mut profile.name)
                .hint_text(lang.t("例如：本地开发库", "e.g. Local Dev"))
                .desired_width(field_w),
        );
    });

    match profile.mode {
        ConnectionMode::HostPort => {
            form_row(ui, label_w, lang.t("主机", "Host"), |ui| {
                ui.allocate_ui_with_layout(
                    vec2(field_w, 26.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.add(egui::DragValue::new(&mut profile.port).range(1..=65535));
                        ui.label(
                            RichText::new(lang.t("端口", "Port"))
                                .small()
                                .color(muted_text_color(theme)),
                        );
                        ui.add(
                            TextEdit::singleline(&mut profile.host).desired_width(f32::INFINITY),
                        );
                    },
                );
            });

            form_row(ui, label_w, lang.t("用户名", "Username"), |ui| {
                ui.add(
                    TextEdit::singleline(&mut profile.username)
                        .hint_text(lang.t("可选", "Optional"))
                        .desired_width(field_w),
                );
            });

            form_row(ui, label_w, lang.t("密码", "Password"), |ui| {
                ui.allocate_ui_with_layout(
                    vec2(field_w, 26.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.checkbox(&mut state.show_password, lang.t("显示", "Show"));
                        ui.add(
                            TextEdit::singleline(&mut state.password_input)
                                .password(!state.show_password)
                                .hint_text(lang.t("可选", "Optional"))
                                .desired_width(f32::INFINITY),
                        );
                    },
                );
            });

            form_row(ui, label_w, lang.t("认证库", "Auth DB"), |ui| {
                let default_db_label = lang.t("默认库", "Default DB");
                let label_reserve = match lang {
                    Language::Zh => 44.0,
                    Language::En => 72.0,
                };
                let each_w = ((field_w - label_reserve - 28.0) * 0.5).max(70.0);
                ui.allocate_ui_with_layout(
                    vec2(field_w, 26.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.add(
                            TextEdit::singleline(&mut profile.auth_source)
                                .hint_text("admin")
                                .desired_width(each_w),
                        );
                        ui.label(
                            RichText::new(default_db_label)
                                .small()
                                .color(muted_text_color(theme)),
                        );
                        ui.add(
                            TextEdit::singleline(&mut profile.default_database)
                                .hint_text(lang.t("可选", "Optional"))
                                .desired_width(f32::INFINITY),
                        );
                    },
                );
            });

            form_row(ui, label_w, lang.t("选项", "Options"), |ui| {
                ui.checkbox(&mut profile.tls, "TLS");
                ui.checkbox(&mut profile.direct_connection, lang.t("直连", "Direct"))
                    .on_hover_text("directConnection=true");
                ui.add_space(6.0);
                ui.label(
                    RichText::new(lang.t("超时(秒)", "Timeout"))
                        .small()
                        .color(muted_text_color(theme)),
                );
                ui.add(egui::DragValue::new(&mut profile.connect_timeout_secs).range(2..=120));
            });
        }
        ConnectionMode::Uri => {
            form_row(ui, label_w, "URI", |ui| {
                ui.vertical(|ui| {
                    ui.set_max_width(field_w);
                    ui.add(
                        TextEdit::singleline(&mut profile.uri)
                            .hint_text("mongodb://user:pass@127.0.0.1:27017/db?authSource=admin")
                            .desired_width(field_w),
                    );
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(lang.t(
                                "支持 MongoDB 4.2+、mongodb:// 与 mongodb+srv://，含特殊字符密码自动编码。",
                                "Supports MongoDB 4.2+, mongodb:// & mongodb+srv://. Special chars auto-encoded.",
                            ))
                            .small()
                            .color(muted_text_color(theme)),
                        )
                        .wrap(),
                    );
                });
            });

            form_row(ui, label_w, lang.t("附加密码", "Password"), |ui| {
                ui.allocate_ui_with_layout(
                    vec2(field_w, 26.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.checkbox(&mut state.show_password, lang.t("显示", "Show"));
                        ui.add(
                            TextEdit::singleline(&mut state.password_input)
                                .password(!state.show_password)
                                .hint_text(lang.t(
                                    "仅在 URI 未含密码时注入",
                                    "Injected only if URI omits password",
                                ))
                                .desired_width(f32::INFINITY),
                        );
                    },
                );
            });

            form_row(ui, label_w, lang.t("超时(秒)", "Timeout"), |ui| {
                ui.add(egui::DragValue::new(&mut profile.connect_timeout_secs).range(2..=120));
                ui.label(
                    RichText::new(lang.t(
                        "若 URI 含超时参数则优先使用 URI",
                        "URI timeout params take precedence",
                    ))
                    .small()
                    .color(muted_text_color(theme)),
                );
            });
        }
    }

    form_row(ui, label_w, "", |ui| {
        ui.checkbox(
            &mut profile.remember_password,
            lang.t(
                "记住密码（保存到本地配置，0600 权限）",
                "Remember password (local config, 0600 perms)",
            ),
        );
    });
}

fn favorite_row(
    ui: &mut Ui,
    row_w: f32,
    profile: &ConnectionProfile,
    selected: bool,
    is_online: bool,
    theme: ThemeMode,
) -> egui::Response {
    let h = 38.0_f32;
    let (rect, resp) = ui.allocate_exact_size(vec2(row_w, h), Sense::click());

    if ui.is_rect_visible(rect) {
        let pill = Rect::from_min_max(
            pos2(rect.min.x + 6.0, rect.min.y + 1.0),
            pos2(rect.max.x - 6.0, rect.max.y - 1.0),
        );
        let p = ui.painter();
        if selected {
            p.rect_filled(pill, CornerRadius::same(6), row_selected_bg(theme));
        } else if resp.hovered() {
            p.rect_filled(pill, CornerRadius::same(6), hover_overlay(theme));
        }

        let fg = if selected {
            selected_text_color(theme)
        } else {
            text_color(theme)
        };
        let sub_fg = if selected {
            Color32::from_white_alpha(200)
        } else {
            muted_text_color(theme)
        };
        let tint = selected.then_some(fg);

        let icon_r =
            Rect::from_center_size(pos2(pill.min.x + 14.0, pill.center().y), vec2(15.0, 15.0));
        paint_icon_opt(p, icon_r, IconKind::Server, theme, tint);

        let right_pad = if is_online { 18.0 } else { 8.0 };
        let text_x = pill.min.x + 28.0;
        let clip = Rect::from_min_max(
            pos2(text_x, pill.min.y),
            pos2((pill.max.x - right_pad).max(text_x + 20.0), pill.max.y),
        );
        p.with_clip_rect(clip).text(
            pos2(text_x, pill.min.y + 11.5),
            Align2::LEFT_CENTER,
            &profile.name,
            FontId::proportional(12.6),
            fg,
        );
        p.with_clip_rect(clip).text(
            pos2(text_x, pill.min.y + 25.5),
            Align2::LEFT_CENTER,
            profile.display_endpoint(),
            FontId::monospace(10.5),
            sub_fg,
        );

        if is_online {
            let dot_color = if selected {
                Color32::WHITE
            } else {
                robo_green(theme)
            };
            p.circle_filled(
                pos2(pill.max.x - 10.0, pill.center().y),
                3.2_f32,
                dot_color,
            );
        }
    }

    resp
}

fn render_error_box(
    ui: &mut Ui,
    heading: &str,
    err: &str,
    max_total_h: f32,
    theme: ThemeMode,
    lang: Language,
) {
    let scroll_max_h = (max_total_h - 32.0).max(22.0);
    alert_frame(error_color(theme), theme)
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 20.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(
                        RichText::new(heading)
                            .small()
                            .strong()
                            .color(error_color(theme)),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(compact_button(lang.t("复制错误", "Copy Error"), theme))
                            .clicked()
                        {
                            ui.ctx().copy_text(err.to_string());
                        }
                    });
                },
            );
            ui.add_space(2.0);
            ScrollArea::vertical()
                .id_salt("conn_error_detail_scroll")
                .min_scrolled_height(0.0)
                .max_height(scroll_max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(err).size(11.0).color(error_color(theme)),
                        )
                        .wrap(),
                    )
                    .on_hover_text(err);
                });
        });
}

fn render_feedback_banners(
    ui: &mut Ui,
    state: &ConnectionDialogState,
    is_connecting: bool,
    max_total_h: f32,
    theme: ThemeMode,
    lang: Language,
) {
    if is_connecting {
        alert_frame(accent_color(theme), theme).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(
                    RichText::new(lang.t("正在连接 MongoDB…", "Connecting to MongoDB…")).small(),
                );
            });
        });
        return;
    }

    if let Some(err) = &state.connect_error {
        render_error_box(
            ui,
            lang.t("连接失败", "Connection Failed"),
            err,
            max_total_h,
            theme,
            lang,
        );
        return;
    }

    match &state.test_status {
        TestStatus::Idle => {}
        TestStatus::Testing => {
            alert_frame(accent_color(theme), theme).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(
                        RichText::new(lang.t("正在测试连接…", "Testing connection…")).small(),
                    );
                });
            });
        }
        TestStatus::Ok(ms) => {
            alert_frame(success_color(theme), theme).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let msg = match lang {
                    Language::Zh => format!("连接成功（延迟 {ms} ms）"),
                    Language::En => format!("Connected successfully ({ms} ms)"),
                };
                ui.label(RichText::new(msg).small().color(success_color(theme)));
            });
        }
        TestStatus::Err(err) => {
            render_error_box(
                ui,
                lang.t("测试失败", "Test Failed"),
                err,
                max_total_h,
                theme,
                lang,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_dialog_footer_buttons_never_jump_across_test_states() {
        let ctx = egui::Context::default();
        let mut state = ConnectionDialogState {
            open: true,
            ..Default::default()
        };
        let conns = vec![ConnectionProfile::default()];
        let connected = HashSet::new();
        let pws = HashMap::new();

        let measure_test_btn_y = |ctx: &egui::Context,
                                  state: &mut ConnectionDialogState,
                                  is_connecting: bool|
         -> f32 {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 640.0))),
                ..Default::default()
            };
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.allocate_ui_with_layout(
                        vec2(760.0, 480.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            render_two_pane_body(
                                ui,
                                state,
                                &conns,
                                &connected,
                                &pws,
                                is_connecting,
                                ThemeMode::Light,
                                Language::Zh,
                            );
                        },
                    );
                });
            });
            out.shapes
                .iter()
                .find_map(|clipped| {
                    if let egui::Shape::Text(ts) = &clipped.shape {
                        if ts.galley.text() == "测试连接" {
                            return Some(ts.pos.y);
                        }
                    }
                    None
                })
                .expect("test connection button text must render")
        };

        state.test_status = TestStatus::Idle;
        state.connect_error = None;
        let y_idle = measure_test_btn_y(&ctx, &mut state, false);

        state.test_status = TestStatus::Testing;
        let y_testing = measure_test_btn_y(&ctx, &mut state, false);

        state.test_status = TestStatus::Ok(12);
        let y_ok = measure_test_btn_y(&ctx, &mut state, false);

        state.test_status = TestStatus::Err("连接超时".into());
        let y_err_short = measure_test_btn_y(&ctx, &mut state, false);

        state.test_status = TestStatus::Err(
            "连接或认证失败 (127.0.0.1:27017): Server selection timeout, no available servers found. "
                .repeat(6),
        );
        let y_err_long = measure_test_btn_y(&ctx, &mut state, false);

        let y_connecting = measure_test_btn_y(&ctx, &mut state, true);

        for (label, y) in [
            ("testing", y_testing),
            ("ok", y_ok),
            ("err_short", y_err_short),
            ("err_long", y_err_long),
            ("connecting", y_connecting),
        ] {
            assert!(
                (y_idle - y).abs() < 0.5,
                "test connection button jumped in state `{label}`: idle={y_idle}, {label}={y}"
            );
        }
    }
}

use egui::{pos2, vec2, Align, Key, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit, Window};

use crate::config::ThemeMode;
use crate::i18n::Language;
use crate::mongo::{validate_collection_name, validate_database_name, validate_namespace};
use crate::ui::theme::{
    accent_color, alert_frame, border_color, error_color, modal_title, muted_text_color,
    primary_button, render_modal_backdrop, secondary_button,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CreateDialogMode {
    #[default]
    Database,
    Collection,
}

#[derive(Default)]
pub struct CreateDialogState {
    pub open: bool,
    pub mode: CreateDialogMode,
    pub connection_id: String,
    pub connection_name: String,
    pub database_name: String,
    pub collection_name: String,
    pub existing_databases: Vec<String>,
    pub existing_collections: Vec<String>,
    pub is_submitting: bool,
    pub active_req_id: u64,
    pub error: Option<String>,
    pub focus_requested: bool,
}

impl CreateDialogState {
    pub fn open_create_database(
        &mut self,
        connection_id: String,
        connection_name: String,
        existing_databases: Vec<String>,
    ) {
        self.open = true;
        self.mode = CreateDialogMode::Database;
        self.connection_id = connection_id;
        self.connection_name = connection_name;
        self.database_name.clear();
        self.collection_name.clear();
        self.existing_databases = existing_databases;
        self.existing_collections.clear();
        self.is_submitting = false;
        self.active_req_id = 0;
        self.error = None;
        self.focus_requested = true;
    }

    pub fn open_create_collection(
        &mut self,
        connection_id: String,
        connection_name: String,
        database_name: String,
        existing_collections: Vec<String>,
    ) {
        self.open = true;
        self.mode = CreateDialogMode::Collection;
        self.connection_id = connection_id;
        self.connection_name = connection_name;
        self.database_name = database_name;
        self.collection_name.clear();
        self.existing_databases.clear();
        self.existing_collections = existing_collections;
        self.is_submitting = false;
        self.active_req_id = 0;
        self.error = None;
        self.focus_requested = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.is_submitting = false;
        self.active_req_id = 0;
        self.error = None;
        self.focus_requested = false;
    }

    pub fn validate(&self, lang: Language) -> Result<(String, String), String> {
        let db = self.database_name.trim().to_string();
        let coll = self.collection_name.trim().to_string();
        match self.mode {
            CreateDialogMode::Database => {
                validate_database_name(&db).map_err(|e| e.message(lang))?;
                validate_collection_name(&coll).map_err(|e| e.message(lang))?;
                validate_namespace(&db, &coll).map_err(|e| e.message(lang))?;
            }
            CreateDialogMode::Collection => {
                validate_collection_name(&coll).map_err(|e| e.message(lang))?;
                validate_namespace(&db, &coll).map_err(|e| e.message(lang))?;
                if self.existing_collections.iter().any(|c| c == &coll) {
                    return Err(match lang {
                        Language::Zh => format!("集合 `{coll}` 已存在"),
                        Language::En => format!("Collection `{coll}` already exists"),
                    });
                }
            }
        }
        Ok((db, coll))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateDialogAction {
    None,
    Submit {
        connection_id: String,
        database: String,
        collection: String,
        created_database: bool,
    },
    Cancel,
}

pub fn render_create_dialog(
    ctx: &egui::Context,
    state: &mut CreateDialogState,
    theme: ThemeMode,
    lang: Language,
) -> CreateDialogAction {
    if !state.open {
        return CreateDialogAction::None;
    }

    render_modal_backdrop(ctx, "create_target_dialog_backdrop", theme);

    let (window_id, title, min_w, min_h, default_w, default_h) = match state.mode {
        CreateDialogMode::Database => (
            "rumo_create_database_modal",
            lang.t("新建数据库", "Create Database"),
            360.0_f32,
            260.0_f32,
            430.0_f32,
            286.0_f32,
        ),
        CreateDialogMode::Collection => (
            "rumo_create_collection_modal",
            lang.t("新建集合", "Create Collection"),
            340.0_f32,
            200.0_f32,
            410.0_f32,
            224.0_f32,
        ),
    };

    let screen = ctx.screen_rect();
    let clamped_w = (screen.width() - 48.0).clamp(min_w, default_w);
    let clamped_h = (screen.height() - 48.0).clamp(min_h, default_h);
    let default_pos = pos2(
        (screen.center().x - clamped_w * 0.5).max(screen.min.x + 12.0),
        (screen.center().y - clamped_h * 0.5).max(screen.min.y + 12.0),
    );

    let mut action = CreateDialogAction::None;
    let mut submit_requested = false;

    Window::new(modal_title(title))
        .id(egui::Id::new(window_id))
        .collapsible(false)
        .resizable(true)
        .movable(true)
        .constrain(true)
        .order(egui::Order::Foreground)
        .default_pos(default_pos)
        .default_size([clamped_w, clamped_h])
        .min_size([min_w, min_h])
        .max_size([
            (screen.width() - 24.0).max(min_w),
            (screen.height() - 24.0).max(min_h),
        ])
        .show(ctx, |ui| {
            let context_text = match state.mode {
                CreateDialogMode::Database => match lang {
                    Language::Zh => format!("连接：{}", state.connection_name),
                    Language::En => format!("Connection: {}", state.connection_name),
                },
                CreateDialogMode::Collection => {
                    format!("{} / {}", state.connection_name, state.database_name)
                }
            };
            ui.label(
                RichText::new(context_text)
                    .small()
                    .color(muted_text_color(theme)),
            );
            ui.add_space(10.0);

            let focus_this_frame = state.focus_requested;
            state.focus_requested = false;

            if state.mode == CreateDialogMode::Database {
                ui.label(RichText::new(lang.t("数据库名", "Database Name")).strong());
                ui.add_space(4.0);
                let db_resp = ui.add_enabled(
                    !state.is_submitting,
                    TextEdit::singleline(&mut state.database_name)
                        .hint_text(lang.t("例如：my_app", "e.g. my_app"))
                        .desired_width(f32::INFINITY),
                );
                if focus_this_frame {
                    db_resp.request_focus();
                }
                if db_resp.changed() {
                    state.error = None;
                }
                if db_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit_requested = true;
                }

                let trimmed_db = state.database_name.trim();
                if !trimmed_db.is_empty()
                    && state.existing_databases.iter().any(|d| d == trimmed_db)
                {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(lang.t(
                            "该数据库已存在，将在其中创建新集合。",
                            "Database already exists; the new collection will be created inside it.",
                        ))
                        .small()
                        .color(muted_text_color(theme)),
                    );
                }
                ui.add_space(10.0);
            }

            let coll_label = match state.mode {
                CreateDialogMode::Database => {
                    lang.t("初始集合名", "Initial Collection Name")
                }
                CreateDialogMode::Collection => lang.t("集合名", "Collection Name"),
            };
            ui.label(RichText::new(coll_label).strong());
            ui.add_space(4.0);
            let coll_resp = ui.add_enabled(
                !state.is_submitting,
                TextEdit::singleline(&mut state.collection_name)
                    .hint_text(lang.t("例如：users", "e.g. users"))
                    .desired_width(f32::INFINITY),
            );
            if state.mode == CreateDialogMode::Collection && focus_this_frame {
                coll_resp.request_focus();
            }
            if coll_resp.changed() {
                state.error = None;
            }
            if coll_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                submit_requested = true;
            }

            if state.mode == CreateDialogMode::Database {
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(lang.t(
                            "MongoDB 会在创建首个集合时自动初始化数据库。",
                            "MongoDB initializes a database when its first collection is created.",
                        ))
                        .small()
                        .color(muted_text_color(theme)),
                    )
                    .wrap(),
                );
            }

            if state.is_submitting {
                ui.add_space(8.0);
                alert_frame(accent_color(theme), theme).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(
                            RichText::new(lang.t("正在创建…", "Creating…")).small(),
                        );
                    });
                });
            } else if let Some(err) = state.error.clone() {
                ui.add_space(8.0);
                let err_max_h = (ui.available_height() - 48.0).clamp(24.0, 72.0);
                alert_frame(error_color(theme), theme)
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ScrollArea::vertical()
                            .id_salt("create_dialog_error_scroll")
                            .min_scrolled_height(0.0)
                            .max_height(err_max_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(err)
                                            .small()
                                            .color(error_color(theme)),
                                    )
                                    .wrap(),
                                );
                            });
                    });
            }

            let can_submit = !state.is_submitting && state.validate(lang).is_ok();

            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let extra = (ui.available_height() - 34.0).max(10.0);
                ui.add_space(extra);
                let sep = ui.available_rect_before_wrap();
                ui.painter().line_segment(
                    [pos2(sep.min.x, sep.min.y), pos2(sep.max.x, sep.min.y)],
                    Stroke::new(1.0_f32, border_color(theme)),
                );
                ui.add_space(10.0);

                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 24.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let submit_label = lang.t("创建", "Create");
                        if ui
                            .add_enabled(can_submit, primary_button(submit_label, theme))
                            .clicked()
                        {
                            submit_requested = true;
                        }
                        if ui
                            .add_enabled(
                                !state.is_submitting,
                                secondary_button(lang.t("取消 (Esc)", "Cancel (Esc)"), theme),
                            )
                            .clicked()
                        {
                            action = CreateDialogAction::Cancel;
                        }
                    },
                );
            });
        });

    if submit_requested && !state.is_submitting {
        match state.validate(lang) {
            Ok((database, collection)) => {
                state.error = None;
                let created_database = state.mode == CreateDialogMode::Database
                    && !state.existing_databases.iter().any(|d| d == &database);
                action = CreateDialogAction::Submit {
                    connection_id: state.connection_id.clone(),
                    database,
                    collection,
                    created_database,
                };
            }
            Err(err) => {
                state.error = Some(err);
            }
        }
    }

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_create_database_checks_db_and_collection_names() {
        let mut state = CreateDialogState::default();
        state.open_create_database("c1".into(), "Dev".into(), vec!["shop".into()]);

        assert!(state.validate(Language::En).is_err());

        state.database_name = "bad.db".into();
        state.collection_name = "users".into();
        assert!(state.validate(Language::En).is_err());

        state.database_name = "analytics".into();
        state.collection_name = "system.events".into();
        assert!(state.validate(Language::En).is_err());

        state.database_name = " analytics ".into();
        state.collection_name = " events ".into();
        assert_eq!(
            state.validate(Language::En),
            Ok(("analytics".into(), "events".into()))
        );
    }

    #[test]
    fn validate_create_collection_rejects_duplicate_and_invalid_names() {
        let mut state = CreateDialogState::default();
        state.open_create_collection(
            "c1".into(),
            "Dev".into(),
            "shop".into(),
            vec!["orders".into(), "users".into()],
        );

        state.collection_name = "orders".into();
        assert!(state.validate(Language::En).is_err());

        state.collection_name = "bad$name".into();
        assert!(state.validate(Language::En).is_err());

        state.collection_name = "invoices".into();
        assert_eq!(
            state.validate(Language::En),
            Ok(("shop".into(), "invoices".into()))
        );
    }
}

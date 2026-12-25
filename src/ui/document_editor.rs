use std::sync::Arc;

use egui::{
    pos2, CentralPanel, Frame, IconData, Key, Margin, Modifiers, RichText, ScrollArea, Stroke,
    SystemTheme, Ui, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId, Window,
};
use mongodb::bson::{Bson, Document};

use crate::config::{ThemeMode, ThemePreference};
use crate::i18n::Language;
use crate::mongo::{format_bson_summary_for, parse_json_object_to_doc};
use crate::ui::code_editor::{consume_format_shortcut, is_ime_active};
use crate::ui::theme::{
    accent_color, alert_frame, border_color, canvas_bg, error_color, gridline_color, gutter_bg,
    modal_title, muted_text_color, pill_badge, primary_button, render_code_editor_with_gutter,
    render_modal_backdrop, secondary_button, shortcut_action_button, subtle_surface,
    success_color, warning_color,
};

#[derive(Debug, Clone)]
pub enum EditorMode {
    Insert,
    Edit {
        original_id: Box<Bson>,
        original_doc: Box<Document>,
        is_projected: bool,
    },
}

pub struct DocumentEditorState {
    pub open: bool,
    pub session_id: u64,
    pub mode: EditorMode,
    pub connection_id: String,
    pub connection_name: String,
    pub tab_id: Option<u64>,
    pub database: String,
    pub collection: String,
    pub json_text: String,
    pub validation_error: Option<String>,
    pub saving: bool,
    pub is_dirty: bool,
    pub pending_close_confirm: bool,
    pub just_opened: bool,
    pub last_viewport_title: String,
    pub last_viewport_theme: Option<ThemePreference>,
}

impl Default for DocumentEditorState {
    fn default() -> Self {
        Self {
            open: false,
            session_id: 0,
            mode: EditorMode::Insert,
            connection_id: String::new(),
            connection_name: String::new(),
            tab_id: None,
            database: String::new(),
            collection: String::new(),
            json_text: "{\n  \n}".to_string(),
            validation_error: None,
            saving: false,
            is_dirty: false,
            pending_close_confirm: false,
            just_opened: false,
            last_viewport_title: String::new(),
            last_viewport_theme: None,
        }
    }
}

impl DocumentEditorState {
    fn editor_salt(&self) -> String {
        format!("doc_editor_gutter_scroll_{}", self.session_id)
    }

    fn editor_id(&self) -> egui::Id {
        egui::Id::new("code_editor_input").with(self.editor_salt())
    }

    pub fn request_close(&mut self) -> bool {
        if self.saving {
            return false;
        }
        if self.is_dirty {
            self.pending_close_confirm = true;
            return false;
        }
        self.open = false;
        self.is_dirty = false;
        self.pending_close_confirm = false;
        true
    }

    pub fn confirm_discard_close(&mut self) {
        self.open = false;
        self.is_dirty = false;
        self.pending_close_confirm = false;
    }

    pub fn open_insert(
        &mut self,
        connection_id: String,
        connection_name: String,
        tab_id: Option<u64>,
        database: String,
        collection: String,
    ) {
        self.open = true;
        self.session_id = self.session_id.wrapping_add(1);
        self.mode = EditorMode::Insert;
        self.connection_id = connection_id;
        self.connection_name = connection_name;
        self.tab_id = tab_id;
        self.database = database;
        self.collection = collection;
        self.json_text = "{\n  \n}".to_string();
        self.validation_error = None;
        self.saving = false;
        self.is_dirty = false;
        self.pending_close_confirm = false;
        self.just_opened = true;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_edit(
        &mut self,
        connection_id: String,
        connection_name: String,
        tab_id: Option<u64>,
        database: String,
        collection: String,
        original_id: Bson,
        original_doc: Document,
        is_projected: bool,
        pretty_json: String,
    ) {
        self.open = true;
        self.session_id = self.session_id.wrapping_add(1);
        self.mode = EditorMode::Edit {
            original_id: Box::new(original_id),
            original_doc: Box::new(original_doc),
            is_projected,
        };
        self.connection_id = connection_id;
        self.connection_name = connection_name;
        self.tab_id = tab_id;
        self.database = database;
        self.collection = collection;
        self.json_text = pretty_json;
        self.validation_error = None;
        self.saving = false;
        self.is_dirty = false;
        self.pending_close_confirm = false;
        self.just_opened = true;
    }

    pub fn format_json(&mut self) {
        match parse_json_object_to_doc(&self.json_text, "Document", false) {
            Ok(Some(doc)) => match crate::mongo::document_to_pretty_extjson(&doc) {
                Ok(pretty) => {
                    if pretty != self.json_text {
                        self.json_text = pretty;
                        self.is_dirty = true;
                        self.pending_close_confirm = false;
                    }
                    self.revalidate();
                }
                Err(e) => self.validation_error = Some(e.to_string()),
            },
            Ok(None) => self.validation_error = Some("Document cannot be empty".to_string()),
            Err(e) => self.validation_error = Some(e.to_string()),
        }
    }

    pub fn format_json_and_clamp_cursor(&mut self, ctx: &egui::Context) {
        self.format_json();
        let editor_id = self.editor_id();
        let end_char = self.json_text.chars().count();
        if let Some(mut te_state) = egui::TextEdit::load_state(ctx, editor_id) {
            if let Some(cr) = te_state.cursor.char_range() {
                let clamped = cr.primary.index.min(end_char);
                te_state.cursor.set_char_range(Some(
                    egui::text::CCursorRange::one(egui::text::CCursor::new(clamped)),
                ));
                te_state.store(ctx, editor_id);
            }
        }
    }

    pub fn revalidate(&mut self) {
        match parse_json_object_to_doc(&self.json_text, "Document", false) {
            Ok(Some(mut doc)) => {
                if let EditorMode::Edit { original_id, .. } = &self.mode {
                    if let Err(e) =
                        crate::mongo::validate_replacement_document(original_id, &mut doc)
                    {
                        self.validation_error = Some(e.to_string());
                        return;
                    }
                }
                self.validation_error = None;
            }
            Ok(None) => self.validation_error = Some("Document cannot be empty".to_string()),
            Err(e) => self.validation_error = Some(e.to_string()),
        }
    }
}

pub enum DocumentEditorAction {
    None,
    SaveInsert {
        connection_id: String,
        tab_id: Option<u64>,
        database: String,
        collection: String,
        json_text: String,
    },
    SaveEdit {
        connection_id: String,
        tab_id: Option<u64>,
        database: String,
        collection: String,
        original_id: Box<Bson>,
        original_doc: Box<Document>,
        is_projected: bool,
        json_text: String,
    },
    Close,
}

pub fn render_document_editor(
    ctx: &egui::Context,
    state: &mut DocumentEditorState,
    app_icon: &Arc<IconData>,
    theme: ThemeMode,
    theme_pref: ThemePreference,
    lang: Language,
) -> DocumentEditorAction {
    if !state.open {
        state.just_opened = false;
        state.pending_close_confirm = false;
        state.last_viewport_title.clear();
        state.last_viewport_theme = None;
        return DocumentEditorAction::None;
    }
    let target_path = if state.connection_name.is_empty() {
        format!("{}.{}", state.database, state.collection)
    } else {
        format!(
            "{} › {}.{}",
            state.connection_name, state.database, state.collection
        )
    };
    let title = match &state.mode {
        EditorMode::Insert => {
            format!("{} - {target_path}", lang.t("插入文档", "Insert Document"))
        }
        EditorMode::Edit { .. } => {
            format!("{} - {target_path}", lang.t("编辑文档", "Edit Document"))
        }
    };

    let default_w = 720.0_f32;
    let default_h = 540.0_f32;
    let min_w = 460.0_f32;
    let min_h = 320.0_f32;

    let mut builder = ViewportBuilder::default()
        .with_title(title.clone())
        .with_icon(Arc::clone(app_icon))
        .with_inner_size([default_w, default_h])
        .with_min_inner_size([min_w, min_h])
        .with_resizable(true);

    if let Some(outer) = ctx.input(|i| i.viewport().outer_rect) {
        let x = (outer.center().x - default_w * 0.5).max(0.0);
        let y = (outer.center().y - default_h * 0.5).max(24.0);
        builder = builder.with_position([x, y]);
    }

    let vp_id = ViewportId::from_hash_of("rumo_doc_editor_viewport");
    let mut action = DocumentEditorAction::None;

    ctx.show_viewport_immediate(vp_id, builder, |vp_ctx, class| {
        if class == ViewportClass::Embedded {
            render_modal_backdrop(vp_ctx, "doc_editor_backdrop", theme);
            let screen = vp_ctx.screen_rect();
            let w = (screen.width() - 96.0).clamp(min_w, default_w);
            let h = (screen.height() - 104.0).clamp(min_h, default_h);
            let default_pos = pos2(
                (screen.center().x - w * 0.5).max(screen.min.x + 12.0),
                (screen.center().y - h * 0.5).max(screen.min.y + 12.0),
            );
            let mut titlebar_open = true;
            Window::new(modal_title(title.clone()))
                .id(egui::Id::new("rumo_doc_editor_modal"))
                .open(&mut titlebar_open)
                .collapsible(false)
                .resizable(true)
                .movable(true)
                .constrain(true)
                .order(egui::Order::Foreground)
                .default_pos(default_pos)
                .default_size([w, h])
                .min_size([min_w, min_h])
                .show(vp_ctx, |ui| {
                    action = render_editor_contents(ui, state, theme, lang);
                });
            if !titlebar_open {
                if state.request_close() && matches!(action, DocumentEditorAction::None) {
                    action = DocumentEditorAction::Close;
                }
            } else if matches!(action, DocumentEditorAction::None) {
                let ime_active = is_ime_active(vp_ctx, state.editor_id());
                if !ime_active && vp_ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                    if state.pending_close_confirm {
                        state.pending_close_confirm = false;
                    } else if state.request_close() {
                        action = DocumentEditorAction::Close;
                    }
                }
            }
            state.just_opened = false;
        } else {
            if state.last_viewport_title != title {
                vp_ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
                state.last_viewport_title = title.clone();
            }
            if state.last_viewport_theme != Some(theme_pref) {
                let sys_theme = match theme_pref {
                    ThemePreference::System => SystemTheme::SystemDefault,
                    ThemePreference::Light => SystemTheme::Light,
                    ThemePreference::Dark => SystemTheme::Dark,
                };
                vp_ctx.send_viewport_cmd(ViewportCommand::SetTheme(sys_theme));
                state.last_viewport_theme = Some(theme_pref);
            }
            if state.just_opened {
                vp_ctx.send_viewport_cmd(ViewportCommand::Focus);
                state.just_opened = false;
            }

            let os_close = vp_ctx.input(|i| i.viewport().close_requested());
            let ime_active = is_ime_active(vp_ctx, state.editor_id());
            let esc_close = !ime_active
                && vp_ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));

            if os_close {
                if state.request_close() {
                    action = DocumentEditorAction::Close;
                    return;
                }
                vp_ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            } else if esc_close {
                if state.pending_close_confirm {
                    state.pending_close_confirm = false;
                } else if state.request_close() {
                    action = DocumentEditorAction::Close;
                    return;
                }
            }

            CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(canvas_bg(theme))
                        .inner_margin(Margin::same(14)),
                )
                .show(vp_ctx, |ui| {
                    action = render_editor_contents(ui, state, theme, lang);
                });
        }
    });

    action
}

fn render_editor_contents(
    ui: &mut Ui,
    state: &mut DocumentEditorState,
    theme: ThemeMode,
    lang: Language,
) -> DocumentEditorAction {
    const HEADER_H: f32 = 22.0;
    const STATUS_STRIP_H: f32 = 34.0;
    const FOOTER_H: f32 = 24.0;
    const BOTTOM_RESERVED_H: f32 = 8.0 + STATUS_STRIP_H + 8.0 + 8.0 + FOOTER_H;

    let mut action = DocumentEditorAction::None;
    ui.spacing_mut().item_spacing.y = 0.0;

    let ime_active = is_ime_active(ui.ctx(), state.editor_id());
    let save_shortcut =
        !ime_active && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S));
    let format_shortcut = !ime_active && consume_format_shortcut(ui);
    if format_shortcut {
        state.format_json_and_clamp_cursor(ui.ctx());
    }

    let avail_w = ui.available_width();
    let mut header_save_clicked = false;
    let can_save_header = state.validation_error.is_none() && !state.saving;

    ui.allocate_ui_with_layout(
        egui::vec2(avail_w, HEADER_H),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let accent = accent_color(theme);
            let badge_bg = egui::Color32::from_rgba_unmultiplied(
                accent.r(),
                accent.g(),
                accent.b(),
                match theme {
                    ThemeMode::Light => 22,
                    ThemeMode::Dark => 36,
                },
            );
            let breadcrumb = if state.connection_name.is_empty() {
                format!("{}.{}", state.database, state.collection)
            } else {
                format!(
                    "{}  ›  {}.{}",
                    state.connection_name, state.database, state.collection
                )
            };
            pill_badge(ui, &breadcrumb, badge_bg, accent);
            if let EditorMode::Edit { original_id, .. } = &state.mode {
                let id_summary = format_bson_summary_for(original_id, lang);
                let id_label = match lang {
                    Language::Zh => format!("_id 已锁定: {id_summary}"),
                    Language::En => format!("_id locked: {id_summary}"),
                };
                pill_badge(ui, &id_label, subtle_surface(theme), muted_text_color(theme));
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let shortcut = if cfg!(target_os = "macos") {
                    "⌘ + S"
                } else {
                    "Ctrl + S"
                };
                let save_tip = match lang {
                    Language::Zh => format!("保存文档 ({shortcut})"),
                    Language::En => format!("Save document ({shortcut})"),
                };
                if shortcut_action_button(
                    ui,
                    lang.t("保存", "Save"),
                    shortcut,
                    can_save_header,
                    theme,
                )
                .on_hover_text(save_tip)
                .clicked()
                {
                    header_save_clicked = true;
                }
            });
        },
    );

    ui.add_space(8.0);
    let editor_height = (ui.available_height() - BOTTOM_RESERVED_H).max(120.0);
    let editor_salt = state.editor_salt();
    let resp = render_code_editor_with_gutter(
        ui,
        &editor_salt,
        &mut state.json_text,
        editor_height,
        lang.t(
            "输入 Relaxed Extended JSON 文档...",
            "Enter Relaxed Extended JSON document...",
        ),
        true,
        theme,
    );
    if resp.changed() {
        state.is_dirty = true;
        state.pending_close_confirm = false;
        state.revalidate();
    }

    ui.add_space(8.0);
    ui.allocate_ui_with_layout(
        egui::vec2(avail_w, STATUS_STRIP_H),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            let inner_h = STATUS_STRIP_H - 10.0;
            if state.pending_close_confirm {
                alert_frame(warning_color(theme), theme)
                    .inner_margin(Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.set_width((avail_w - 22.0).max(40.0));
                        ui.allocate_ui_with_layout(
                            egui::vec2((avail_w - 22.0).max(40.0), inner_h),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.label(
                                    RichText::new(lang.t(
                                        "有未保存的修改，确定放弃并关闭？",
                                        "You have unsaved changes. Discard and close?",
                                    ))
                                    .size(11.0)
                                    .color(warning_color(theme)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(lang.t("放弃关闭", "Discard"))
                                                        .size(11.0)
                                                        .color(egui::Color32::WHITE),
                                                )
                                                .fill(error_color(theme))
                                                .corner_radius(egui::CornerRadius::same(4))
                                                .min_size(egui::vec2(58.0, 20.0)),
                                            )
                                            .clicked()
                                        {
                                            state.confirm_discard_close();
                                            action = DocumentEditorAction::Close;
                                        }
                                        if ui
                                            .add(
                                                secondary_button(
                                                    lang.t("继续编辑", "Keep Editing"),
                                                    theme,
                                                )
                                                .min_size(egui::vec2(62.0, 20.0)),
                                            )
                                            .clicked()
                                        {
                                            state.pending_close_confirm = false;
                                        }
                                    },
                                );
                            },
                        );
                    });
            } else if let Some(err) = &state.validation_error {
                let prefix = lang.t("校验失败：", "Validation error: ");
                let full_msg = format!("{prefix}{err}");
                alert_frame(error_color(theme), theme)
                    .inner_margin(Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.set_width((avail_w - 22.0).max(40.0));
                        ui.set_min_height(inner_h);
                        ui.set_max_height(inner_h);
                        ScrollArea::vertical()
                            .id_salt("doc_editor_err_scroll")
                            .min_scrolled_height(0.0)
                            .max_height(inner_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&full_msg)
                                            .size(11.0)
                                            .color(error_color(theme)),
                                    )
                                    .wrap(),
                                )
                                .on_hover_text(&full_msg);
                            });
                    });
            } else {
                Frame::new()
                    .fill(gutter_bg(theme))
                    .stroke(Stroke::new(1.0_f32, gridline_color(theme)))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.set_width((avail_w - 22.0).max(40.0));
                        ui.allocate_ui_with_layout(
                            egui::vec2((avail_w - 22.0).max(40.0), inner_h),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                let (dot_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(7.0, 7.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(
                                    dot_rect.center(),
                                    3.2_f32,
                                    success_color(theme),
                                );
                                let status_text = if state.is_dirty {
                                    lang.t(
                                        "语法校验通过 · 有未保存修改",
                                        "Valid JSON · Unsaved changes",
                                    )
                                } else {
                                    lang.t("语法校验通过", "Valid JSON")
                                };
                                ui.label(
                                    RichText::new(status_text)
                                        .size(11.0)
                                        .color(muted_text_color(theme)),
                                );
                            },
                        );
                    });
            }
        },
    );

    ui.add_space(8.0);
    let sep = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [egui::pos2(sep.min.x, sep.min.y), egui::pos2(sep.max.x, sep.min.y)],
        Stroke::new(1.0_f32, border_color(theme)),
    );
    ui.add_space(8.0);

    ui.allocate_ui_with_layout(
        egui::vec2(avail_w, FOOTER_H),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let fmt_label = lang.t("格式化 JSON", "Format JSON");
            let fmt_tip = if cfg!(target_os = "macos") {
                lang.t("格式化文档 (⌘⇧F)", "Format document (⌘⇧F)")
            } else {
                lang.t("格式化文档 (Ctrl+Shift+F)", "Format document (Ctrl+Shift+F)")
            };
            if ui
                .add(secondary_button(fmt_label, theme))
                .on_hover_text(fmt_tip)
                .clicked()
            {
                state.format_json_and_clamp_cursor(ui.ctx());
            }
            if ui
                .add(secondary_button(lang.t("校验", "Validate"), theme))
                .clicked()
            {
                state.revalidate();
            }
            if ui
                .add(secondary_button(lang.t("复制", "Copy"), theme))
                .clicked()
            {
                ui.ctx().copy_text(state.json_text.clone());
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let can_save = state.validation_error.is_none() && !state.saving;
                if ui
                    .add_enabled(can_save, primary_button(lang.t("保存", "Save"), theme))
                    .clicked()
                    || ((save_shortcut || header_save_clicked) && can_save)
                {
                    state.revalidate();
                    if state.validation_error.is_none() {
                        state.pending_close_confirm = false;
                        state.saving = true;
                        action = match &state.mode {
                            EditorMode::Insert => DocumentEditorAction::SaveInsert {
                                connection_id: state.connection_id.clone(),
                                tab_id: state.tab_id,
                                database: state.database.clone(),
                                collection: state.collection.clone(),
                                json_text: state.json_text.clone(),
                            },
                            EditorMode::Edit {
                                original_id,
                                original_doc,
                                is_projected,
                            } => DocumentEditorAction::SaveEdit {
                                connection_id: state.connection_id.clone(),
                                tab_id: state.tab_id,
                                database: state.database.clone(),
                                collection: state.collection.clone(),
                                original_id: original_id.clone(),
                                original_doc: original_doc.clone(),
                                is_projected: *is_projected,
                                json_text: state.json_text.clone(),
                            },
                        };
                    }
                }
                let cancel_label = lang.t("取消 (Esc)", "Cancel (Esc)");
                if ui
                    .add_enabled(!state.saving, secondary_button(cancel_label, theme))
                    .clicked()
                    && state.request_close()
                {
                    action = DocumentEditorAction::Close;
                }
                if state.saving {
                    ui.add(egui::Spinner::new().size(13.0));
                }
            });
        },
    );

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_editor_height_stays_fixed_across_validation_error_states() {
        let ctx = egui::Context::default();
        let mut state = DocumentEditorState::default();
        state.open_insert(
            "conn1".into(),
            "local".into(),
            Some(1),
            "app".into(),
            "users".into(),
        );

        let measure = |ctx: &egui::Context, state: &mut DocumentEditorState| -> (f32, f32) {
            let mut end_y = 0.0_f32;
            let mut editor_frame_h = 0.0_f32;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    pos2(0.0, 0.0),
                    egui::vec2(720.0, 540.0),
                )),
                ..Default::default()
            };
            let out = ctx.run(raw, |ctx| {
                CentralPanel::default()
                    .frame(
                        Frame::new()
                            .fill(canvas_bg(ThemeMode::Light))
                            .inner_margin(Margin::same(14)),
                    )
                    .show(ctx, |ui| {
                        render_editor_contents(ui, state, ThemeMode::Light, Language::Zh);
                        end_y = ui.min_rect().max.y;
                    });
            });
            for clipped in &out.shapes {
                if let egui::Shape::Rect(rs) = &clipped.shape {
                    if rs.stroke.width > 0.0
                        && rs.fill == egui::Color32::TRANSPARENT
                        && rs.rect.height() > editor_frame_h
                    {
                        editor_frame_h = rs.rect.height();
                    }
                }
            }
            (editor_frame_h, end_y)
        };

        state.validation_error = None;
        let (h_ok, end_ok) = measure(&ctx, &mut state);
        assert!(h_ok > 200.0);

        state.validation_error = Some("对象键名后缺少 `:`".into());
        let (h_short, end_short) = measure(&ctx, &mut state);

        state.validation_error = Some(
            "Document 解析失败: 语法错误，位于第 12 行第 8 列，期望逗号或右大括号。".repeat(6),
        );
        let (h_long, end_long) = measure(&ctx, &mut state);

        assert!(
            (h_ok - h_short).abs() < 0.5 && (h_ok - h_long).abs() < 0.5,
            "editor height jumped: ok={h_ok}, short={h_short}, long={h_long}"
        );
        assert!(
            (end_ok - end_short).abs() < 0.5 && (end_ok - end_long).abs() < 0.5,
            "footer y jumped: ok={end_ok}, short={end_short}, long={end_long}"
        );
    }

    #[test]
    fn switching_documents_isolates_undo_history_across_sessions() {
        let ctx = egui::Context::default();
        let mut state = DocumentEditorState::default();
        let doc_a = mongodb::bson::doc! { "_id": 1_i32, "name": "DocA" };
        let doc_b = mongodb::bson::doc! { "_id": 2_i32, "name": "DocB" };

        let run_frame = |ctx: &egui::Context, raw: egui::RawInput, state: &mut DocumentEditorState| {
            let _ = ctx.run(raw, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    render_editor_contents(ui, state, ThemeMode::Light, Language::En);
                });
            });
        };

        state.open_edit(
            "c1".into(),
            "local".into(),
            Some(1),
            "app".into(),
            "users".into(),
            Bson::Int32(1),
            doc_a,
            false,
            "{\n  \"_id\": 1,\n  \"name\": \"DocA\"\n}".into(),
        );
        let id_a = egui::Id::new("code_editor_input")
            .with(format!("doc_editor_gutter_scroll_{}", state.session_id));
        run_frame(&ctx, egui::RawInput::default(), &mut state);
        ctx.memory_mut(|m| m.request_focus(id_a));
        let mut edit_raw = egui::RawInput::default();
        edit_raw.events.push(egui::Event::Text("X".into()));
        run_frame(&ctx, edit_raw, &mut state);
        assert!(state.json_text.contains('X'));

        let doc_b_json = "{\n  \"_id\": 2,\n  \"name\": \"DocB\"\n}".to_string();
        state.open_edit(
            "c1".into(),
            "local".into(),
            Some(1),
            "app".into(),
            "users".into(),
            Bson::Int32(2),
            doc_b,
            false,
            doc_b_json.clone(),
        );
        let id_b = egui::Id::new("code_editor_input")
            .with(format!("doc_editor_gutter_scroll_{}", state.session_id));
        assert_ne!(id_a, id_b);
        run_frame(&ctx, egui::RawInput::default(), &mut state);
        ctx.memory_mut(|m| m.request_focus(id_b));
        let mut undo_raw = egui::RawInput::default();
        undo_raw.events.push(egui::Event::Key {
            key: Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        });
        run_frame(&ctx, undo_raw, &mut state);
        assert_eq!(state.json_text, doc_b_json);
        assert!(!state.json_text.contains("DocA"));
    }

    #[test]
    fn format_json_preserves_locked_id_validation_error() {
        let mut state = DocumentEditorState::default();
        let original = mongodb::bson::doc! { "_id": 1_i32, "name": "Alice" };
        state.open_edit(
            "c1".into(),
            "local".into(),
            Some(1),
            "app".into(),
            "users".into(),
            Bson::Int32(1),
            original,
            false,
            "{\"_id\": 999, \"name\": \"Alice\"}".into(),
        );
        state.revalidate();
        assert!(state.validation_error.is_some());

        state.format_json();
        assert!(
            state.validation_error.is_some(),
            "format_json must revalidate _id lock"
        );
        assert!(state.is_dirty);
    }

    #[test]
    fn dirty_or_saving_editor_requires_confirmation_before_closing() {
        let mut state = DocumentEditorState::default();
        state.open_insert(
            "c1".into(),
            "local".into(),
            Some(1),
            "app".into(),
            "users".into(),
        );
        assert!(state.request_close());
        assert!(!state.open);

        state.open_insert(
            "c1".into(),
            "local".into(),
            Some(1),
            "app".into(),
            "users".into(),
        );
        state.is_dirty = true;
        assert!(!state.request_close());
        assert!(state.open);
        assert!(state.pending_close_confirm);

        state.confirm_discard_close();
        assert!(!state.open);
        assert!(!state.is_dirty);
        assert!(!state.pending_close_confirm);

        state.open_insert(
            "c1".into(),
            "local".into(),
            Some(1),
            "app".into(),
            "users".into(),
        );
        state.saving = true;
        assert!(!state.request_close());
        assert!(state.open);
        assert!(!state.pending_close_confirm);
    }
}

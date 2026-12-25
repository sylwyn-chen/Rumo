use egui::{pos2, RichText, ScrollArea, Window};
use mongodb::bson::Bson;

use crate::config::ThemeMode;
use crate::i18n::Language;
use crate::mongo::format_bson_summary;
use crate::ui::theme::{
    alert_frame, border_color, card_frame, danger_button, error_color, modal_title,
    muted_text_color, render_modal_backdrop, secondary_button,
};

#[derive(Debug, Clone)]
pub enum ConfirmAction {
    DeleteDocument {
        connection_id: String,
        tab_id: u64,
        database: String,
        collection: String,
        id: Bson,
    },
    DeleteConnection {
        connection_id: String,
        connection_name: String,
    },
}

pub enum ConfirmOutcome {
    None,
    Confirmed(ConfirmAction),
    Cancelled,
}

pub fn render_confirm_dialog(
    ctx: &egui::Context,
    pending: Option<&ConfirmAction>,
    theme: ThemeMode,
    lang: Language,
) -> ConfirmOutcome {
    let Some(action) = pending else {
        return ConfirmOutcome::None;
    };

    render_modal_backdrop(ctx, "confirm_dialog_backdrop", theme);

    let (title, body, detail, confirm_label) = match action {
        ConfirmAction::DeleteDocument {
            database,
            collection,
            id,
            ..
        } => (
            lang.t("确认删除文档", "Confirm Delete Document"),
            match lang {
                Language::Zh => {
                    format!("确定要从 `{database}.{collection}` 永久删除以下文档吗？")
                }
                Language::En => {
                    format!("Permanently delete the following document from `{database}.{collection}`?")
                }
            },
            format!("_id: {}", format_bson_summary(id)),
            lang.t("确认删除", "Delete"),
        ),
        ConfirmAction::DeleteConnection {
            connection_name, ..
        } => (
            lang.t("确认删除连接配置", "Confirm Remove Connection"),
            match lang {
                Language::Zh => format!("确定要删除连接配置「{connection_name}」吗？"),
                Language::En => format!("Remove saved connection \"{connection_name}\"?"),
            },
            lang.t(
                "此操作仅移除本地保存的连接配置，不会影响远程数据库数据。",
                "This only removes the saved local profile and will not affect remote data.",
            )
            .to_string(),
            lang.t("确认删除", "Remove"),
        ),
    };

    let screen = ctx.screen_rect();
    let min_w = 340.0_f32;
    let min_h = 185.0_f32;
    let default_w = (screen.width() - 96.0).clamp(380.0, 440.0);
    let default_h = 205.0_f32;
    let default_pos = pos2(
        (screen.center().x - default_w * 0.5).max(screen.min.x + 12.0),
        (screen.center().y - default_h * 0.5).max(screen.min.y + 12.0),
    );
    let mut outcome = ConfirmOutcome::None;

    Window::new(modal_title(title))
        .id(egui::Id::new("rumo_confirm_modal"))
        .collapsible(false)
        .resizable(true)
        .movable(true)
        .constrain(true)
        .order(egui::Order::Foreground)
        .default_pos(default_pos)
        .default_size([default_w, default_h])
        .min_size([min_w, min_h])
        .max_size([
            (screen.width() - 24.0).max(min_w),
            (screen.height() - 24.0).max(min_h),
        ])
        .show(ctx, |ui| {
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(body).strong()).wrap());
            ui.add_space(8.0);
            let detail_max_h = (ui.available_height() - 122.0).max(48.0);
            card_frame(theme).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ScrollArea::vertical()
                    .id_salt("confirm_detail_scroll")
                    .max_height(detail_max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(detail)
                                    .monospace()
                                    .color(muted_text_color(theme)),
                            )
                            .wrap(),
                        );
                    });
            });
            ui.add_space(8.0);
            alert_frame(error_color(theme), theme).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    egui::Label::new(
                        RichText::new(lang.t(
                            "此操作不可撤销，请确认后再继续。",
                            "This action cannot be undone.",
                        ))
                        .small()
                        .color(error_color(theme)),
                    )
                    .wrap(),
                );
            });
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let extra = (ui.available_height() - 34.0).max(10.0);
                ui.add_space(extra);
                let sep = ui.available_rect_before_wrap();
                ui.painter().line_segment(
                    [
                        egui::pos2(sep.min.x, sep.min.y),
                        egui::pos2(sep.max.x, sep.min.y),
                    ],
                    egui::Stroke::new(1.0_f32, border_color(theme)),
                );
                ui.add_space(10.0);

                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 24.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if ui.add(danger_button(confirm_label, theme)).clicked() {
                            outcome = ConfirmOutcome::Confirmed(action.clone());
                        }
                        if ui
                            .add(secondary_button(lang.t("取消 (Esc)", "Cancel (Esc)"), theme))
                            .clicked()
                        {
                            outcome = ConfirmOutcome::Cancelled;
                        }
                    },
                );
            });
        });

    outcome
}

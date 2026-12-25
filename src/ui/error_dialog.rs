use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText,
    ScrollArea, Stroke, Window,
};

use crate::config::ThemeMode;
use crate::i18n::Language;
use crate::ui::theme::{
    alert_frame, border_color, error_color, modal_title, muted_text_color, primary_button,
    render_modal_backdrop, secondary_button, subtle_surface, success_color, text_color,
};

#[derive(Debug, Clone, Default)]
pub struct QueryErrorDialogState {
    pub open: bool,
    pub connection_name: String,
    pub database: String,
    pub collection: String,
    pub message: String,
    pub copied: bool,
}

impl QueryErrorDialogState {
    pub fn open_error(
        &mut self,
        connection_name: String,
        database: String,
        collection: String,
        message: String,
    ) {
        self.open = true;
        self.connection_name = connection_name;
        self.database = database;
        self.collection = collection;
        self.message = message;
        self.copied = false;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.copied = false;
    }

    pub fn target_label(&self) -> Option<String> {
        if self.database.is_empty() && self.collection.is_empty() {
            return None;
        }
        if self.connection_name.is_empty() {
            Some(format!("{}.{}", self.database, self.collection))
        } else {
            Some(format!(
                "{}  ›  {}.{}",
                self.connection_name, self.database, self.collection
            ))
        }
    }
}

pub fn render_query_error_dialog(
    ctx: &egui::Context,
    state: &mut QueryErrorDialogState,
    theme: ThemeMode,
    lang: Language,
) {
    if !state.open {
        return;
    }

    render_modal_backdrop(ctx, "query_error_dialog_backdrop", theme);

    let screen = ctx.screen_rect();
    let min_w = 380.0_f32;
    let min_h = 220.0_f32;
    let default_w = (screen.width() - 96.0).clamp(440.0, 560.0);
    let default_h = (screen.height() - 96.0).clamp(245.0, 310.0);
    let default_pos = pos2(
        (screen.center().x - default_w * 0.5).max(screen.min.x + 12.0),
        (screen.center().y - default_h * 0.5).max(screen.min.y + 12.0),
    );

    let title = lang.t("语句执行错误", "Statement Execution Error");
    let mut window_open = true;
    let mut close_clicked = false;

    Window::new(modal_title(title))
        .id(egui::Id::new("rumo_query_error_modal"))
        .open(&mut window_open)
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

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let (icon_rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                if ui.is_rect_visible(icon_rect) {
                    let p = ui.painter();
                    p.circle_filled(icon_rect.center(), 7.5, error_color(theme));
                    p.text(
                        icon_rect.center(),
                        Align2::CENTER_CENTER,
                        "!",
                        FontId::proportional(11.5),
                        Color32::WHITE,
                    );
                }
                ui.label(
                    RichText::new(lang.t("执行语句失败", "Failed to execute statement"))
                        .strong()
                        .color(text_color(theme)),
                );
            });

            if let Some(target) = state.target_label() {
                ui.add_space(6.0);
                Frame::new()
                    .fill(subtle_surface(theme))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&target)
                                    .small()
                                    .color(muted_text_color(theme)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&target);
                    });
            }

            ui.add_space(8.0);

            let avail_w = ui.available_width();
            let footer_row_h = 24.0_f32;
            let footer_total_h = 10.0 + 10.0 + footer_row_h;
            let body_h = (ui.available_height() - footer_total_h).max(76.0);

            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;

                ui.allocate_ui_with_layout(
                    vec2(avail_w, body_h),
                    Layout::top_down(Align::Min),
                    |ui| {
                        let inner_h = (body_h - 18.0).max(52.0);
                        alert_frame(error_color(theme), theme)
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_min_height(inner_h);
                                ui.set_max_height(inner_h);
                                ScrollArea::vertical()
                                    .id_salt("query_error_detail_scroll")
                                    .min_scrolled_height(inner_h)
                                    .max_height(inner_h)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        let w = ui.available_width();
                                        let mut err_text = state.message.as_str();
                                        ui.add(
                                            egui::TextEdit::multiline(&mut err_text)
                                                .font(FontId::monospace(12.0))
                                                .text_color(error_color(theme))
                                                .frame(false)
                                                .desired_width(w),
                                        );
                                    });
                            });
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
                    vec2(avail_w, footer_row_h),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if ui
                            .add(primary_button(
                                lang.t("关闭 (Esc)", "Close (Esc)"),
                                theme,
                            ))
                            .clicked()
                        {
                            close_clicked = true;
                        }
                        if ui
                            .add(secondary_button(
                                lang.t("复制错误信息", "Copy Error"),
                                theme,
                            ))
                            .clicked()
                        {
                            ui.ctx().copy_text(state.message.clone());
                            state.copied = true;
                        }
                        if state.copied {
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(
                                        lang.t("✓ 已复制到剪贴板", "✓ Copied to clipboard"),
                                    )
                                    .small()
                                    .color(success_color(theme)),
                                );
                            });
                        }
                    },
                );
            });
        });

    if !window_open || close_clicked {
        state.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{OutputCommand, PointerButton, Rect};

    fn find_text_rect(shapes: &[egui::epaint::ClippedShape], needle: &str) -> Option<Rect> {
        shapes.iter().find_map(|clipped| {
            if let egui::Shape::Text(ts) = &clipped.shape {
                if ts.galley.text() == needle {
                    return Some(Rect::from_min_size(ts.pos, ts.galley.size()));
                }
            }
            None
        })
    }

    #[test]
    fn error_dialog_copies_message_and_closes_cleanly() {
        let ctx = egui::Context::default();
        let mut state = QueryErrorDialogState::default();
        let err_msg = "查询 `app.users` 失败: unknown operator: $badOp";
        state.open_error(
            "local".into(),
            "app".into(),
            "users".into(),
            err_msg.into(),
        );

        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 640.0));

        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                render_query_error_dialog(ctx, &mut state, ThemeMode::Light, Language::Zh);
            },
        );
        let out1 = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                render_query_error_dialog(ctx, &mut state, ThemeMode::Light, Language::Zh);
            },
        );
        assert!(state.open);
        assert!(!state.copied);
        let copy_rect =
            find_text_rect(&out1.shapes, "复制错误信息").expect("copy error message button should render");
        let close_rect =
            find_text_rect(&out1.shapes, "关闭 (Esc)").expect("close (Esc) button should render");

        let click_pos = copy_rect.center();
        let out2 = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![
                    egui::Event::PointerMoved(click_pos),
                    egui::Event::PointerButton {
                        pos: click_pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: click_pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                render_query_error_dialog(ctx, &mut state, ThemeMode::Light, Language::Zh);
            },
        );
        assert!(state.copied, "clicking copy button should set copied flag");
        let copied_texts: Vec<&str> = out2
            .platform_output
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                OutputCommand::CopyText(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(copied_texts, vec![err_msg]);

        let close_rect_2 =
            find_text_rect(&out2.shapes, "关闭 (Esc)").expect("close (Esc) button should render in out2");
        assert!(
            (close_rect.min.x - close_rect_2.min.x).abs() < 0.5
                && (close_rect.min.y - close_rect_2.min.y).abs() < 0.5,
            "close button moved between out1 ({close_rect:?}) and out2 ({close_rect_2:?})"
        );
        let close_pos = close_rect_2.center();
        let out3 = ctx.run(
            egui::RawInput {
                time: Some(2.0),
                screen_rect: Some(screen),
                events: vec![
                    egui::Event::PointerMoved(close_pos),
                    egui::Event::PointerButton {
                        pos: close_pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: close_pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                render_query_error_dialog(ctx, &mut state, ThemeMode::Light, Language::Zh);
            },
        );
        assert!(
            find_text_rect(&out3.shapes, "✓ 已复制到剪贴板").is_some(),
            "copied feedback should render before close"
        );
        assert!(!state.open, "clicking close button should dismiss dialog");
        assert!(!state.copied, "closing dialog should reset copied state");
    }

    #[test]
    fn error_dialog_footer_stays_stable_for_short_and_long_errors() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 640.0));

        let measure_close_y = |ctx: &egui::Context, msg: String| -> f32 {
            let mut state = QueryErrorDialogState::default();
            state.open_error("prod".into(), "shop".into(), "orders".into(), msg);
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    render_query_error_dialog(ctx, &mut state, ThemeMode::Dark, Language::En);
                },
            );
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    render_query_error_dialog(ctx, &mut state, ThemeMode::Dark, Language::En);
                },
            );
            find_text_rect(&out.shapes, "Close (Esc)")
                .expect("Close (Esc) button must render")
                .min
                .y
        };

        let y_short = measure_close_y(&ctx, "Syntax error: unexpected token".into());
        let y_long = measure_close_y(
            &ctx,
            (1..=40)
                .map(|i| format!("Line {i}: MongoDB command failed with detailed server stack info"))
                .collect::<Vec<_>>()
                .join("\n"),
        );

        assert!(
            (y_short - y_long).abs() < 1.0,
            "footer button jumped between short ({y_short}) and long ({y_long}) error messages"
        );
    }
}

use egui::{
    pos2, text::LayoutJob, text::TextWrapping, vec2, FontId, Frame, Layout, Margin, RichText,
    Sense, Stroke, TopBottomPanel, Ui,
};

use crate::config::ThemeMode;
use crate::i18n::Language;
use crate::ui::theme::{border_color, chrome_bg, error_color, muted_text_color, robo_green};

fn measure_small_width(ui: &Ui, text: &str, color: egui::Color32) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.2), color)
        .size()
        .x
}

fn layout_truncated_small(
    ui: &Ui,
    text: &str,
    color: egui::Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_string(), FontId::proportional(11.2), color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(24.0));
    ui.fonts(|f| f.layout_job(job))
}

fn truncated_small_label(
    ui: &mut Ui,
    text: &str,
    hover_text: &str,
    color: egui::Color32,
    max_width: f32,
    always_tooltip: bool,
) {
    let galley = layout_truncated_small(ui, text, color, max_width);
    let elided = galley.elided;
    let w = galley.size().x.min(max_width.max(24.0));
    let (rect, resp) = ui.allocate_exact_size(vec2(w, ui.available_height()), Sense::hover());
    if ui.is_rect_visible(rect) {
        let pos = pos2(rect.min.x, rect.center().y - galley.size().y * 0.5);
        ui.painter()
            .with_clip_rect(rect)
            .galley(pos, galley, color);
    }
    if always_tooltip || elided || hover_text != text {
        resp.on_hover_text(hover_text);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_status_bar(
    ctx: &egui::Context,
    theme: ThemeMode,
    lang: Language,
    connection_label: Option<&str>,
    connected_count: usize,
    is_loading: bool,
    loading_text: &str,
    status_notice: Option<&str>,
    last_error: Option<&str>,
) -> bool {
    let mut clear_error = false;

    TopBottomPanel::bottom("rumo_status_bar")
        .exact_height(24.0)
        .frame(
            Frame::new()
                .fill(chrome_bg(theme))
                .inner_margin(Margin::symmetric(12, 2)),
        )
        .show(ctx, |ui| {
            let top_y = ui.max_rect().min.y - 2.0;
            let screen = ui.ctx().screen_rect();
            ui.painter().line_segment(
                [pos2(screen.min.x, top_y), pos2(screen.max.x, top_y)],
                Stroke::new(1.0_f32, border_color(theme)),
            );

            let right_summary = if connected_count > 0 {
                Some(match lang {
                    Language::Zh => format!("{connected_count} 个已连接实例"),
                    Language::En => {
                        if connected_count == 1 {
                            "1 connection".to_string()
                        } else {
                            format!("{connected_count} connections")
                        }
                    }
                })
            } else {
                None
            };

            let muted = muted_text_color(theme);
            let right_w = right_summary
                .as_deref()
                .map(|s| measure_small_width(ui, s, muted) + 16.0)
                .unwrap_or(0.0);
            let total_w = ui.available_width();
            let has_middle = is_loading || last_error.is_some() || status_notice.is_some();

            ui.horizontal_centered(|ui| {
                if let Some(conn) = connection_label {
                    let max_conn_w = if has_middle {
                        ((total_w - right_w) * 0.34).clamp(110.0, 260.0)
                    } else {
                        (total_w - right_w - 28.0).clamp(110.0, 440.0)
                    };
                    let dot_gap = 13.0_f32;
                    let text_max_w = (max_conn_w - dot_gap).max(40.0);
                    let galley = layout_truncated_small(ui, conn, muted, text_max_w);
                    let total_item_w = dot_gap + galley.size().x.min(text_max_w);
                    let (rect, resp) = ui.allocate_exact_size(
                        vec2(total_item_w, ui.available_height()),
                        Sense::hover(),
                    );
                    if ui.is_rect_visible(rect) {
                        ui.painter().circle_filled(
                            pos2(rect.min.x + 3.5, rect.center().y),
                            3.2_f32,
                            robo_green(theme),
                        );
                        let text_rect = egui::Rect::from_min_max(
                            pos2(rect.min.x + dot_gap, rect.min.y),
                            rect.max,
                        );
                        let pos =
                            pos2(text_rect.min.x, rect.center().y - galley.size().y * 0.5);
                        ui.painter()
                            .with_clip_rect(text_rect)
                            .galley(pos, galley, muted);
                    }
                    resp.on_hover_text(conn);
                } else {
                    ui.label(
                        RichText::new(lang.t("未连接", "Disconnected"))
                            .small()
                            .color(muted),
                    );
                }

                if is_loading {
                    ui.separator();
                    ui.add(egui::Spinner::new().size(11.0));
                    let mid_max = (ui.available_width() - right_w - 16.0).max(60.0);
                    truncated_small_label(ui, loading_text, loading_text, muted, mid_max, false);
                } else if let Some(err) = last_error {
                    ui.separator();
                    let prefix = lang.t("错误", "Error");
                    let full_err = format!("{prefix}: {err}");
                    let mid_max = (ui.available_width() - right_w - 38.0).max(80.0);
                    truncated_small_label(
                        ui,
                        &full_err,
                        err,
                        error_color(theme),
                        mid_max,
                        true,
                    );
                    if ui
                        .small_button("×")
                        .on_hover_text(lang.t("关闭错误提示", "Dismiss error"))
                        .clicked()
                    {
                        clear_error = true;
                    }
                } else if let Some(notice) = status_notice {
                    ui.separator();
                    let mid_max = (ui.available_width() - right_w - 16.0).max(60.0);
                    truncated_small_label(ui, notice, notice, robo_green(theme), mid_max, false);
                }

                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(summary) = &right_summary {
                        ui.label(RichText::new(summary).small().color(muted));
                    }
                });
            });
        });

    clear_error
}

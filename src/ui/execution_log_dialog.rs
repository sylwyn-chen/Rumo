use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use chrono::{Local, NaiveDate};
use egui::{
    pos2, text::LayoutJob, text::TextWrapping, vec2, Align, Align2, Color32, CornerRadius, FontId,
    Frame, IconData, Id, Key, Layout, Margin, Modifiers, Rect, RichText, ScrollArea, Sense, Stroke,
    SystemTheme, TextEdit, Ui, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId, Window,
};

use crate::config::{
    count_entries_by_day, ExecutionLogEntry, ExecutionSource, ThemeMode, ThemePreference,
};
use crate::i18n::Language;
use crate::ui::code_highlight::highlight_mongo_shell;
use crate::ui::theme::{
    accent_color, alert_frame, border_color, canvas_bg, chrome_bg, compact_button, danger_button,
    error_color, gridline_color, header_bar_bg, hover_overlay, input_bg, modal_title,
    muted_text_color, pill_badge, primary_button, robo_green, row_hover_bg, row_selected_bg,
    search_field, secondary_button, segmented_control, selected_text_color, sidebar_bg,
    style_context_menu, subtle_surface, success_color, text_color, zebra_row_bg,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogDayFilter {
    #[default]
    All,
    Date(NaiveDate),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogStatusFilter {
    #[default]
    All,
    Success,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogSortOrder {
    #[default]
    ChronologicalAsc,
    NewestFirst,
}

#[derive(Debug, Clone, Default)]
pub struct ExecutionLogWindowState {
    pub open: bool,
    pub just_opened: bool,
    pub day_filter: LogDayFilter,
    pub date_input: String,
    pub date_input_error: bool,
    pub search_text: String,
    pub status_filter: LogStatusFilter,
    pub sort_order: LogSortOrder,
    pub selected_id: Option<String>,
    pub copied_entry_id: Option<String>,
    pub copied_error_id: Option<String>,
    pub confirm_clear: bool,
    pub scroll_to_latest: bool,
    pub scroll_to_selected: bool,
    pub last_viewport_title: String,
    pub last_viewport_theme: Option<ThemePreference>,
}

impl ExecutionLogWindowState {
    pub fn open_or_focus(&mut self) {
        let was_open = self.open;
        self.open = true;
        self.just_opened = true;
        self.confirm_clear = false;
        if !was_open {
            self.scroll_to_latest = true;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.just_opened = false;
        self.confirm_clear = false;
        self.last_viewport_title.clear();
        self.last_viewport_theme = None;
    }

    pub fn select_all_days(&mut self) {
        self.day_filter = LogDayFilter::All;
        self.date_input.clear();
        self.date_input_error = false;
        self.confirm_clear = false;
    }

    pub fn select_day(&mut self, date: NaiveDate) {
        self.day_filter = LogDayFilter::Date(date);
        self.date_input = date.format("%Y-%m-%d").to_string();
        self.date_input_error = false;
        self.confirm_clear = false;
    }

    pub fn step_day(&mut self, delta: i64, today: NaiveDate) {
        let base = match self.day_filter {
            LogDayFilter::All => today,
            LogDayFilter::Date(d) => d,
        };
        let target = if matches!(self.day_filter, LogDayFilter::All) && delta < 0 {
            today
        } else if delta < 0 {
            base.pred_opt().unwrap_or(base)
        } else {
            base.succ_opt().unwrap_or(base)
        };
        self.select_day(target);
    }

    pub fn notify_new_entry(&mut self) {
        if self.open {
            self.scroll_to_latest = true;
        }
    }

    pub fn apply_date_input_change(&mut self) {
        self.confirm_clear = false;
        let trimmed = self.date_input.trim();
        if trimmed.is_empty() {
            self.day_filter = LogDayFilter::All;
            self.date_input_error = false;
        } else if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            self.day_filter = LogDayFilter::Date(d);
            self.date_input_error = false;
        } else {
            self.date_input_error = true;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionLogAction {
    None,
    OpenInQueryTab {
        connection_id: String,
        database: String,
        collection: String,
        statement: String,
    },
    ClearDay(NaiveDate),
    ClearAll,
}

pub fn filter_execution_logs<'a>(
    entries: &'a [ExecutionLogEntry],
    day_filter: LogDayFilter,
    status_filter: LogStatusFilter,
    search_text: &str,
    sort_order: LogSortOrder,
) -> Vec<&'a ExecutionLogEntry> {
    let query = search_text.trim().to_ascii_lowercase();
    let mut result: Vec<&ExecutionLogEntry> = entries
        .iter()
        .filter(|e| match day_filter {
            LogDayFilter::All => true,
            LogDayFilter::Date(d) => e.local_date() == d,
        })
        .filter(|e| match status_filter {
            LogStatusFilter::All => true,
            LogStatusFilter::Success => e.success,
            LogStatusFilter::Failed => !e.success,
        })
        .filter(|e| {
            if query.is_empty() {
                return true;
            }
            e.statement.to_ascii_lowercase().contains(&query)
                || e.collection.to_ascii_lowercase().contains(&query)
                || e.database.to_ascii_lowercase().contains(&query)
                || e.connection_name.to_ascii_lowercase().contains(&query)
                || e.operation.to_ascii_lowercase().contains(&query)
                || e.error
                    .as_deref()
                    .is_some_and(|err| err.to_ascii_lowercase().contains(&query))
        })
        .collect();

    result.sort_by(|a, b| {
        let ord = a
            .executed_at
            .cmp(&b.executed_at)
            .then_with(|| a.seq.cmp(&b.seq))
            .then_with(|| a.id.cmp(&b.id));
        match sort_order {
            LogSortOrder::ChronologicalAsc => ord,
            LogSortOrder::NewestFirst => ord.reverse(),
        }
    });

    result
}

#[allow(clippy::too_many_arguments)]
pub fn render_execution_log_window(
    ctx: &egui::Context,
    state: &mut ExecutionLogWindowState,
    entries: &[ExecutionLogEntry],
    connected_ids: &HashSet<String>,
    app_icon: &Arc<IconData>,
    theme: ThemeMode,
    theme_pref: ThemePreference,
    lang: Language,
) -> ExecutionLogAction {
    if !state.open {
        state.just_opened = false;
        state.last_viewport_title.clear();
        state.last_viewport_theme = None;
        return ExecutionLogAction::None;
    }

    let today = Local::now().date_naive();
    let title = lang
        .t("语句执行日志 - Rumo", "Execution Log - Rumo")
        .to_string();

    let default_w = 920.0_f32;
    let default_h = 620.0_f32;
    let min_w = 700.0_f32;
    let min_h = 420.0_f32;

    let mut builder = ViewportBuilder::default()
        .with_title(title.clone())
        .with_icon(Arc::clone(app_icon))
        .with_inner_size([default_w, default_h])
        .with_min_inner_size([min_w, min_h])
        .with_resizable(true);

    if let Some(outer) = ctx.input(|i| i.viewport().outer_rect) {
        let x = (outer.center().x - default_w * 0.5 + 24.0).max(0.0);
        let y = (outer.center().y - default_h * 0.5 + 24.0).max(24.0);
        builder = builder.with_position([x, y]);
    }

    let vp_id = ViewportId::from_hash_of("rumo_execution_log_viewport");
    let mut action = ExecutionLogAction::None;

    ctx.show_viewport_immediate(vp_id, builder, |vp_ctx, class| {
        if class == ViewportClass::Embedded {
            let screen = vp_ctx.screen_rect();
            let w = (screen.width() - 64.0).clamp(min_w.min(screen.width() - 24.0), default_w);
            let h = (screen.height() - 64.0).clamp(min_h.min(screen.height() - 24.0), default_h);
            let default_pos = pos2(
                (screen.center().x - w * 0.5).max(screen.min.x + 12.0),
                (screen.center().y - h * 0.5).max(screen.min.y + 12.0),
            );
            let mut titlebar_open = true;
            Window::new(modal_title(title.clone()))
                .id(Id::new("rumo_execution_log_embedded_window"))
                .open(&mut titlebar_open)
                .collapsible(false)
                .resizable(true)
                .movable(true)
                .constrain(true)
                .order(egui::Order::Foreground)
                .default_pos(default_pos)
                .default_size([w, h])
                .min_size([min_w.min(w), min_h.min(h)])
                .frame(
                    Frame::window(&vp_ctx.style())
                        .inner_margin(Margin::same(0))
                        .fill(canvas_bg(theme)),
                )
                .show(vp_ctx, |ui| {
                    action = render_log_body(
                        ui,
                        state,
                        entries,
                        connected_ids,
                        today,
                        theme,
                        lang,
                    );
                });
            if !titlebar_open {
                state.close();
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

            if state.confirm_clear
                && vp_ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            {
                state.confirm_clear = false;
            } else {
                let close_requested = vp_ctx.input(|i| i.viewport().close_requested())
                    || vp_ctx.input_mut(|i| {
                        i.consume_key(Modifiers::NONE, Key::Escape)
                            || i.consume_key(Modifiers::COMMAND, Key::W)
                    });
                if close_requested {
                    state.close();
                    return;
                }
            }

            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(canvas_bg(theme))
                        .inner_margin(Margin::same(0)),
                )
                .show(vp_ctx, |ui| {
                    action = render_log_body(
                        ui,
                        state,
                        entries,
                        connected_ids,
                        today,
                        theme,
                        lang,
                    );
                });
        }
    });

    action
}

fn operation_badge_color(op: &str, theme: ThemeMode) -> Color32 {
    match op {
        "insertOne" | "insertMany" | "createCollection" | "createUser" => robo_green(theme),
        "updateOne" | "updateMany" | "replaceOne" => match theme {
            ThemeMode::Light => Color32::from_rgb(190, 112, 12),
            ThemeMode::Dark => Color32::from_rgb(245, 178, 76),
        },
        "deleteOne" | "deleteMany" | "dropUser" => error_color(theme),
        "aggregate" => match theme {
            ThemeMode::Light => Color32::from_rgb(122, 62, 194),
            ThemeMode::Dark => Color32::from_rgb(186, 142, 248),
        },
        _ => accent_color(theme),
    }
}

fn format_day_tag(date: NaiveDate, today: NaiveDate, lang: Language) -> Option<&'static str> {
    if date == today {
        Some(lang.t("今天", "Today"))
    } else if today.pred_opt() == Some(date) {
        Some(lang.t("昨天", "Yesterday"))
    } else {
        None
    }
}

fn format_source_label(source: ExecutionSource, lang: Language) -> Option<&'static str> {
    match source {
        ExecutionSource::Query => None,
        ExecutionSource::InsertDocument => Some(lang.t("文档新增", "Doc Insert")),
        ExecutionSource::UpdateDocument => Some(lang.t("文档编辑", "Doc Update")),
        ExecutionSource::DeleteDocument => Some(lang.t("文档删除", "Doc Delete")),
        ExecutionSource::CreateCollection => Some(lang.t("新建集合", "Create Coll")),
        ExecutionSource::Mcp => Some("MCP"),
    }
}

fn format_result_meta(entry: &ExecutionLogEntry, lang: Language) -> String {
    if !entry.success {
        return lang.t("失败", "Failed").to_string();
    }
    match (entry.operation.as_str(), entry.result_count) {
        (_, Some(n)) => match lang {
            Language::Zh => format!("{n} 条"),
            Language::En => {
                if n == 1 {
                    "1 item".to_string()
                } else {
                    format!("{n} items")
                }
            }
        },
        (_, None) => lang.t("成功", "OK").to_string(),
    }
}

fn layout_truncated(
    ui: &Ui,
    text: &str,
    font_id: FontId,
    color: Color32,
    max_width: f32,
) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_string(), font_id, color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(16.0));
    ui.fonts(|f| f.layout_job(job))
}

fn render_log_body(
    ui: &mut Ui,
    state: &mut ExecutionLogWindowState,
    entries: &[ExecutionLogEntry],
    connected_ids: &HashSet<String>,
    today: NaiveDate,
    theme: ThemeMode,
    lang: Language,
) -> ExecutionLogAction {
    let mut action = ExecutionLogAction::None;
    let total_rect = ui.available_rect_before_wrap();
    let sidebar_w = 208.0_f32.min((total_rect.width() * 0.28).max(186.0));
    let main_w = (total_rect.width() - sidebar_w - 1.0).max(320.0);
    let total_h = total_rect.height().max(320.0);

    let day_counts = count_entries_by_day(entries);
    let mut all_dates: BTreeSet<NaiveDate> = day_counts.keys().copied().collect();
    all_dates.insert(today);
    if let LogDayFilter::Date(selected_d) = state.day_filter {
        all_dates.insert(selected_d);
    }

    let filtered = filter_execution_logs(
        entries,
        state.day_filter,
        state.status_filter,
        &state.search_text,
        state.sort_order,
    );

    let current_selected_idx = state
        .selected_id
        .as_deref()
        .and_then(|id| filtered.iter().position(|e| e.id == id));
    let mut selected_idx = match current_selected_idx {
        Some(idx) => Some(idx),
        None if !filtered.is_empty() => {
            let idx = match state.sort_order {
                LogSortOrder::ChronologicalAsc => filtered.len() - 1,
                LogSortOrder::NewestFirst => 0,
            };
            state.selected_id = Some(filtered[idx].id.clone());
            Some(idx)
        }
        None => None,
    };

    let text_has_focus = ui.ctx().memory(|m| m.focused().is_some());
    if !text_has_focus && !filtered.is_empty() {
        let down = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
        let up = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
        if down || up {
            let cur = selected_idx.unwrap_or(0);
            let next = if down {
                (cur + 1).min(filtered.len() - 1)
            } else {
                cur.saturating_sub(1)
            };
            if next != cur {
                selected_idx = Some(next);
                state.selected_id = Some(filtered[next].id.clone());
                state.scroll_to_selected = true;
                state.copied_entry_id = None;
                state.copied_error_id = None;
            }
        }
    }

    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            vec2(sidebar_w, total_h),
            Layout::top_down(Align::Min),
            |ui| {
                Frame::new()
                    .fill(sidebar_bg(theme))
                    .inner_margin(Margin::same(0))
                    .show(ui, |ui| {
                        ui.set_min_size(vec2(sidebar_w, total_h));
                        ui.set_max_size(vec2(sidebar_w, total_h));

                let footer_h = 38.0_f32;

                Frame::new()
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(sidebar_w - 20.0);
                        ui.spacing_mut().item_spacing.y = 6.0;

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(lang.t("按天过滤", "Filter by Day"))
                                    .small()
                                    .strong()
                                    .color(muted_text_color(theme)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let on_today = state.day_filter == LogDayFilter::Date(today);
                                if ui
                                    .add_enabled(
                                        !on_today,
                                        compact_button(lang.t("今天", "Today"), theme),
                                    )
                                    .on_hover_text(today.format("%Y-%m-%d").to_string())
                                    .clicked()
                                {
                                    state.select_day(today);
                                }
                            });
                        });

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.spacing_mut().button_padding = vec2(0.0, 0.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("◀").size(10.0).color(text_color(theme)),
                                    )
                                    .fill(input_bg(theme))
                                    .stroke(Stroke::new(1.0_f32, border_color(theme)))
                                    .corner_radius(CornerRadius::same(4))
                                    .min_size(vec2(22.0, 22.0)),
                                )
                                .on_hover_text(lang.t("前一天", "Previous day"))
                                .clicked()
                            {
                                state.step_day(-1, today);
                            }

                            let input_w = (sidebar_w - 20.0 - 52.0).max(80.0);
                            let stroke_col = if state.date_input_error {
                                error_color(theme)
                            } else {
                                border_color(theme)
                            };
                            let date_resp = Frame::new()
                                .fill(input_bg(theme))
                                .stroke(Stroke::new(1.0_f32, stroke_col))
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(Margin::symmetric(6, 3))
                                .show(ui, |ui| {
                                    ui.add(
                                        TextEdit::singleline(&mut state.date_input)
                                            .font(FontId::monospace(11.3))
                                            .frame(false)
                                            .margin(Margin::same(0))
                                            .hint_text("YYYY-MM-DD")
                                            .desired_width((input_w - 14.0).max(60.0)),
                                    )
                                })
                                .inner;

                            if date_resp.changed() {
                                state.apply_date_input_change();
                            }
                            if state.date_input_error {
                                date_resp.on_hover_text(lang.t(
                                    "请输入 YYYY-MM-DD 格式日期，例如 2026-12-24",
                                    "Enter a date as YYYY-MM-DD, e.g. 2026-12-24",
                                ));
                            }

                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("▶").size(10.0).color(text_color(theme)),
                                    )
                                    .fill(input_bg(theme))
                                    .stroke(Stroke::new(1.0_f32, border_color(theme)))
                                    .corner_radius(CornerRadius::same(4))
                                    .min_size(vec2(22.0, 22.0)),
                                )
                                .on_hover_text(lang.t("后一天", "Next day"))
                                .clicked()
                            {
                                state.step_day(1, today);
                            }
                        });
                    });

                paint_h_divider(ui, sidebar_w, theme);

                let list_h = (ui.available_height() - footer_h - 1.0).max(80.0);
                ScrollArea::vertical()
                    .id_salt("exec_log_day_sidebar_scroll")
                    .min_scrolled_height(list_h)
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        Frame::new()
                            .inner_margin(Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_width(sidebar_w - 16.0);
                                ui.spacing_mut().item_spacing.y = 2.0;

                                let all_selected = state.day_filter == LogDayFilter::All;
                                if day_sidebar_row(
                                    ui,
                                    lang.t("全部日期", "All Days"),
                                    None,
                                    entries.len(),
                                    all_selected,
                                    theme,
                                ) {
                                    state.select_all_days();
                                }

                                ui.add_space(4.0);

                                for &date in all_dates.iter().rev() {
                                    let count = day_counts.get(&date).copied().unwrap_or(0);
                                    let is_sel = state.day_filter == LogDayFilter::Date(date);
                                    let label = date.format("%Y-%m-%d").to_string();
                                    let tag = format_day_tag(date, today, lang);
                                    if day_sidebar_row(ui, &label, tag, count, is_sel, theme) {
                                        state.select_day(date);
                                    }
                                }
                            });
                    });

                paint_h_divider(ui, sidebar_w, theme);

                Frame::new()
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        let inner_w = sidebar_w - 20.0;
                        let inner_h = footer_h - 14.0;
                        let clear_target_count = match state.day_filter {
                            LogDayFilter::All => entries.len(),
                            LogDayFilter::Date(d) => day_counts.get(&d).copied().unwrap_or(0),
                        };
                        if clear_target_count == 0 {
                            state.confirm_clear = false;
                        }

                        ui.allocate_ui_with_layout(
                            vec2(inner_w, inner_h),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if state.confirm_clear {
                                if ui
                                    .add(danger_button(lang.t("确认清空", "Confirm"), theme))
                                    .clicked()
                                {
                                    state.confirm_clear = false;
                                    action = match state.day_filter {
                                        LogDayFilter::All => ExecutionLogAction::ClearAll,
                                        LogDayFilter::Date(d) => ExecutionLogAction::ClearDay(d),
                                    };
                                }
                                if ui
                                    .add(compact_button(lang.t("取消", "Cancel"), theme))
                                    .clicked()
                                {
                                    state.confirm_clear = false;
                                }
                            } else {
                                let label = match state.day_filter {
                                    LogDayFilter::All => lang.t("清空全部日志", "Clear All Logs"),
                                    LogDayFilter::Date(_) => {
                                        lang.t("清空当天日志", "Clear Day Logs")
                                    }
                                };
                                if ui
                                    .add_enabled(
                                        clear_target_count > 0,
                                        secondary_button(label, theme),
                                    )
                                    .clicked()
                                {
                                    state.confirm_clear = true;
                                }
                            }
                        });
                    });
                    });
            },
        );

        let (vsep, _) = ui.allocate_exact_size(vec2(1.0, total_h), Sense::hover());
        ui.painter().line_segment(
            [vsep.left_top(), vsep.left_bottom()],
            Stroke::new(1.0_f32, border_color(theme)),
        );

        ui.allocate_ui_with_layout(
            vec2(main_w, total_h),
            Layout::top_down(Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;

                let top_bar_h = 40.0_f32;
                Frame::new()
                    .fill(chrome_bg(theme))
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(main_w - 24.0, top_bar_h - 14.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            let search_w = (main_w - 340.0).clamp(120.0, 280.0);
                            ui.allocate_ui(vec2(search_w, 24.0), |ui| {
                                search_field(
                                    ui,
                                    &mut state.search_text,
                                    lang.t(
                                        "搜索语句、集合、库名或错误...",
                                        "Search statement, collection, error...",
                                    ),
                                    theme,
                                );
                            });

                            let status_idx = match state.status_filter {
                                LogStatusFilter::All => 0,
                                LogStatusFilter::Success => 1,
                                LogStatusFilter::Failed => 2,
                            };
                            let status_items = [
                                lang.t("全部", "All"),
                                lang.t("成功", "OK"),
                                lang.t("失败", "Failed"),
                            ];
                            if let Some(clicked) = segmented_control(
                                ui,
                                "exec_log_status_filter",
                                &status_items,
                                status_idx,
                                theme,
                            ) {
                                state.status_filter = match clicked {
                                    1 => LogStatusFilter::Success,
                                    2 => LogStatusFilter::Failed,
                                    _ => LogStatusFilter::All,
                                };
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;

                                let (sort_label, sort_tip) = match state.sort_order {
                                    LogSortOrder::ChronologicalAsc => (
                                        lang.t("时间正序 ↑", "Oldest ↑"),
                                        lang.t(
                                            "当前按执行时间从早到晚排列，点击切换为最新在前",
                                            "Chronological (oldest first) — click to reverse",
                                        ),
                                    ),
                                    LogSortOrder::NewestFirst => (
                                        lang.t("最新在前 ↓", "Newest ↓"),
                                        lang.t(
                                            "当前按最新执行置顶排列，点击切换为时间正序",
                                            "Newest first — click for chronological order",
                                        ),
                                    ),
                                };
                                if ui
                                    .add(compact_button(sort_label, theme))
                                    .on_hover_text(sort_tip)
                                    .clicked()
                                {
                                    state.sort_order = match state.sort_order {
                                        LogSortOrder::ChronologicalAsc => {
                                            LogSortOrder::NewestFirst
                                        }
                                        LogSortOrder::NewestFirst => {
                                            LogSortOrder::ChronologicalAsc
                                        }
                                    };
                                    state.scroll_to_selected = true;
                                }

                                let count_label = match lang {
                                    Language::Zh => format!("共 {} 条", filtered.len()),
                                    Language::En => {
                                        if filtered.len() == 1 {
                                            "1 entry".to_string()
                                        } else {
                                            format!("{} entries", filtered.len())
                                        }
                                    }
                                };
                                ui.label(
                                    RichText::new(count_label)
                                        .small()
                                        .color(muted_text_color(theme)),
                                );
                            });
                        });
                    });

                paint_h_divider(ui, main_w, theme);

                let top_used_h = (ui.cursor().min.y - total_rect.min.y).max(top_bar_h + 1.0);
                let remaining_h = (total_h - top_used_h).max(260.0);
                let detail_h = (remaining_h * 0.42).clamp(168.0, 300.0);
                let list_area_h = (remaining_h - detail_h - 1.0).max(120.0);

                let single_day_mode = matches!(state.day_filter, LogDayFilter::Date(_));
                let header_h = 24.0_f32;
                let time_col_w = if single_day_mode { 76.0 } else { 112.0 };
                let op_col_w = 96.0_f32;
                let target_col_w = (main_w * 0.22).clamp(120.0, 210.0);
                let meta_col_w = 108.0_f32;
                let stmt_col_w =
                    (main_w - time_col_w - op_col_w - target_col_w - meta_col_w - 28.0).max(120.0);

                Frame::new()
                    .fill(header_bar_bg(theme))
                    .inner_margin(Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(main_w - 20.0, header_h - 8.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let muted = muted_text_color(theme);
                            ui.allocate_ui(vec2(time_col_w, 16.0), |ui| {
                                ui.label(
                                    RichText::new(lang.t("执行时间", "Time"))
                                        .small()
                                        .strong()
                                        .color(muted),
                                );
                            });
                            ui.allocate_ui(vec2(op_col_w, 16.0), |ui| {
                                ui.label(
                                    RichText::new(lang.t("操作", "Operation"))
                                        .small()
                                        .strong()
                                        .color(muted),
                                );
                            });
                            ui.allocate_ui(vec2(target_col_w, 16.0), |ui| {
                                ui.label(
                                    RichText::new(lang.t("目标集合", "Target"))
                                        .small()
                                        .strong()
                                        .color(muted),
                                );
                            });
                            ui.allocate_ui(vec2(stmt_col_w, 16.0), |ui| {
                                ui.label(
                                    RichText::new(lang.t("执行语句", "Statement"))
                                        .small()
                                        .strong()
                                        .color(muted),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(lang.t("耗时 / 状态", "Duration"))
                                        .small()
                                        .strong()
                                        .color(muted),
                                );
                            });
                        });
                    });
                paint_h_divider(ui, main_w, theme);

                let rows_scroll_h = (list_area_h - header_h - 1.0).max(80.0);

                if filtered.is_empty() {
                    ui.allocate_ui_with_layout(
                        vec2(main_w, rows_scroll_h),
                        Layout::top_down(Align::Center),
                        |ui| {
                            ui.add_space((rows_scroll_h * 0.28).max(16.0));
                            if entries.is_empty() {
                                ui.label(
                                    RichText::new(lang.t(
                                        "暂无语句执行日志",
                                        "No execution logs yet",
                                    ))
                                    .strong()
                                    .color(muted_text_color(theme)),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(lang.t(
                                        "执行任意查询或文档增删改操作后，语句将按时间顺序自动记录于此",
                                        "Executed queries and document operations will appear here chronologically",
                                    ))
                                    .small()
                                    .color(muted_text_color(theme)),
                                );
                            } else if let LogDayFilter::Date(d) = state.day_filter {
                                let msg = match lang {
                                    Language::Zh => {
                                        format!("{} 暂无符合条件的执行日志", d.format("%Y-%m-%d"))
                                    }
                                    Language::En => {
                                        format!("No matching logs on {}", d.format("%Y-%m-%d"))
                                    }
                                };
                                ui.label(RichText::new(msg).color(muted_text_color(theme)));
                                ui.add_space(8.0);
                                if ui
                                    .add(secondary_button(
                                        lang.t("查看全部日期", "Show All Days"),
                                        theme,
                                    ))
                                    .clicked()
                                {
                                    state.select_all_days();
                                }
                            } else {
                                ui.label(
                                    RichText::new(lang.t(
                                        "没有匹配当前搜索或状态条件的执行日志",
                                        "No execution logs match the current filter",
                                    ))
                                    .color(muted_text_color(theme)),
                                );
                                ui.add_space(8.0);
                                if ui
                                    .add(secondary_button(
                                        lang.t("重置筛选条件", "Reset Filters"),
                                        theme,
                                    ))
                                    .clicked()
                                {
                                    state.search_text.clear();
                                    state.status_filter = LogStatusFilter::All;
                                }
                            }
                        },
                    );
                } else {
                    let mut ctx_menu_action: Option<ExecutionLogAction> = None;
                    let scroll_to_latest = std::mem::take(&mut state.scroll_to_latest);
                    let scroll_to_selected = std::mem::take(&mut state.scroll_to_selected);
                    let latest_idx = match state.sort_order {
                        LogSortOrder::ChronologicalAsc => filtered.len() - 1,
                        LogSortOrder::NewestFirst => 0,
                    };

                    const DATE_HEADER_H: f32 = 22.0;
                    const LOG_ROW_H: f32 = 28.0;
                    const OVERSCAN_Y: f32 = 56.0;

                    enum LogDisplayRow {
                        DateHeader(NaiveDate),
                        Entry(usize),
                    }

                    let mut display_rows: Vec<(f32, f32, LogDisplayRow)> =
                        Vec::with_capacity(filtered.len() + 8);
                    let mut total_content_h = 0.0_f32;
                    let mut latest_top: Option<f32> = None;
                    let mut selected_top: Option<f32> = None;
                    let mut prev_day: Option<NaiveDate> = None;

                    for (row_idx, entry) in filtered.iter().enumerate() {
                        let entry_day = entry.local_date();
                        if !single_day_mode && prev_day != Some(entry_day) {
                            display_rows.push((
                                total_content_h,
                                DATE_HEADER_H,
                                LogDisplayRow::DateHeader(entry_day),
                            ));
                            total_content_h += DATE_HEADER_H;
                            prev_day = Some(entry_day);
                        }
                        if row_idx == latest_idx {
                            latest_top = Some(total_content_h);
                        }
                        if selected_idx == Some(row_idx) {
                            selected_top = Some(total_content_h);
                        }
                        display_rows.push((
                            total_content_h,
                            LOG_ROW_H,
                            LogDisplayRow::Entry(row_idx),
                        ));
                        total_content_h += LOG_ROW_H;
                    }

                    let max_offset = (total_content_h - rows_scroll_h).max(0.0);
                    let mut scroll_area = ScrollArea::vertical()
                        .id_salt("exec_log_rows_scroll")
                        .min_scrolled_height(rows_scroll_h)
                        .max_height(rows_scroll_h)
                        .auto_shrink([false, false]);

                    if scroll_to_latest {
                        if let Some(y) = latest_top {
                            let target = match state.sort_order {
                                LogSortOrder::ChronologicalAsc => {
                                    (y + LOG_ROW_H - rows_scroll_h).clamp(0.0, max_offset)
                                }
                                LogSortOrder::NewestFirst => y.clamp(0.0, max_offset),
                            };
                            scroll_area = scroll_area.vertical_scroll_offset(target);
                        }
                    } else if scroll_to_selected {
                        if let Some(y) = selected_top {
                            let target = (y - (rows_scroll_h - LOG_ROW_H) * 0.5)
                                .clamp(0.0, max_offset);
                            scroll_area = scroll_area.vertical_scroll_offset(target);
                        }
                    }

                    scroll_area.show_viewport(ui, |ui, viewport| {
                        ui.set_width(main_w);
                        ui.spacing_mut().item_spacing.y = 0.0;

                        let vis_min = viewport.min.y - OVERSCAN_Y;
                        let vis_max = viewport.max.y + OVERSCAN_Y;
                        let mut skipped_h = 0.0_f32;

                        for &(row_top, row_h, ref kind) in &display_rows {
                            if row_top + row_h < vis_min || row_top > vis_max {
                                skipped_h += row_h;
                                continue;
                            }
                            if skipped_h > 0.0 {
                                ui.allocate_space(vec2(main_w, skipped_h));
                                skipped_h = 0.0;
                            }

                            match *kind {
                                LogDisplayRow::DateHeader(entry_day) => {
                                    render_date_group_header(
                                        ui, main_w, entry_day, today, theme, lang,
                                    );
                                }
                                LogDisplayRow::Entry(row_idx) => {
                                    let entry = filtered[row_idx];
                                    let is_selected = selected_idx == Some(row_idx);
                                    let (rect, resp) = ui
                                        .allocate_exact_size(vec2(main_w, row_h), Sense::click());

                                    if ui.is_rect_visible(rect) {
                                        let bg = if is_selected {
                                            row_selected_bg(theme)
                                        } else if resp.hovered() {
                                            row_hover_bg(theme)
                                        } else if row_idx % 2 == 1 {
                                            zebra_row_bg(theme)
                                        } else {
                                            canvas_bg(theme)
                                        };
                                        let p = ui.painter();
                                        p.rect_filled(rect, 0.0_f32, bg);
                                        p.line_segment(
                                            [
                                                pos2(rect.min.x, rect.max.y),
                                                pos2(rect.max.x, rect.max.y),
                                            ],
                                            Stroke::new(0.5_f32, gridline_color(theme)),
                                        );

                                        let primary_fg = if is_selected {
                                            selected_text_color(theme)
                                        } else {
                                            text_color(theme)
                                        };
                                        let secondary_fg = if is_selected {
                                            Color32::from_white_alpha(220)
                                        } else {
                                            muted_text_color(theme)
                                        };

                                        let mut x = rect.min.x + 10.0;
                                        let cy = rect.center().y;

                                        let dot_color = if is_selected {
                                            if entry.success {
                                                Color32::from_rgb(130, 245, 155)
                                            } else {
                                                Color32::from_rgb(255, 165, 160)
                                            }
                                        } else if entry.success {
                                            robo_green(theme)
                                        } else {
                                            error_color(theme)
                                        };
                                        p.circle_filled(pos2(x + 3.5, cy), 3.1_f32, dot_color);

                                        let local_dt = entry.local_datetime();
                                        let time_str = if single_day_mode {
                                            local_dt.format("%H:%M:%S").to_string()
                                        } else {
                                            local_dt.format("%m-%d %H:%M:%S").to_string()
                                        };
                                        let time_g = layout_truncated(
                                            ui,
                                            &time_str,
                                            FontId::monospace(11.3),
                                            secondary_fg,
                                            time_col_w - 12.0,
                                        );
                                        p.galley(
                                            pos2(x + 12.0, cy - time_g.size().y * 0.5),
                                            time_g,
                                            secondary_fg,
                                        );
                                        x += time_col_w + 6.0;

                                        let op_color = if is_selected {
                                            Color32::WHITE
                                        } else {
                                            operation_badge_color(&entry.operation, theme)
                                        };
                                        let op_bg = if is_selected {
                                            Color32::from_white_alpha(38)
                                        } else {
                                            Color32::from_rgba_unmultiplied(
                                                op_color.r(),
                                                op_color.g(),
                                                op_color.b(),
                                                match theme {
                                                    ThemeMode::Light => 22,
                                                    ThemeMode::Dark => 38,
                                                },
                                            )
                                        };
                                        let op_g = layout_truncated(
                                            ui,
                                            &entry.operation,
                                            FontId::monospace(10.6),
                                            op_color,
                                            op_col_w - 14.0,
                                        );
                                        let pill_w = (op_g.size().x + 10.0).min(op_col_w - 2.0);
                                        let pill_rect = Rect::from_min_size(
                                            pos2(x, cy - 8.5),
                                            vec2(pill_w, 17.0),
                                        );
                                        p.rect_filled(pill_rect, CornerRadius::same(4), op_bg);
                                        p.galley(
                                            pos2(
                                                pill_rect.min.x + 5.0,
                                                cy - op_g.size().y * 0.5,
                                            ),
                                            op_g,
                                            op_color,
                                        );
                                        x += op_col_w + 6.0;

                                        let target = entry.target_display();
                                        let target_g = layout_truncated(
                                            ui,
                                            &target,
                                            FontId::proportional(11.5),
                                            secondary_fg,
                                            target_col_w,
                                        );
                                        p.with_clip_rect(Rect::from_min_size(
                                            pos2(x, rect.min.y),
                                            vec2(target_col_w, row_h),
                                        ))
                                        .galley(
                                            pos2(x, cy - target_g.size().y * 0.5),
                                            target_g,
                                            secondary_fg,
                                        );
                                        x += target_col_w + 6.0;

                                        let meta_text = format!(
                                            "{} ms · {}",
                                            entry.elapsed_ms,
                                            format_result_meta(entry, lang)
                                        );
                                        let meta_fg = if !entry.success && !is_selected {
                                            error_color(theme)
                                        } else {
                                            secondary_fg
                                        };
                                        let meta_g = layout_truncated(
                                            ui,
                                            &meta_text,
                                            FontId::proportional(11.0),
                                            meta_fg,
                                            meta_col_w,
                                        );
                                        let meta_x =
                                            (rect.max.x - 10.0 - meta_g.size().x).max(x + 40.0);
                                        p.galley(
                                            pos2(meta_x, cy - meta_g.size().y * 0.5),
                                            meta_g,
                                            meta_fg,
                                        );

                                        let actual_stmt_w = (meta_x - 10.0 - x).max(40.0);
                                        let preview = entry.statement_preview(220);
                                        let stmt_g = layout_truncated(
                                            ui,
                                            &preview,
                                            FontId::monospace(11.6),
                                            primary_fg,
                                            actual_stmt_w,
                                        );
                                        p.with_clip_rect(Rect::from_min_size(
                                            pos2(x, rect.min.y),
                                            vec2(actual_stmt_w, row_h),
                                        ))
                                        .galley(
                                            pos2(x, cy - stmt_g.size().y * 0.5),
                                            stmt_g,
                                            primary_fg,
                                        );
                                    }

                                    if resp.clicked() {
                                        state.selected_id = Some(entry.id.clone());
                                        selected_idx = Some(row_idx);
                                        state.copied_entry_id = None;
                                        state.copied_error_id = None;
                                    }

                                    let is_conn_active =
                                        connected_ids.contains(&entry.connection_id);
                                    resp.context_menu(|ui| {
                                        style_context_menu(ui, theme);
                                        if ui
                                            .button(lang.t("复制执行语句", "Copy Statement"))
                                            .clicked()
                                        {
                                            ui.ctx().copy_text(entry.statement.clone());
                                            state.copied_entry_id = Some(entry.id.clone());
                                            ui.close_menu();
                                        }
                                        if let Some(err) = &entry.error {
                                            if ui
                                                .button(lang.t("复制错误信息", "Copy Error"))
                                                .clicked()
                                            {
                                                ui.ctx().copy_text(err.clone());
                                                state.copied_error_id = Some(entry.id.clone());
                                                ui.close_menu();
                                            }
                                        }
                                        ui.separator();
                                        let load_btn = ui.add_enabled(
                                            is_conn_active,
                                            egui::Button::new(lang.t(
                                                "载入到查询栏",
                                                "Load into Query Editor",
                                            )),
                                        );
                                        if load_btn.clicked() {
                                            ctx_menu_action =
                                                Some(ExecutionLogAction::OpenInQueryTab {
                                                    connection_id: entry.connection_id.clone(),
                                                    database: entry.database.clone(),
                                                    collection: entry.collection.clone(),
                                                    statement: entry.statement.clone(),
                                                });
                                            ui.close_menu();
                                        }
                                    });
                                }
                            }
                        }

                        if skipped_h > 0.0 {
                            ui.allocate_space(vec2(main_w, skipped_h));
                        }
                    });

                    if let Some(act) = ctx_menu_action {
                        action = act;
                    }
                }

                paint_h_divider(ui, main_w, theme);

                let selected_entry = selected_idx.and_then(|i| filtered.get(i).copied());
                let detail_action = render_detail_pane(
                    ui,
                    main_w,
                    detail_h,
                    selected_entry,
                    connected_ids,
                    state,
                    theme,
                    lang,
                );
                if matches!(action, ExecutionLogAction::None) {
                    action = detail_action;
                }
            },
        );
    });

    action
}

fn day_sidebar_row(
    ui: &mut Ui,
    label: &str,
    tag: Option<&str>,
    count: usize,
    selected: bool,
    theme: ThemeMode,
) -> bool {
    let w = ui.available_width();
    let h = 26.0_f32;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if selected {
            p.rect_filled(rect, CornerRadius::same(6), row_selected_bg(theme));
        } else if resp.hovered() {
            p.rect_filled(rect, CornerRadius::same(6), hover_overlay(theme));
        }

        let fg = if selected {
            selected_text_color(theme)
        } else {
            text_color(theme)
        };
        let muted = if selected {
            Color32::from_white_alpha(215)
        } else {
            muted_text_color(theme)
        };

        let cy = rect.center().y;
        let label_g = p.layout_no_wrap(label.to_string(), FontId::proportional(12.0), fg);
        let label_x = rect.min.x + 8.0;
        p.galley(pos2(label_x, cy - label_g.size().y * 0.5), label_g.clone(), fg);

        if let Some(tag_text) = tag {
            let tag_x = label_x + label_g.size().x + 5.0;
            let tag_g = p.layout_no_wrap(tag_text.to_string(), FontId::proportional(10.2), muted);
            let badge_r = Rect::from_min_size(
                pos2(tag_x, cy - 7.5),
                vec2(tag_g.size().x + 8.0, 15.0),
            );
            let badge_bg = if selected {
                Color32::from_white_alpha(40)
            } else {
                subtle_surface(theme)
            };
            p.rect_filled(badge_r, CornerRadius::same(4), badge_bg);
            p.galley(
                pos2(badge_r.min.x + 4.0, cy - tag_g.size().y * 0.5),
                tag_g,
                muted,
            );
        }

        let count_str = count.to_string();
        let count_g = p.layout_no_wrap(count_str, FontId::monospace(10.8), muted);
        p.galley(
            pos2(rect.max.x - 8.0 - count_g.size().x, cy - count_g.size().y * 0.5),
            count_g,
            muted,
        );
    }

    resp.clicked()
}

fn render_date_group_header(
    ui: &mut Ui,
    width: f32,
    date: NaiveDate,
    today: NaiveDate,
    theme: ThemeMode,
    lang: Language,
) {
    let h = 22.0_f32;
    let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, 0.0_f32, header_bar_bg(theme));
        p.line_segment(
            [pos2(rect.min.x, rect.max.y), pos2(rect.max.x, rect.max.y)],
            Stroke::new(1.0_f32, border_color(theme)),
        );
        let text = match format_day_tag(date, today, lang) {
            Some(tag) => format!("{}  ·  {}", date.format("%Y-%m-%d"), tag),
            None => date.format("%Y-%m-%d").to_string(),
        };
        p.text(
            pos2(rect.min.x + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(11.0),
            muted_text_color(theme),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_detail_pane(
    ui: &mut Ui,
    width: f32,
    height: f32,
    selected: Option<&ExecutionLogEntry>,
    connected_ids: &HashSet<String>,
    state: &mut ExecutionLogWindowState,
    theme: ThemeMode,
    lang: Language,
) -> ExecutionLogAction {
    let mut action = ExecutionLogAction::None;

    let Some(entry) = selected else {
        Frame::new()
            .fill(chrome_bg(theme))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_size(vec2(width - 28.0, (height - 28.0).max(60.0)));
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(lang.t(
                            "选中一条执行日志查看完整语句与详情",
                            "Select a log entry to inspect the full statement",
                        ))
                        .small()
                        .color(muted_text_color(theme)),
                    );
                });
            });
        return action;
    };

    let header_h = 38.0_f32;
    Frame::new()
        .fill(chrome_bg(theme))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                vec2(width - 24.0, header_h - 12.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    let is_copied = state.copied_entry_id.as_deref() == Some(entry.id.as_str());
                    let copy_label = if is_copied {
                        lang.t("✓ 已复制", "✓ Copied")
                    } else {
                        lang.t("复制语句", "Copy")
                    };
                    if ui.add(primary_button(copy_label, theme)).clicked() {
                        ui.ctx().copy_text(entry.statement.clone());
                        state.copied_entry_id = Some(entry.id.clone());
                    }

                    let conn_active = connected_ids.contains(&entry.connection_id);
                    let load_btn = ui
                        .add_enabled(
                            conn_active,
                            secondary_button(lang.t("载入查询栏", "Load to Query"), theme),
                        )
                        .on_disabled_hover_text(lang.t(
                            "该日志对应的连接当前未打开",
                            "The connection for this entry is not currently open",
                        ));
                    if load_btn.clicked() {
                        action = ExecutionLogAction::OpenInQueryTab {
                            connection_id: entry.connection_id.clone(),
                            database: entry.database.clone(),
                            collection: entry.collection.clone(),
                            statement: entry.statement.clone(),
                        };
                    }

                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                        ui.spacing_mut().item_spacing.x = 6.0;

                        let (status_text, status_col) = if entry.success {
                            (lang.t("✓ 成功", "✓ OK"), success_color(theme))
                        } else {
                            (lang.t("✕ 失败", "✕ Failed"), error_color(theme))
                        };
                        let status_bg = Color32::from_rgba_unmultiplied(
                            status_col.r(),
                            status_col.g(),
                            status_col.b(),
                            match theme {
                                ThemeMode::Light => 22,
                                ThemeMode::Dark => 38,
                            },
                        );
                        pill_badge(ui, status_text, status_bg, status_col);

                        let ts = entry
                            .local_datetime()
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string();
                        ui.label(
                            RichText::new(ts)
                                .monospace()
                                .size(11.3)
                                .color(muted_text_color(theme)),
                        );

                        if let Some(src_label) = format_source_label(entry.source, lang) {
                            pill_badge(
                                ui,
                                src_label,
                                subtle_surface(theme),
                                muted_text_color(theme),
                            );
                        }

                        let target = entry.target_display();
                        if !target.is_empty() {
                            let accent = accent_color(theme);
                            let badge_bg = Color32::from_rgba_unmultiplied(
                                accent.r(),
                                accent.g(),
                                accent.b(),
                                match theme {
                                    ThemeMode::Light => 20,
                                    ThemeMode::Dark => 34,
                                },
                            );
                            pill_badge(ui, &target, badge_bg, accent);
                        }

                        let meta = format!(
                            "{} ms · {}",
                            entry.elapsed_ms,
                            format_result_meta(entry, lang)
                        );
                        ui.label(
                            RichText::new(meta)
                                .small()
                                .color(muted_text_color(theme)),
                        );
                    });
                },
            );
        });

    paint_h_divider(ui, width, theme);

    let body_h = (height - header_h - 1.0).max(80.0);
    let err_box_h = if entry.error.is_some() { 84.0 } else { 0.0 };
    let code_box_h = (body_h - err_box_h - if entry.error.is_some() { 30.0 } else { 20.0 }).max(44.0);

    Frame::new()
        .fill(canvas_bg(theme))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_size(vec2(width - 24.0, (body_h - 16.0).max(60.0)));
            ui.spacing_mut().item_spacing.y = 8.0;

            Frame::new()
                .fill(input_bg(theme))
                .stroke(Stroke::new(1.0_f32, border_color(theme)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    let stmt_h = (code_box_h - 16.0).max(36.0);
                    ui.set_width((width - 46.0).max(120.0));
                    ui.set_min_height(stmt_h);
                    ui.set_max_height(stmt_h);
                    ScrollArea::vertical()
                        .id_salt(("exec_log_detail_stmt", &entry.id))
                        .min_scrolled_height(0.0)
                        .max_height(stmt_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let avail_w = ui.available_width();
                            let mut stmt_ref = entry.statement.as_str();
                            let mut layouter =
                                |ui: &Ui, text: &str, wrap_width: f32| {
                                    let job = highlight_mongo_shell(
                                        text,
                                        FontId::monospace(12.2),
                                        wrap_width,
                                        theme,
                                        None,
                                    );
                                    ui.fonts(|f| f.layout_job(job))
                                };
                            ui.add(
                                TextEdit::multiline(&mut stmt_ref)
                                    .font(FontId::monospace(12.2))
                                    .frame(false)
                                    .desired_width(avail_w)
                                    .layouter(&mut layouter),
                            );
                        });
                });

            if let Some(err) = &entry.error {
                alert_frame(error_color(theme), theme)
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width((width - 46.0).max(120.0));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(lang.t("执行错误：", "Error:"))
                                    .small()
                                    .strong()
                                    .color(error_color(theme)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let err_copied = state.copied_error_id.as_deref()
                                    == Some(entry.id.as_str());
                                let label = if err_copied {
                                    lang.t("✓ 已复制错误", "✓ Error Copied")
                                } else {
                                    lang.t("复制错误", "Copy Error")
                                };
                                if ui.add(compact_button(label, theme)).clicked() {
                                    ui.ctx().copy_text(err.clone());
                                    state.copied_error_id = Some(entry.id.clone());
                                }
                            });
                        });
                        ScrollArea::vertical()
                            .id_salt(("exec_log_detail_err", &entry.id))
                            .min_scrolled_height(0.0)
                            .max_height(32.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let mut err_ref = err.as_str();
                                ui.add(
                                    TextEdit::multiline(&mut err_ref)
                                        .font(FontId::monospace(11.4))
                                        .text_color(error_color(theme))
                                        .frame(false)
                                        .desired_width(ui.available_width()),
                                );
                            });
                    });
            }
        });

    action
}

fn paint_h_divider(ui: &mut Ui, width: f32, theme: ThemeMode) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().line_segment(
        [pos2(rect.min.x, rect.center().y), pos2(rect.max.x, rect.center().y)],
        Stroke::new(1.0_f32, border_color(theme)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use egui::{OutputCommand, PointerButton};

    #[allow(clippy::too_many_arguments)]
    fn make_entry(
        y: i32,
        m: u32,
        d: u32,
        hh: u32,
        mm: u32,
        ss: u32,
        seq: u64,
        op: &str,
        stmt: &str,
        success: bool,
        error: Option<&str>,
    ) -> ExecutionLogEntry {
        let dt = Local
            .with_ymd_and_hms(y, m, d, hh, mm, ss)
            .earliest()
            .unwrap()
            .with_timezone(&chrono::Utc);
        let mut entry = ExecutionLogEntry::new(
            dt,
            "conn-1".into(),
            "local".into(),
            "shop".into(),
            "orders".into(),
            op.into(),
            ExecutionSource::Query,
            stmt.into(),
            success,
            15,
            if success { Some(3) } else { None },
            error.map(|s| s.to_string()),
        );
        entry.seq = seq;
        entry
    }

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
    fn filters_by_day_status_search_and_orders_chronologically() {
        let e_day1_a = make_entry(
            2026,
            12,
            23,
            9,
            0,
            0,
            1,
            "find",
            "db.orders.find({ status: 'paid' })",
            true,
            None,
        );
        let e_day1_b = make_entry(
            2026,
            12,
            23,
            14,
            30,
            0,
            2,
            "deleteOne",
            "db.orders.deleteOne({ _id: 9 })",
            false,
            Some("not authorized"),
        );
        let e_day2_a = make_entry(
            2026,
            12,
            24,
            10,
            15,
            0,
            3,
            "aggregate",
            "db.orders.aggregate([{ $limit: 5 }])",
            true,
            None,
        );

        let entries = vec![e_day2_a.clone(), e_day1_b.clone(), e_day1_a.clone()];

        let all_asc = filter_execution_logs(
            &entries,
            LogDayFilter::All,
            LogStatusFilter::All,
            "",
            LogSortOrder::ChronologicalAsc,
        );
        let ids: Vec<&str> = all_asc.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![e_day1_a.id.as_str(), e_day1_b.id.as_str(), e_day2_a.id.as_str()]
        );

        let d23 = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
        let only_d23 = filter_execution_logs(
            &entries,
            LogDayFilter::Date(d23),
            LogStatusFilter::All,
            "",
            LogSortOrder::ChronologicalAsc,
        );
        assert_eq!(only_d23.len(), 2);
        assert_eq!(only_d23[0].id, e_day1_a.id);
        assert_eq!(only_d23[1].id, e_day1_b.id);

        let failed = filter_execution_logs(
            &entries,
            LogDayFilter::Date(d23),
            LogStatusFilter::Failed,
            "authorized",
            LogSortOrder::ChronologicalAsc,
        );
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].id, e_day1_b.id);
    }

    #[test]
    fn headless_window_filters_by_day_copies_statement_and_loads_to_query() {
        let ctx = egui::Context::default();
        let icon = Arc::new(IconData {
            rgba: vec![0, 0, 0, 255],
            width: 1,
            height: 1,
        });
        let entries = vec![
            make_entry(
                2026,
                12,
                23,
                9,
                0,
                0,
                1,
                "find",
                "db.orders.find({ day: 23 })",
                true,
                None,
            ),
            make_entry(
                2026,
                12,
                24,
                11,
                20,
                0,
                2,
                "find",
                "db.orders.find({ day: 24 })",
                true,
                None,
            ),
        ];
        let mut connected = HashSet::new();
        connected.insert("conn-1".to_string());

        let mut state = ExecutionLogWindowState::default();
        state.open_or_focus();

        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1100.0, 720.0));
        let run_frame = |ctx: &egui::Context,
                         state: &mut ExecutionLogWindowState,
                         events: Vec<egui::Event>,
                         time: f64| {
            let mut action = ExecutionLogAction::None;
            let out = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    action = render_execution_log_window(
                        ctx,
                        state,
                        &entries,
                        &connected,
                        &icon,
                        ThemeMode::Light,
                        ThemePreference::Light,
                        Language::Zh,
                    );
                },
            );
            (out, action)
        };

        let _ = run_frame(&ctx, &mut state, vec![], 0.1);
        let (out1, _) = run_frame(&ctx, &mut state, vec![], 0.2);

        let d23_rect =
            find_text_rect(&out1.shapes, "2026-12-23").expect("2026-12-23 should render in day list");
        let click_d23 = d23_rect.center();
        let _ = run_frame(
            &ctx,
            &mut state,
            vec![
                egui::Event::PointerMoved(click_d23),
                egui::Event::PointerButton {
                    pos: click_d23,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: click_d23,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            0.4,
        );
        assert_eq!(
            state.day_filter,
            LogDayFilter::Date(NaiveDate::from_ymd_opt(2026, 12, 23).unwrap())
        );

        let (out2, _) = run_frame(&ctx, &mut state, vec![], 0.6);
        let copy_rect =
            find_text_rect(&out2.shapes, "复制语句").expect("copy statement button should render");
        let click_copy = copy_rect.center();
        let (out3, _) = run_frame(
            &ctx,
            &mut state,
            vec![
                egui::Event::PointerMoved(click_copy),
                egui::Event::PointerButton {
                    pos: click_copy,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: click_copy,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            0.8,
        );
        let copied: Vec<&str> = out3
            .platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                OutputCommand::CopyText(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(copied, vec!["db.orders.find({ day: 23 })"]);

        let load_rect =
            find_text_rect(&out3.shapes, "载入查询栏").expect("load into query bar button should render");
        let click_load = load_rect.center();
        let (_, act) = run_frame(
            &ctx,
            &mut state,
            vec![
                egui::Event::PointerMoved(click_load),
                egui::Event::PointerButton {
                    pos: click_load,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: click_load,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            1.0,
        );
        assert_eq!(
            act,
            ExecutionLogAction::OpenInQueryTab {
                connection_id: "conn-1".into(),
                database: "shop".into(),
                collection: "orders".into(),
                statement: "db.orders.find({ day: 23 })".into(),
            }
        );
    }

    #[test]
    fn day_stepper_sort_toggle_and_minimum_size_layout_stay_within_bounds() {
        let ctx = egui::Context::default();
        let icon = Arc::new(IconData {
            rgba: vec![0, 0, 0, 255],
            width: 1,
            height: 1,
        });
        let entries = vec![
            make_entry(
                2026,
                12,
                23,
                9,
                0,
                0,
                1,
                "find",
                "db.orders.find({ a: 1 })",
                true,
                None,
            ),
            make_entry(
                2026,
                12,
                24,
                11,
                20,
                0,
                2,
                "updateOne",
                "db.orders.updateOne({ _id: 1 }, { $set: { paid: true } })",
                false,
                Some("write error: duplicate key"),
            ),
        ];
        let connected = HashSet::new();
        let mut state = ExecutionLogWindowState::default();
        state.open_or_focus();

        let today = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        state.step_day(-1, today);
        assert_eq!(state.day_filter, LogDayFilter::Date(today));
        state.step_day(-1, today);
        assert_eq!(
            state.day_filter,
            LogDayFilter::Date(NaiveDate::from_ymd_opt(2026, 12, 23).unwrap())
        );
        state.step_day(1, today);
        assert_eq!(state.day_filter, LogDayFilter::Date(today));
        assert_eq!(state.date_input, "2026-12-24");

        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 500.0));
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let _ = render_execution_log_window(
                    ctx,
                    &mut state,
                    &entries,
                    &connected,
                    &icon,
                    ThemeMode::Dark,
                    ThemePreference::Dark,
                    Language::En,
                );
            },
        );
        let out = ctx.run(
            egui::RawInput {
                time: Some(0.2),
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let _ = render_execution_log_window(
                    ctx,
                    &mut state,
                    &entries,
                    &connected,
                    &icon,
                    ThemeMode::Dark,
                    ThemePreference::Dark,
                    Language::En,
                );
            },
        );

        let copy_rect = find_text_rect(&out.shapes, "Copy").expect("Copy button must be visible");
        let load_rect =
            find_text_rect(&out.shapes, "Load to Query").expect("Load to Query must be visible");
        let sort_rect =
            find_text_rect(&out.shapes, "Oldest ↑").expect("Oldest ↑ sort toggle must be visible");
        let err_copy_rect =
            find_text_rect(&out.shapes, "Copy Error").expect("Copy Error button must be visible");

        for (name, r) in [
            ("Copy", copy_rect),
            ("Load to Query", load_rect),
            ("Oldest ↑", sort_rect),
            ("Copy Error", err_copy_rect),
        ] {
            assert!(
                r.min.x >= 0.0 && r.max.x <= screen.max.x && r.min.y >= 0.0 && r.max.y <= screen.max.y,
                "{name} button overflowed screen bounds: {r:?} vs {screen:?}"
            );
        }
    }

    #[test]
    fn editing_date_input_always_resets_confirm_clear() {
        let mut state = ExecutionLogWindowState::default();
        let d = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        state.select_day(d);
        state.confirm_clear = true;

        state.date_input.clear();
        state.apply_date_input_change();
        assert_eq!(state.day_filter, LogDayFilter::All);
        assert!(!state.date_input_error);
        assert!(!state.confirm_clear);

        state.select_day(d);
        state.confirm_clear = true;
        state.date_input = "2026-99-99".to_string();
        state.apply_date_input_change();
        assert!(state.date_input_error);
        assert!(!state.confirm_clear);
    }
}

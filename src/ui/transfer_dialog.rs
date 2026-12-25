use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use egui::{pos2, vec2, Align, Frame, Layout, Margin, RichText, Stroke, TextEdit, Ui, Window};

use crate::config::ThemeMode;
use crate::file_dialog::{default_export_dir, pick_open_file, pick_save_file, reveal_in_file_manager};
use crate::i18n::Language;
use crate::mongo::transfer::{
    ConflictMode, ExportFormat, ExportOptions, ExportReport, ImportFormat, ImportOptions,
    ImportReport, TransferProgress,
};
use crate::ui::theme::{
    accent_color, alert_frame, border_color, card_frame, danger_button, error_color, modal_title,
    muted_text_color, pill_badge, primary_button, render_modal_backdrop, secondary_button,
    segmented_control, success_color, text_color, warning_color,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransferMode {
    #[default]
    Export,
    Import,
}

pub struct TransferDialogState {
    pub open: bool,
    pub mode: TransferMode,
    pub connection_id: String,
    pub connection_name: String,
    pub database: String,
    pub collection: String,

    pub file_path: String,
    pub export_format: ExportFormat,
    pub pretty_json: bool,
    pub canonical_extjson: bool,
    pub filter_json: String,
    pub limit_text: String,

    pub import_format: ImportFormat,
    pub conflict_mode: ConflictMode,
    pub csv_infer_types: bool,

    pub is_running: bool,
    pub active_req_id: u64,
    pub cancel_flag: Option<Arc<AtomicBool>>,
    pub progress: TransferProgress,
    pub export_report: Option<ExportReport>,
    pub import_report: Option<ImportReport>,
    pub error: Option<String>,
    pub confirmed_overwrite_path: Option<PathBuf>,
    pub pending_overwrite_confirm: bool,
}

impl Default for TransferDialogState {
    fn default() -> Self {
        Self {
            open: false,
            mode: TransferMode::Export,
            connection_id: String::new(),
            connection_name: String::new(),
            database: String::new(),
            collection: String::new(),
            file_path: String::new(),
            export_format: ExportFormat::Json,
            pretty_json: true,
            canonical_extjson: false,
            filter_json: "{}".to_string(),
            limit_text: String::new(),
            import_format: ImportFormat::Auto,
            conflict_mode: ConflictMode::SkipDuplicates,
            csv_infer_types: true,
            is_running: false,
            active_req_id: 0,
            cancel_flag: None,
            progress: TransferProgress::default(),
            export_report: None,
            import_report: None,
            error: None,
            confirmed_overwrite_path: None,
            pending_overwrite_confirm: false,
        }
    }
}

impl TransferDialogState {
    pub fn open_export(
        &mut self,
        connection_id: String,
        connection_name: String,
        database: String,
        collection: String,
    ) {
        self.cancel_active();
        self.open = true;
        self.mode = TransferMode::Export;
        self.connection_id = connection_id;
        self.connection_name = connection_name;
        self.database = database;
        self.collection = collection.clone();
        self.export_format = ExportFormat::Json;
        self.pretty_json = true;
        self.canonical_extjson = false;
        self.filter_json = "{}".to_string();
        self.limit_text.clear();

        let safe_name = sanitize_filename(&collection);
        let default_path = default_export_dir()
            .join(format!("{safe_name}.{}", self.export_format.extension()));
        self.file_path = default_path.display().to_string();

        self.is_running = false;
        self.active_req_id = 0;
        self.cancel_flag = None;
        self.progress = TransferProgress::default();
        self.export_report = None;
        self.import_report = None;
        self.error = None;
        self.confirmed_overwrite_path = None;
        self.pending_overwrite_confirm = false;
    }

    pub fn open_import(
        &mut self,
        connection_id: String,
        connection_name: String,
        database: String,
        collection: String,
    ) {
        self.cancel_active();
        self.open = true;
        self.mode = TransferMode::Import;
        self.connection_id = connection_id;
        self.connection_name = connection_name;
        self.database = database;
        self.collection = collection;
        self.import_format = ImportFormat::Auto;
        self.conflict_mode = ConflictMode::SkipDuplicates;
        self.csv_infer_types = true;
        self.file_path.clear();

        self.is_running = false;
        self.active_req_id = 0;
        self.cancel_flag = None;
        self.progress = TransferProgress::default();
        self.export_report = None;
        self.import_report = None;
        self.error = None;
        self.confirmed_overwrite_path = None;
        self.pending_overwrite_confirm = false;
    }

    pub fn cancel_active(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

pub enum TransferDialogAction {
    None,
    StartExport(ExportOptions),
    StartImport(ImportOptions),
    CancelRunning,
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if cleaned.trim().is_empty() {
        "collection".to_string()
    } else {
        cleaned
    }
}

fn replace_known_extension(path_str: &str, new_ext: &str) -> String {
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let path = Path::new(trimmed);
    let known = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "json" | "jsonl" | "ndjson" | "csv"));
    if known {
        path.with_extension(new_ext).display().to_string()
    } else {
        trimmed.to_string()
    }
}

fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn render_transfer_dialog(
    ctx: &egui::Context,
    state: &mut TransferDialogState,
    backgrounded: bool,
    theme: ThemeMode,
    lang: Language,
) -> TransferDialogAction {
    if !state.open {
        return TransferDialogAction::None;
    }

    if !backgrounded {
        render_modal_backdrop(ctx, "transfer_dialog_backdrop", theme);
    }

    let title = match state.mode {
        TransferMode::Export => lang.t("导出集合数据", "Export Collection"),
        TransferMode::Import => lang.t("导入集合数据", "Import into Collection"),
    };

    let screen = ctx.screen_rect();
    let min_w = 460.0_f32;
    let default_w = (screen.width() - 96.0).clamp(min_w, 540.0);
    let default_h = match state.mode {
        TransferMode::Export => 380.0_f32,
        TransferMode::Import => 355.0_f32,
    };
    let default_pos = pos2(
        (screen.center().x - default_w * 0.5).max(screen.min.x + 12.0),
        (screen.center().y - default_h * 0.5).max(screen.min.y + 12.0),
    );

    let mut action = TransferDialogAction::None;
    let mut window_open = true;

    Window::new(modal_title(title))
        .id(egui::Id::new("rumo_transfer_modal"))
        .open(&mut window_open)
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
        .min_size([min_w, 300.0])
        .max_size([
            (screen.width() - 24.0).max(min_w),
            (screen.height() - 24.0).max(320.0),
        ])
        .show(ctx, |ui| {
            if backgrounded {
                ui.disable();
            }
            ui.horizontal(|ui| {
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
                let target_label = format!(
                    "{}  ›  {}.{}",
                    state.connection_name, state.database, state.collection
                );
                pill_badge(ui, &target_label, badge_bg, accent);
            });

            ui.add_space(10.0);

            match state.mode {
                TransferMode::Export => render_export_form(ui, state, theme, lang),
                TransferMode::Import => render_import_form(ui, state, theme, lang),
            }

            if state.is_running {
                ui.add_space(10.0);
                card_frame(theme).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(13.0));
                        ui.add_space(4.0);
                        let msg = match (state.mode, lang) {
                            (TransferMode::Export, Language::Zh) => {
                                format!("正在导出… 已处理 {} 条文档", state.progress.processed)
                            }
                            (TransferMode::Export, Language::En) => {
                                format!("Exporting… {} documents processed", state.progress.processed)
                            }
                            (TransferMode::Import, Language::Zh) => {
                                if state.progress.failed > 0 {
                                    format!(
                                        "正在导入… 已处理 {} 条（新增 {} · 更新 {} · 跳过 {} · 失败 {}）",
                                        state.progress.processed,
                                        state.progress.inserted,
                                        state.progress.updated,
                                        state.progress.skipped,
                                        state.progress.failed,
                                    )
                                } else {
                                    format!(
                                        "正在导入… 已处理 {} 条（新增 {} · 更新 {} · 跳过 {}）",
                                        state.progress.processed,
                                        state.progress.inserted,
                                        state.progress.updated,
                                        state.progress.skipped,
                                    )
                                }
                            }
                            (TransferMode::Import, Language::En) => {
                                if state.progress.failed > 0 {
                                    format!(
                                        "Importing… {} read ({} inserted · {} updated · {} skipped · {} failed)",
                                        state.progress.processed,
                                        state.progress.inserted,
                                        state.progress.updated,
                                        state.progress.skipped,
                                        state.progress.failed,
                                    )
                                } else {
                                    format!(
                                        "Importing… {} read ({} inserted · {} updated · {} skipped)",
                                        state.progress.processed,
                                        state.progress.inserted,
                                        state.progress.updated,
                                        state.progress.skipped,
                                    )
                                }
                            }
                        };
                        ui.label(RichText::new(msg).small().color(text_color(theme)));
                    });
                });
            } else if let Some(report) = state.export_report.clone() {
                ui.add_space(10.0);
                alert_frame(success_color(theme), theme).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let summary = match (report.cancelled, lang) {
                            (false, Language::Zh) => format!(
                                "导出完成：共 {} 条文档 · {} · {} ms",
                                report.exported_count,
                                format_file_size(report.bytes_written),
                                report.elapsed_ms
                            ),
                            (false, Language::En) => format!(
                                "Export complete: {} docs · {} · {} ms",
                                report.exported_count,
                                format_file_size(report.bytes_written),
                                report.elapsed_ms
                            ),
                            (true, Language::Zh) => format!(
                                "已中止导出：已写入 {} 条文档 · {}",
                                report.exported_count,
                                format_file_size(report.bytes_written)
                            ),
                            (true, Language::En) => format!(
                                "Export cancelled: {} docs written · {}",
                                report.exported_count,
                                format_file_size(report.bytes_written)
                            ),
                        };
                        ui.label(RichText::new(summary).small().color(success_color(theme)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let reveal_lbl = if cfg!(target_os = "macos") {
                                lang.t("在访达中显示", "Reveal in Finder")
                            } else {
                                lang.t("打开文件夹", "Show in Folder")
                            };
                            if ui.add(secondary_button(reveal_lbl, theme)).clicked() {
                                reveal_in_file_manager(&report.file_path);
                            }
                        });
                    });
                });
            } else if let Some(report) = &state.import_report {
                ui.add_space(10.0);
                let tone = if report.failed > 0 {
                    error_color(theme)
                } else {
                    success_color(theme)
                };
                alert_frame(tone, theme).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let summary = match (report.cancelled, lang) {
                        (false, Language::Zh) => format!(
                            "导入完成：读取 {} 条 · 新增 {} · 更新 {} · 跳过重复 {} · 失败 {}（{} ms）",
                            report.total_read,
                            report.inserted,
                            report.updated,
                            report.skipped_duplicates,
                            report.failed,
                            report.elapsed_ms,
                        ),
                        (false, Language::En) => format!(
                            "Import complete: {} read · {} inserted · {} updated · {} skipped · {} failed ({} ms)",
                            report.total_read,
                            report.inserted,
                            report.updated,
                            report.skipped_duplicates,
                            report.failed,
                            report.elapsed_ms,
                        ),
                        (true, Language::Zh) => format!(
                            "已中止导入：已处理 {} 条 · 新增 {} · 更新 {} · 跳过 {}",
                            report.total_read,
                            report.inserted,
                            report.updated,
                            report.skipped_duplicates,
                        ),
                        (true, Language::En) => format!(
                            "Import cancelled: {} read · {} inserted · {} updated · {} skipped",
                            report.total_read,
                            report.inserted,
                            report.updated,
                            report.skipped_duplicates,
                        ),
                    };
                    ui.add(egui::Label::new(RichText::new(summary).small().color(tone)).wrap());
                    if let Some(first_err) = &report.first_error {
                        ui.add_space(3.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(first_err).small().color(error_color(theme)),
                            )
                            .wrap(),
                        );
                    }
                });
            }

            if state.pending_overwrite_confirm && !state.is_running {
                ui.add_space(10.0);
                alert_frame(warning_color(theme), theme).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(lang.t(
                                "目标文件已存在，确定覆盖写入？",
                                "Target file already exists. Overwrite it?",
                            ))
                            .small()
                            .color(warning_color(theme)),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if ui
                                .add(danger_button(lang.t("确认覆盖", "Overwrite"), theme))
                                .clicked()
                            {
                                state.pending_overwrite_confirm = false;
                                match build_transfer_action(state, lang) {
                                    Ok(act) => {
                                        if let TransferDialogAction::StartExport(ref opts) = act {
                                            state.confirmed_overwrite_path =
                                                Some(opts.file_path.clone());
                                        }
                                        state.error = None;
                                        state.export_report = None;
                                        state.import_report = None;
                                        action = act;
                                    }
                                    Err(msg) => state.error = Some(msg),
                                }
                            }
                            if ui
                                .add(secondary_button(lang.t("取消", "Cancel"), theme))
                                .clicked()
                            {
                                state.pending_overwrite_confirm = false;
                            }
                        });
                    });
                });
            }

            if let Some(err) = &state.error {
                ui.add_space(10.0);
                alert_frame(error_color(theme), theme).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(RichText::new(err).small().color(error_color(theme)))
                            .wrap(),
                    );
                });
            }

            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let extra = (ui.available_height() - 34.0).max(12.0);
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

                        if state.is_running {
                            if ui
                                .add(danger_button(lang.t("停止", "Stop"), theme))
                                .clicked()
                            {
                                action = TransferDialogAction::CancelRunning;
                            }
                        } else {
                            let start_label = match state.mode {
                                TransferMode::Export => lang.t("开始导出", "Export"),
                                TransferMode::Import => lang.t("开始导入", "Import"),
                            };
                            let can_start = !state.file_path.trim().is_empty();
                            if ui
                                .add_enabled(can_start, primary_button(start_label, theme))
                                .clicked()
                            {
                                match build_transfer_action(state, lang) {
                                    Ok(TransferDialogAction::StartExport(opts))
                                        if needs_overwrite_confirm(state, &opts.file_path) =>
                                    {
                                        state.error = None;
                                        state.pending_overwrite_confirm = true;
                                    }
                                    Ok(act) => {
                                        state.pending_overwrite_confirm = false;
                                        state.error = None;
                                        state.export_report = None;
                                        state.import_report = None;
                                        action = act;
                                    }
                                    Err(msg) => {
                                        state.pending_overwrite_confirm = false;
                                        state.error = Some(msg);
                                    }
                                }
                            }

                            let close_label = if state.export_report.is_some()
                                || state.import_report.is_some()
                            {
                                lang.t("完成", "Done")
                            } else {
                                lang.t("取消 (Esc)", "Cancel (Esc)")
                            };
                            if ui.add(secondary_button(close_label, theme)).clicked() {
                                state.open = false;
                            }
                        }
                    },
                );
            });
        });

    if !backgrounded && !window_open {
        if state.is_running {
            action = TransferDialogAction::CancelRunning;
        } else {
            state.open = false;
        }
    }

    action
}

fn form_row(ui: &mut Ui, label: &str, theme: ThemeMode, body: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(92.0, 22.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(RichText::new(label).small().color(muted_text_color(theme)));
            },
        );
        body(ui);
    });
}

fn render_export_form(
    ui: &mut Ui,
    state: &mut TransferDialogState,
    theme: ThemeMode,
    lang: Language,
) {
    let enabled = !state.is_running;

    ui.add_enabled_ui(enabled, |ui| {
        form_row(ui, lang.t("导出格式", "Format"), theme, |ui| {
            let items = ["JSON", "JSONL", "CSV"];
            if let Some(idx) = segmented_control(
                ui,
                "export_format_seg",
                &items,
                state.export_format.to_index(),
                theme,
            ) {
                state.export_format = ExportFormat::from_index(idx);
                let next_path =
                    replace_known_extension(&state.file_path, state.export_format.extension());
                if next_path != state.file_path {
                    state.file_path = next_path;
                    state.confirmed_overwrite_path = None;
                    state.pending_overwrite_confirm = false;
                }
            }
        });

        ui.add_space(6.0);
        form_row(ui, lang.t("保存路径", "Output File"), theme, |ui| {
            let btn_w = 88.0;
            let edit_w = (ui.available_width() - btn_w - 8.0).max(120.0);
            let path_resp = ui.add(
                TextEdit::singleline(&mut state.file_path)
                    .desired_width(edit_w)
                    .hint_text(lang.t("输入或选择导出文件路径…", "Choose export file path…")),
            );
            if path_resp.changed() {
                state.confirmed_overwrite_path = None;
                state.pending_overwrite_confirm = false;
            }
            if ui
                .add(secondary_button(lang.t("选择位置…", "Browse…"), theme))
                .clicked()
            {
                let cur = PathBuf::from(state.file_path.trim());
                let dir = cur
                    .parent()
                    .filter(|p| p.exists())
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(default_export_dir);
                let default_name = cur
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        format!(
                            "{}.{}",
                            sanitize_filename(&state.collection),
                            state.export_format.extension()
                        )
                    });
                if let Some(picked) = pick_save_file(
                    lang.t("选择导出保存位置", "Choose Export Destination"),
                    Some(&dir),
                    &default_name,
                ) {
                    state.file_path = picked.display().to_string();
                    state.confirmed_overwrite_path = Some(picked);
                    state.pending_overwrite_confirm = false;
                }
            }
        });

        ui.add_space(6.0);
        form_row(ui, lang.t("过滤条件", "Filter"), theme, |ui| {
            let w = ui.available_width();
            ui.add(
                TextEdit::singleline(&mut state.filter_json)
                    .code_editor()
                    .desired_width(w)
                    .hint_text("{}"),
            );
        });

        ui.add_space(6.0);
        form_row(ui, lang.t("导出条数", "Limit"), theme, |ui| {
            ui.add(
                TextEdit::singleline(&mut state.limit_text)
                    .desired_width(110.0)
                    .hint_text(lang.t("留空为全部", "Empty = all")),
            );
            ui.label(
                RichText::new(lang.t("留空或 0 表示导出全部匹配文档", "Empty or 0 exports all matching docs"))
                    .small()
                    .color(muted_text_color(theme)),
            );
        });

        if state.export_format != ExportFormat::Csv {
            ui.add_space(6.0);
            form_row(ui, lang.t("格式选项", "Options"), theme, |ui| {
                ui.vertical(|ui| {
                    if state.export_format == ExportFormat::Json {
                        ui.checkbox(
                            &mut state.pretty_json,
                            lang.t("美化缩进（Pretty Print）", "Pretty print indentation"),
                        );
                    }
                    ui.checkbox(
                        &mut state.canonical_extjson,
                        lang.t(
                            "严格保留 BSON 数值类型（Canonical Extended JSON）",
                            "Preserve exact BSON numeric types (Canonical EJSON)",
                        ),
                    );
                });
            });
        }
    });
}

fn render_import_form(
    ui: &mut Ui,
    state: &mut TransferDialogState,
    theme: ThemeMode,
    lang: Language,
) {
    let enabled = !state.is_running;

    ui.add_enabled_ui(enabled, |ui| {
        form_row(ui, lang.t("源文件", "Source File"), theme, |ui| {
            let btn_w = 88.0;
            let edit_w = (ui.available_width() - btn_w - 8.0).max(120.0);
            ui.add(
                TextEdit::singleline(&mut state.file_path)
                    .desired_width(edit_w)
                    .hint_text(lang.t(
                        "选择 .json / .jsonl / .csv 文件…",
                        "Choose a .json / .jsonl / .csv file…",
                    )),
            );
            if ui
                .add(secondary_button(lang.t("选择文件…", "Browse…"), theme))
                .clicked()
            {
                let cur = PathBuf::from(state.file_path.trim());
                let dir = cur
                    .parent()
                    .filter(|p| p.exists())
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(default_export_dir);
                if let Some(picked) = pick_open_file(
                    lang.t("选择要导入的数据文件", "Choose File to Import"),
                    Some(&dir),
                ) {
                    state.file_path = picked.display().to_string();
                    state.error = None;
                }
            }
        });

        ui.add_space(6.0);
        form_row(ui, lang.t("文件格式", "Format"), theme, |ui| {
            let items = [
                lang.t("自动识别", "Auto"),
                "JSON",
                "JSONL",
                "CSV",
            ];
            if let Some(idx) = segmented_control(
                ui,
                "import_format_seg",
                &items,
                state.import_format.to_index(),
                theme,
            ) {
                state.import_format = ImportFormat::from_index(idx);
            }
        });

        ui.add_space(6.0);
        form_row(ui, lang.t("冲突处理", "On Duplicate"), theme, |ui| {
            let items = [
                lang.t("跳过重复 _id", "Skip"),
                lang.t("覆盖更新", "Upsert"),
                lang.t("遇错中止", "Stop"),
            ];
            if let Some(idx) = segmented_control(
                ui,
                "import_conflict_seg",
                &items,
                state.conflict_mode.to_index(),
                theme,
            ) {
                state.conflict_mode = ConflictMode::from_index(idx);
            }
        });

        let looks_csv = state.import_format == ImportFormat::Csv
            || (state.import_format == ImportFormat::Auto
                && state.file_path.trim().to_ascii_lowercase().ends_with(".csv"));
        if looks_csv {
            ui.add_space(6.0);
            form_row(ui, lang.t("CSV 选项", "CSV Options"), theme, |ui| {
                ui.checkbox(
                    &mut state.csv_infer_types,
                    lang.t(
                        "自动推断数字、布尔与嵌套 JSON 类型",
                        "Auto-infer numbers, booleans, and JSON cells",
                    ),
                );
            });
        }

        ui.add_space(8.0);
        Frame::new()
            .fill(crate::ui::theme::gutter_bg(theme))
            .stroke(Stroke::new(1.0_f32, crate::ui::theme::gridline_color(theme)))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let tip = lang.t(
                    "支持标准 MongoDB Extended JSON 数组、JSON Lines（mongoexport）及 CSV 文件，并兼容 ObjectId()/ISODate() 写法。",
                    "Supports Extended JSON arrays, JSON Lines (mongoexport), CSV files, and ObjectId()/ISODate() syntax.",
                );
                ui.add(
                    egui::Label::new(RichText::new(tip).small().color(muted_text_color(theme)))
                        .wrap(),
                );
            });
    });
}

fn build_transfer_action(
    state: &TransferDialogState,
    lang: Language,
) -> Result<TransferDialogAction, String> {
    let raw_path = state.file_path.trim();
    if raw_path.is_empty() {
        return Err(lang
            .t("请先指定文件路径", "Please specify a file path")
            .to_string());
    }
    let file_path = PathBuf::from(raw_path);

    match state.mode {
        TransferMode::Export => {
            let limit = if state.limit_text.trim().is_empty() {
                None
            } else {
                match state.limit_text.trim().parse::<i64>() {
                    Ok(n) if n >= 0 => Some(n),
                    _ => {
                        return Err(lang
                            .t("导出条数必须为非负整数", "Limit must be a non-negative integer")
                            .to_string());
                    }
                }
            };
            Ok(TransferDialogAction::StartExport(ExportOptions {
                database: state.database.clone(),
                collection: state.collection.clone(),
                file_path,
                format: state.export_format,
                pretty_json: state.pretty_json,
                canonical_extjson: state.canonical_extjson,
                filter_json: state.filter_json.clone(),
                limit,
            }))
        }
        TransferMode::Import => {
            if !file_path.exists() {
                return Err(match lang {
                    Language::Zh => format!("文件不存在：{}", file_path.display()),
                    Language::En => format!("File does not exist: {}", file_path.display()),
                });
            }
            Ok(TransferDialogAction::StartImport(ImportOptions {
                database: state.database.clone(),
                collection: state.collection.clone(),
                file_path,
                format: state.import_format,
                conflict_mode: state.conflict_mode,
                csv_infer_types: state.csv_infer_types,
            }))
        }
    }
}

fn needs_overwrite_confirm(state: &TransferDialogState, path: &Path) -> bool {
    path.exists() && state.confirmed_overwrite_path.as_deref() != Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn switching_export_format_updates_known_extension_and_renders_cleanly() {
        assert_eq!(
            replace_known_extension("/tmp/users.json", "jsonl"),
            "/tmp/users.jsonl"
        );
        assert_eq!(
            replace_known_extension("/tmp/users.jsonl", "csv"),
            "/tmp/users.csv"
        );
        assert_eq!(
            replace_known_extension("/tmp/users.custom", "json"),
            "/tmp/users.custom"
        );

        let ctx = egui::Context::default();
        let mut state = TransferDialogState::default();
        state.open_export(
            "conn1".into(),
            "local".into(),
            "app".into(),
            "users".into(),
        );
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let _ = render_transfer_dialog(ctx, &mut state, false, ThemeMode::Light, Language::Zh);
        });
        assert!(state.open);

        state.open_import(
            "conn1".into(),
            "local".into(),
            "app".into(),
            "users".into(),
        );
        let dir = tempdir().unwrap();
        let f = dir.path().join("data.json");
        std::fs::write(&f, "[]").unwrap();
        state.file_path = f.display().to_string();

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let _ = render_transfer_dialog(ctx, &mut state, false, ThemeMode::Dark, Language::En);
        });
        assert!(matches!(
            build_transfer_action(&state, Language::En),
            Ok(TransferDialogAction::StartImport(_))
        ));
    }

    #[test]
    fn open_export_resets_transfer_handles_and_overwrite_confirmation_checks_existing_files() {
        let dir = tempdir().unwrap();
        let existing = dir.path().join("existing.json");
        std::fs::write(&existing, "[]").unwrap();
        let missing = dir.path().join("new_file.json");

        let mut state = TransferDialogState {
            active_req_id: 42,
            cancel_flag: Some(Arc::new(AtomicBool::new(false))),
            confirmed_overwrite_path: Some(existing.clone()),
            pending_overwrite_confirm: true,
            ..Default::default()
        };

        state.open_export("c1".into(), "local".into(), "app".into(), "users".into());
        assert_eq!(state.active_req_id, 0);
        assert!(state.cancel_flag.is_none());
        assert!(state.confirmed_overwrite_path.is_none());
        assert!(!state.pending_overwrite_confirm);

        assert!(needs_overwrite_confirm(&state, &existing));
        assert!(!needs_overwrite_confirm(&state, &missing));

        state.confirmed_overwrite_path = Some(existing.clone());
        assert!(!needs_overwrite_confirm(&state, &existing));
    }
}

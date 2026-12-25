use egui::{vec2, Color32, Frame, Key, Margin, Modifiers, RichText, ScrollArea, Ui};
use egui_extras::{Column, TableBuilder};
use mongodb::bson::Bson;

use crate::config::ThemeMode;
use crate::i18n::Language;
use crate::mongo::filter_builder::FieldConditionContext;
use crate::mongo::{
    bson_to_pretty_extjson, collect_table_columns, document_to_pretty_extjson, format_bson_summary,
    format_bson_summary_for, format_bson_type_tag, DocumentItem,
};
use crate::ui::filter_menu::render_field_condition_submenu;
use crate::ui::icons::{bson_icon, paint_icon_opt};
use crate::ui::result_view::ResultAction;
use crate::ui::theme::{
    canvas_bg, muted_text_color, row_selected_bg, row_selected_unfocused_bg, selected_text_color,
    style_context_menu, type_tag_color,
};

fn format_cell_for_copy(val: &Bson) -> String {
    match val {
        Bson::String(s) => s.clone(),
        Bson::ObjectId(oid) => format!("ObjectId(\"{}\")", oid.to_hex()),
        Bson::DateTime(dt) => dt
            .try_to_rfc3339_string()
            .unwrap_or_else(|_| dt.to_string()),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => n.to_string(),
        Bson::Double(n) => n.to_string(),
        Bson::Boolean(b) => b.to_string(),
        Bson::Null => "null".to_string(),
        Bson::Document(doc) => {
            document_to_pretty_extjson(doc).unwrap_or_else(|_| format!("{doc:?}"))
        }
        Bson::Array(_) => {
            bson_to_pretty_extjson(val).unwrap_or_else(|_| format_bson_summary(val))
        }
        _ => format_bson_summary(val),
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
pub fn render_result_table(
    ui: &mut Ui,
    tab_id: u64,
    docs: &[DocumentItem],
    selected_index: &mut Option<usize>,
    allow_keyboard_nav: bool,
    theme: ThemeMode,
    lang: Language,
) -> ResultAction {
    let columns = collect_table_columns(docs);
    render_result_table_with_columns(
        ui,
        tab_id,
        docs,
        &columns,
        selected_index,
        allow_keyboard_nav,
        theme,
        lang,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_result_table_with_columns(
    ui: &mut Ui,
    tab_id: u64,
    docs: &[DocumentItem],
    columns: &[String],
    selected_index: &mut Option<usize>,
    allow_keyboard_nav: bool,
    theme: ThemeMode,
    lang: Language,
) -> ResultAction {
    let mut action = ResultAction::None;

    if docs.is_empty() {
        Frame::new()
            .fill(canvas_bg(theme))
            .inner_margin(Margin::same(32))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(ui.available_height());
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(lang.t("没有匹配的文档", "No matching documents"))
                            .color(muted_text_color(theme)),
                    );
                });
            });
        return action;
    }

    let mut scroll_target_row: Option<usize> = None;
    if allow_keyboard_nav && !ui.ctx().wants_keyboard_input() {
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
            let next = selected_index
                .map(|i| (i + 1).min(docs.len() - 1))
                .unwrap_or(0);
            *selected_index = Some(next);
            scroll_target_row = Some(next);
        } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
            let prev = selected_index.map(|i| i.saturating_sub(1)).unwrap_or(0);
            *selected_index = Some(prev);
            scroll_target_row = Some(prev);
        }
    }

    let hscroll_id = format!("result_table_hscroll_{tab_id}");
    let mut copy_text: Option<(String, &'static str)> = None;

    let has_real_columns = !columns.is_empty();

    Frame::new()
        .fill(canvas_bg(theme))
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            ui.visuals_mut().selection.bg_fill = if allow_keyboard_nav {
                row_selected_bg(theme)
            } else {
                row_selected_unfocused_bg(theme)
            };

            ScrollArea::horizontal()
                .id_salt(hscroll_id)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut builder = TableBuilder::new(ui)
                        .striped(true)
                        .resizable(true)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .sense(egui::Sense::click())
                        .min_scrolled_height(0.0);
                    if let Some(target_row) = scroll_target_row {
                        builder = builder.scroll_to_row(target_row, None);
                    }

                    if has_real_columns {
                        for col_name in columns {
                            let initial = if col_name == "_id" { 268.0 } else { 160.0 };
                            builder = builder.column(
                                Column::initial(initial)
                                    .at_least(90.0)
                                    .resizable(true)
                                    .clip(true),
                            );
                        }
                    } else {
                        builder = builder.column(
                            Column::initial(220.0)
                                .at_least(120.0)
                                .resizable(true)
                                .clip(true),
                        );
                    }

                    builder
                        .header(26.0, |mut header| {
                            if has_real_columns {
                                for col in columns {
                                    header.col(|ui| {
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(col)
                                                .small()
                                                .strong()
                                                .color(muted_text_color(theme)),
                                        );
                                    });
                                }
                            } else {
                                header.col(|ui| {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(lang.t("文档（空对象）", "Document (empty)"))
                                            .small()
                                            .strong()
                                            .color(muted_text_color(theme)),
                                    );
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(24.0, docs.len(), |mut row| {
                                let idx = row.index();
                                let item = &docs[idx];
                                let is_selected = *selected_index == Some(idx);
                                let active_selected = is_selected && allow_keyboard_nav;
                                let sel_tint = active_selected.then_some(selected_text_color(theme));
                                row.set_selected(is_selected);
                                if !has_real_columns {
                                    let (_, cell_resp) = row.col(|ui| {
                                        ui.add_space(6.0);
                                        let fg = if active_selected {
                                            selected_text_color(theme)
                                        } else {
                                            muted_text_color(theme)
                                        };
                                        ui.label(
                                            RichText::new("{}").monospace().size(12.0).color(fg),
                                        );
                                    });
                                    if cell_resp.secondary_clicked() {
                                        *selected_index = Some(idx);
                                    }
                                    cell_resp.context_menu(|ui| {
                                        style_context_menu(ui, theme);
                                        if ui
                                            .button(lang.t(
                                                "复制整条文档 JSON",
                                                "Copy Document JSON",
                                            ))
                                            .clicked()
                                        {
                                            action = ResultAction::CopyJson(idx);
                                            ui.close_menu();
                                        }
                                    });
                                }
                                for col_name in columns {
                                    let cell_val = item.document.get(col_name);
                                    let (_, cell_resp) = row.col(|ui| {
                                        ui.add_space(6.0);
                                        if let Some(val) = cell_val {
                                            let (icon_r, _) = ui.allocate_exact_size(
                                                vec2(14.0, 14.0),
                                                egui::Sense::hover(),
                                            );
                                            paint_icon_opt(
                                                ui.painter(),
                                                icon_r,
                                                bson_icon(val),
                                                theme,
                                                sel_tint,
                                            );
                                            let text = format_bson_summary_for(val, lang);
                                            let tag = format_bson_type_tag(val);
                                            let color = if active_selected {
                                                selected_text_color(theme)
                                            } else {
                                                type_tag_color(tag, theme)
                                            };
                                            let text_w = ui.available_width().max(24.0);
                                            let mut job = egui::text::LayoutJob::simple_singleline(
                                                text.clone(),
                                                egui::FontId::monospace(12.0),
                                                color,
                                            );
                                            job.wrap =
                                                egui::text::TextWrapping::truncate_at_width(text_w);
                                            let galley = ui.fonts(|f| f.layout_job(job));
                                            let draw_w = galley.size().x.min(text_w);
                                            let (t_rect, t_resp) = ui.allocate_exact_size(
                                                vec2(draw_w, ui.available_height()),
                                                egui::Sense::hover(),
                                            );
                                            if ui.is_rect_visible(t_rect) {
                                                let pos = egui::pos2(
                                                    t_rect.min.x,
                                                    t_rect.center().y - galley.size().y * 0.5,
                                                );
                                                ui.painter()
                                                    .with_clip_rect(t_rect)
                                                    .galley(pos, galley, color);
                                            }
                                            t_resp.on_hover_text(format!("{tag}: {text}"));
                                        } else {
                                            let dash_c = if active_selected {
                                                Color32::from_white_alpha(160)
                                            } else {
                                                muted_text_color(theme)
                                            };
                                            ui.label(RichText::new("—").small().color(dash_c));
                                        }
                                    });

                                    if cell_resp.secondary_clicked() {
                                        *selected_index = Some(idx);
                                    }
                                    cell_resp.context_menu(|ui| {
                                        style_context_menu(ui, theme);
                                        if ui
                                            .button(lang.t(
                                                "查看 / 编辑文档",
                                                "View / Edit Document",
                                            ))
                                            .clicked()
                                        {
                                            *selected_index = Some(idx);
                                            action = ResultAction::EditDocument(idx);
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        let fctx = FieldConditionContext {
                                            field_path: col_name.clone(),
                                            value: cell_val.cloned(),
                                            array_element_of: None,
                                            elem_match_parent: None,
                                        };
                                        if let Some(entry) =
                                            render_field_condition_submenu(ui, &fctx, theme, lang)
                                        {
                                            action = ResultAction::AddFilterCondition(entry);
                                        }
                                        ui.separator();
                                        if ui
                                            .button(lang.t("复制字段名", "Copy Name"))
                                            .clicked()
                                        {
                                            copy_text = Some((col_name.clone(), "name"));
                                            ui.close_menu();
                                        }
                                        if let Some(v) = cell_val {
                                            if ui
                                                .button(lang.t("复制字段值", "Copy Value"))
                                                .clicked()
                                            {
                                                copy_text =
                                                    Some((format_cell_for_copy(v), "value"));
                                                ui.close_menu();
                                            }
                                        }
                                        if ui
                                            .button(lang.t(
                                                "复制整条文档 JSON",
                                                "Copy Document JSON",
                                            ))
                                            .clicked()
                                        {
                                            action = ResultAction::CopyJson(idx);
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui
                                            .button(lang.t("删除文档", "Delete Document"))
                                            .clicked()
                                        {
                                            *selected_index = Some(idx);
                                            action = ResultAction::DeleteDocument(idx);
                                            ui.close_menu();
                                        }
                                    });
                                }

                                let resp = row.response();
                                if resp.clicked() {
                                    if let Some(focused) = resp.ctx.memory(|m| m.focused()) {
                                        resp.ctx.memory_mut(|m| m.surrender_focus(focused));
                                    }
                                    *selected_index = Some(idx);
                                }
                                if resp.double_clicked() {
                                    *selected_index = Some(idx);
                                    action = ResultAction::EditDocument(idx);
                                }
                            });
                        });
                });
        });

    if let Some((text, kind)) = copy_text {
        ui.ctx().copy_text(text);
        action = ResultAction::CopiedField(kind);
    }

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Event, RawInput, Rect};
    use mongodb::bson::doc;

    #[test]
    fn headless_table_arrow_down_at_bottom_does_not_jump() {
        let ctx = egui::Context::default();
        let docs: Vec<DocumentItem> = (0..40_i32)
            .map(|i| DocumentItem::from_document(doc! { "_id": i, "name": format!("row_{i}") }))
            .collect();
        let mut selected_index = Some(0);
        let screen_h = 280.0_f32;

        let run = |key: Option<Key>, sel: &mut Option<usize>| -> Vec<(String, f32)> {
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, screen_h))),
                ..Default::default()
            };
            if let Some(k) = key {
                raw.events.push(Event::Key {
                    key: k,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::new().inner_margin(Margin::same(0)))
                    .show(ctx, |ui| {
                        render_result_table(
                            ui,
                            99,
                            &docs,
                            sel,
                            true,
                            ThemeMode::Dark,
                            Language::Zh,
                        );
                    });
            });
            fn collect_row_ys(shape: &egui::epaint::Shape, out: &mut Vec<(String, f32)>) {
                match shape {
                    egui::epaint::Shape::Text(t) if t.galley.text().contains("row_") => {
                        out.push((t.galley.text().to_string(), t.pos.y));
                    }
                    egui::epaint::Shape::Vec(v) => {
                        for child in v {
                            collect_row_ys(child, out);
                        }
                    }
                    _ => {}
                }
            }
            let mut rows = Vec::new();
            for cs in &out.shapes {
                collect_row_ys(&cs.shape, &mut rows);
            }
            rows
        };

        let _ = run(None, &mut selected_index);
        for _ in 0..45 {
            let _ = run(Some(Key::ArrowDown), &mut selected_index);
            let _ = run(None, &mut selected_index);
        }
        assert_eq!(selected_index, Some(39));

        let baseline = run(None, &mut selected_index);
        assert!(
            baseline.iter().any(|(text, _)| text.contains("row_39")),
            "expected last row row_39 to be scrolled into view, got: {baseline:?}"
        );

        for _ in 0..6 {
            let after_down = run(Some(Key::ArrowDown), &mut selected_index);
            let after_idle = run(None, &mut selected_index);
            assert_eq!(
                after_down, baseline,
                "table rows jumped on ArrowDown at bottom"
            );
            assert_eq!(
                after_idle, baseline,
                "table rows bounced on idle frame at bottom"
            );
        }
    }

    #[test]
    fn table_cell_right_click_opens_typed_condition_menu_and_emits_action() {
        use crate::mongo::filter_builder::FilterEntry;
        use egui::PointerButton;

        let ctx = egui::Context::default();
        let docs = vec![DocumentItem::from_document(doc! {
            "_id": 1_i32,
            "name": "Alice",
            "tags": ["a", "b"],
        })];
        let mut selected_index = None;
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 500.0));

        let find_text_center = |out: &egui::FullOutput, needle: &str| -> Option<egui::Pos2> {
            fn walk(shape: &egui::epaint::Shape, needle: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::epaint::Shape::Text(t) if t.galley.text().contains(needle) => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    egui::epaint::Shape::Vec(v) => v.iter().find_map(|s| walk(s, needle)),
                    _ => None,
                }
            }
            out.shapes.iter().find_map(|cs| walk(&cs.shape, needle))
        };

        let run = |raw: RawInput, sel: &mut Option<usize>| -> (ResultAction, egui::FullOutput) {
            let mut act = ResultAction::None;
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::new().inner_margin(Margin::same(0)))
                    .show(ctx, |ui| {
                        act = render_result_table(
                            ui,
                            502,
                            &docs,
                            sel,
                            true,
                            ThemeMode::Light,
                            Language::Zh,
                        );
                    });
            });
            (act, out)
        };

        let (_, out0) = run(
            RawInput {
                screen_rect: Some(screen),
                time: Some(0.1),
                ..Default::default()
            },
            &mut selected_index,
        );
        let tags_cell_pos =
            find_text_center(&out0, "[ 2 项 ]").expect("tags array cell should render");

        let _ = run(
            RawInput {
                screen_rect: Some(screen),
                time: Some(0.5),
                events: vec![
                    Event::PointerMoved(tags_cell_pos),
                    Event::PointerButton {
                        pos: tags_cell_pos,
                        button: PointerButton::Secondary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    Event::PointerButton {
                        pos: tags_cell_pos,
                        button: PointerButton::Secondary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut selected_index,
        );
        assert_eq!(selected_index, Some(0));
        let (_, out1) = run(
            RawInput {
                screen_rect: Some(screen),
                time: Some(0.6),
                events: vec![Event::PointerMoved(tags_cell_pos)],
                ..Default::default()
            },
            &mut selected_index,
        );
        let add_cond_pos = find_text_center(&out1, "添加查询条件")
            .expect("table cell context menu should show add filter condition");

        let _ = run(
            RawInput {
                screen_rect: Some(screen),
                time: Some(1.0),
                events: vec![
                    Event::PointerMoved(add_cond_pos),
                    Event::PointerButton {
                        pos: add_cond_pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    Event::PointerButton {
                        pos: add_cond_pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut selected_index,
        );
        let (_, out2) = run(
            RawInput {
                screen_rect: Some(screen),
                time: Some(1.1),
                events: vec![Event::PointerMoved(add_cond_pos)],
                ..Default::default()
            },
            &mut selected_index,
        );
        let size_menu_pos =
            find_text_center(&out2, "数组个数").expect("array size submenu should render for array cell");

        let _ = run(
            RawInput {
                screen_rect: Some(screen),
                time: Some(1.5),
                events: vec![
                    Event::PointerMoved(size_menu_pos),
                    Event::PointerButton {
                        pos: size_menu_pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    Event::PointerButton {
                        pos: size_menu_pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut selected_index,
        );
        let (_, out3) = run(
            RawInput {
                screen_rect: Some(screen),
                time: Some(1.6),
                events: vec![Event::PointerMoved(size_menu_pos)],
                ..Default::default()
            },
            &mut selected_index,
        );
        let eq2_pos =
            find_text_center(&out3, "个数等于 2").expect("size equals 2 item should render");

        let (act, _) = run(
            RawInput {
                screen_rect: Some(screen),
                time: Some(2.0),
                events: vec![
                    Event::PointerMoved(eq2_pos),
                    Event::PointerButton {
                        pos: eq2_pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    Event::PointerButton {
                        pos: eq2_pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut selected_index,
        );
        assert!(
            matches!(
                act,
                ResultAction::AddFilterCondition(FilterEntry::KeyValue { ref key, ref value_expr })
                if key == "tags" && value_expr == "{ $size: 2 }"
            ),
            "expected AddFilterCondition for tags $size: 2"
        );
    }

    #[test]
    fn empty_documents_with_zero_columns_render_without_panicking() {
        let ctx = egui::Context::default();
        let docs = vec![
            DocumentItem::from_document(doc! {}),
            DocumentItem::from_document(doc! {}),
        ];
        let mut selected_index = Some(0);
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 260.0))),
            ..Default::default()
        };
        let out = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = render_result_table(
                    ui,
                    123,
                    &docs,
                    &mut selected_index,
                    true,
                    ThemeMode::Light,
                    Language::En,
                );
            });
        });
        assert!(!out.shapes.is_empty());
    }
}

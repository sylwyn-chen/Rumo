use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::{
    pos2, vec2, Align, Align2, Area, Color32, CornerRadius, Event, FontId, Frame, Id, Key, Layout,
    Margin, Modifiers, Order, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit,
    TextFormat, TextStyle, Ui,
};

use crate::config::ThemeMode;
use crate::i18n::Language;
use crate::mongo::autocomplete::{
    apply_completion, compute_completions, CompletionItem, CompletionKind, CompletionResult,
    DetectedCollection,
};
use crate::mongo::default_find_statement;
use crate::mongo::formatter::format_shell_statement;
use crate::mongo::query::{MAX_LIMIT, MIN_LIMIT};
use crate::mongo::schema::CollectionSchema;
use crate::ui::code_editor::{
    byte_to_char, char_to_byte, consume_format_shortcut, handle_smart_code_keys, is_ime_active,
    render_highlighted_code_editor, store_cursor, CodeEditorParams,
};
use crate::ui::theme::{
    accent_color, border_color, chrome_bg, error_color, gridline_color, gutter_bg, hover_overlay,
    input_bg, muted_text_color, row_selected_bg, selected_text_color, shortcut_action_button,
    subtle_surface, text_color,
};

pub const QUERY_PANE_CHROME_H: f32 = 41.0;
pub const QUERY_PANE_MIN_H: f32 = 71.0;
pub const QUERY_PANE_AUTO_MAX_H: f32 = 260.0;

#[derive(Debug, Clone, Default)]
pub struct AutocompleteUiState {
    pub open: bool,
    pub selected: usize,
    pub manual_open: bool,
    pub dismissed_at: Option<(u64, usize)>,
    pub scroll_to_selected: bool,
    pub last_schema_field_count: usize,
    pub last_cursor_char: Option<usize>,
    pub last_caret_rect: Option<Rect>,
}

pub struct QueryFormState {
    pub script: String,
    pub limit: i64,
    pub page_skip: u64,
    pub autocomplete: AutocompleteUiState,
    pub format_error: Option<String>,
}

impl QueryFormState {
    pub fn new(collection: &str, default_limit: i64) -> Self {
        Self {
            script: default_find_statement(collection),
            limit: default_limit.clamp(MIN_LIMIT, MAX_LIMIT),
            page_skip: 0,
            autocomplete: AutocompleteUiState::default(),
            format_error: None,
        }
    }

    pub fn clone_for_duplicate(&self) -> Self {
        Self {
            script: self.script.clone(),
            limit: self.limit,
            page_skip: self.page_skip,
            autocomplete: AutocompleteUiState::default(),
            format_error: None,
        }
    }

    pub fn close_autocomplete(&mut self) {
        self.autocomplete.open = false;
        self.autocomplete.manual_open = false;
    }
}

pub struct QueryBarOutput {
    pub suggested_pane_height: f32,
    pub run_requested: bool,
}

fn hash_text(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn try_format_form(ctx: &egui::Context, editor_id: Id, form: &mut QueryFormState) {
    match format_shell_statement(&form.script) {
        Ok(formatted) => {
            form.format_error = None;
            if formatted != form.script {
                form.script = formatted;
                let end_char = form.script.chars().count();
                if let Some(mut state) = TextEdit::load_state(ctx, editor_id) {
                    if let Some(cr) = state.cursor.char_range() {
                        let clamped = cr.primary.index.min(end_char);
                        state
                            .cursor
                            .set_char_range(Some(CCursorRange::one(CCursor::new(clamped))));
                        state.store(ctx, editor_id);
                    }
                }
            }
            form.close_autocomplete();
        }
        Err(e) => {
            form.format_error = Some(e.to_string());
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_query_bar(
    ui: &mut Ui,
    tab_id: u64,
    form: &mut QueryFormState,
    connection_name: &str,
    active_db: &str,
    active_collection: &str,
    detected_collection: Option<&DetectedCollection>,
    available_collections: &[String],
    schema: Option<&CollectionSchema>,
    is_loading: bool,
    pane_height: f32,
    theme: ThemeMode,
    lang: Language,
) -> QueryBarOutput {
    let mut suggested_pane_h = pane_height;
    let mut run_requested = false;

    let editor_id = Id::new("query_script_editor_input").with(tab_id);
    let has_focus_before = ui.memory(|m| m.has_focus(editor_id));
    let pre_state = TextEdit::load_state(ui.ctx(), editor_id);
    let pre_ccursor_range = pre_state.as_ref().and_then(|s| s.cursor.char_range());
    let pre_cursor_char = pre_ccursor_range.map(|r| r.primary.index);
    let pre_cursor_byte = pre_cursor_char.map(|ci| char_to_byte(&form.script, ci));

    let ime_active = is_ime_active(ui.ctx(), editor_id);

    let format_shortcut = has_focus_before && !ime_active && consume_format_shortcut(ui);
    if format_shortcut {
        try_format_form(ui.ctx(), editor_id, form);
    }

    let mut edited_before_show = false;
    let mut accepted_completion = false;
    let mut reopen_after_accept = false;
    let mut manual_triggered_now = false;

    if has_focus_before && !ime_active {
        if form.autocomplete.open {
            let pre_comp = pre_cursor_byte.and_then(|b| {
                compute_completions(
                    &form.script,
                    b,
                    active_collection,
                    available_collections,
                    schema,
                    form.autocomplete.manual_open,
                )
            });

            if let Some(comp) = pre_comp.filter(|c| !c.items.is_empty()) {
                let len = comp.items.len();
                form.autocomplete.selected = form.autocomplete.selected.min(len - 1);

                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                    form.autocomplete.selected = (form.autocomplete.selected + 1) % len;
                    form.autocomplete.scroll_to_selected = true;
                } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                    form.autocomplete.selected = (form.autocomplete.selected + len - 1) % len;
                    form.autocomplete.scroll_to_selected = true;
                } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                    form.autocomplete.open = false;
                    form.autocomplete.manual_open = false;
                    form.autocomplete.dismissed_at = Some((
                        hash_text(&form.script),
                        pre_cursor_char.unwrap_or(0),
                    ));
                } else if ui.input_mut(|i| {
                    i.consume_key(Modifiers::NONE, Key::Tab)
                        || i.consume_key(Modifiers::NONE, Key::Enter)
                }) {
                    let chosen = &comp.items[form.autocomplete.selected];
                    let new_byte = apply_completion(&mut form.script, &comp, chosen);
                    let new_char = byte_to_char(&form.script, new_byte);
                    store_cursor(
                        ui.ctx(),
                        editor_id,
                        CCursorRange::one(CCursor::new(new_char)),
                    );
                    form.autocomplete.open = false;
                    form.autocomplete.manual_open = false;
                    form.autocomplete.dismissed_at = None;
                    form.autocomplete.selected = 0;
                    edited_before_show = true;
                    accepted_completion = true;
                    reopen_after_accept = matches!(chosen.kind, CompletionKind::Method)
                        && chosen.insert_text.contains("''");
                }
            }
        }

        if !accepted_completion && !form.autocomplete.open {
            if ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Space)) {
                ui.input_mut(|i| {
                    i.events
                        .retain(|ev| !matches!(ev, Event::Text(s) if s == " "));
                });
                form.autocomplete.open = true;
                form.autocomplete.manual_open = true;
                form.autocomplete.selected = 0;
                form.autocomplete.dismissed_at = None;
                manual_triggered_now = true;
            } else if handle_smart_code_keys(ui, editor_id, &mut form.script, true) {
                edited_before_show = true;
            }
        }
    }

    let mut editor_frame_rect = Rect::NOTHING;
    let mut editor_out: Option<egui::text_edit::TextEditOutput> = None;
    let row_h = ui.text_style_height(&TextStyle::Monospace);

    Frame::new()
        .fill(chrome_bg(theme))
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            let row_w = ui.available_width();
            ui.set_width(row_w);

            ui.allocate_ui_with_layout(
                vec2(row_w, 22.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(
                        RichText::new(format!(
                            "{connection_name}  ›  {active_db}.{active_collection}"
                        ))
                        .small()
                        .color(muted_text_color(theme)),
                    );

                    if let Some(det) = detected_collection {
                        if det.explicit && det.name != active_collection {
                            Frame::new()
                                .fill(subtle_surface(theme))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!("→ {}", det.name))
                                            .size(10.5)
                                            .monospace()
                                            .color(accent_color(theme)),
                                    );
                                });
                        }
                    }

                    if let Some(err) = &form.format_error {
                        ui.add(
                            egui::Label::new(
                                RichText::new(err)
                                    .size(10.5)
                                    .color(error_color(theme)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(err);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        let shortcut = if cfg!(target_os = "macos") {
                            "⌘ + Enter"
                        } else {
                            "Ctrl + Enter"
                        };
                        let run_tip = match lang {
                            Language::Zh => format!("执行查询语句 ({shortcut})"),
                            Language::En => format!("Run query statement ({shortcut})"),
                        };
                        if shortcut_action_button(
                            ui,
                            lang.t("执行", "Run"),
                            shortcut,
                            !is_loading,
                            theme,
                        )
                        .on_hover_text(run_tip)
                        .clicked()
                        {
                            form.close_autocomplete();
                            run_requested = true;
                        }

                        let fmt_shortcut_tip = if cfg!(target_os = "macos") {
                            lang.t(
                                "格式化语句 (⌘⇧F)  ·  Ctrl+Space 手动触发字段补全",
                                "Format statement (⌘⇧F)  ·  Ctrl+Space for completions",
                            )
                        } else {
                            lang.t(
                                "格式化语句 (Ctrl+Shift+F)  ·  Ctrl+Space 手动触发字段补全",
                                "Format statement (Ctrl+Shift+F)  ·  Ctrl+Space for completions",
                            )
                        };
                        let fmt_fill = match theme {
                            ThemeMode::Light => Color32::WHITE,
                            ThemeMode::Dark => Color32::from_rgb(66, 66, 70),
                        };
                        let fmt_stroke = match theme {
                            ThemeMode::Light => Color32::from_rgb(206, 206, 211),
                            ThemeMode::Dark => Color32::from_rgb(84, 84, 88),
                        };
                        let fmt_btn = ui
                            .add(
                                egui::Button::new(
                                    RichText::new(lang.t("格式化", "Format"))
                                        .size(11.2)
                                        .color(text_color(theme)),
                                )
                                .fill(fmt_fill)
                                .stroke(Stroke::new(1.0_f32, fmt_stroke))
                                .corner_radius(CornerRadius::same(5))
                                .min_size(vec2(50.0, 20.0)),
                            )
                            .on_hover_text(fmt_shortcut_tip);
                        if fmt_btn.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if fmt_btn.clicked() {
                            try_format_form(ui.ctx(), editor_id, form);
                        }
                    });
                },
            );

            ui.add_space(5.0);

            let editor_box_h = (pane_height - QUERY_PANE_CHROME_H).max(30.0);
            let rendered = render_highlighted_code_editor(
                ui,
                CodeEditorParams {
                    editor_id,
                    scroll_id: format!("query_script_editor_{tab_id}"),
                    text: &mut form.script,
                    height: editor_box_h,
                    hint: "db.getCollection('collection').find({})",
                    lock_focus: true,
                    theme,
                    bg_color: input_bg(theme),
                    min_gutter_width: 30.0,
                    handle_smart_editing: false,
                    force_scroll_to_caret: edited_before_show,
                },
            );

            editor_frame_rect = rendered.frame_rect;
            let desired_box_h = (rendered.content_height + 14.0).max(30.0);
            suggested_pane_h = QUERY_PANE_CHROME_H + desired_box_h;
            editor_out = Some(rendered.text_edit_output);
        });

    if let Some(out) = editor_out {
        if let Some(cr) = out.cursor_range {
            form.autocomplete.last_cursor_char = Some(cr.primary.ccursor.index);
            let caret = out
                .galley
                .pos_from_cursor(&cr.primary)
                .translate(out.galley_pos.to_vec2());
            form.autocomplete.last_caret_rect = Some(caret);
        }

        let effective_cursor_char = out
            .cursor_range
            .map(|r| r.primary.ccursor.index)
            .or(pre_cursor_char)
            .or(form.autocomplete.last_cursor_char);
        let post_cursor_byte = effective_cursor_char.map(|ci| char_to_byte(&form.script, ci));
        let text_changed = out.response.changed() || edited_before_show;
        let cur_schema_count = schema.map(|s| s.fields().len()).unwrap_or(0);
        let schema_updated = cur_schema_count > form.autocomplete.last_schema_field_count;
        form.autocomplete.last_schema_field_count = cur_schema_count;

        if text_changed {
            form.format_error = None;
            form.autocomplete.dismissed_at = None;
            if !manual_triggered_now {
                form.autocomplete.manual_open = false;
            }
        }

        let is_dismissed = form.autocomplete.dismissed_at.is_some_and(|(h, c)| {
            h == hash_text(&form.script) && Some(c) == effective_cursor_char
        });

        let mut active_comp: Option<CompletionResult> = None;

        if reopen_after_accept {
            form.autocomplete.open = true;
            form.autocomplete.manual_open = false;
            form.autocomplete.selected = 0;
        }

        let should_evaluate = !ime_active
            && ((out.response.has_focus()
                && ((text_changed && !accepted_completion)
                    || schema_updated
                    || manual_triggered_now
                    || reopen_after_accept
                    || form.autocomplete.open))
                || form.autocomplete.open);

        if should_evaluate && !is_dismissed {
            if let Some(cbyte) = post_cursor_byte {
                if let Some(comp) = compute_completions(
                    &form.script,
                    cbyte,
                    active_collection,
                    available_collections,
                    schema,
                    form.autocomplete.manual_open,
                ) {
                    if !comp.items.is_empty()
                        && (comp.auto_trigger || form.autocomplete.manual_open)
                    {
                        if form.autocomplete.selected >= comp.items.len() {
                            form.autocomplete.selected = 0;
                        }
                        form.autocomplete.open = true;
                        active_comp = Some(comp);
                    } else {
                        form.close_autocomplete();
                    }
                } else {
                    form.close_autocomplete();
                }
            } else {
                form.close_autocomplete();
            }
        } else if is_dismissed {
            form.close_autocomplete();
        }

        if form.autocomplete.open {
            if let Some(comp) = active_comp {
                let caret_rect = out
                    .cursor_range
                    .map(|cr| {
                        out.galley
                            .pos_from_cursor(&cr.primary)
                            .translate(out.galley_pos.to_vec2())
                    })
                    .or(form.autocomplete.last_caret_rect)
                    .unwrap_or_else(|| Rect::from_min_size(out.galley_pos, vec2(2.0, row_h)));

                let popup_out = render_autocomplete_popup(
                    ui.ctx(),
                    tab_id,
                    caret_rect,
                    &comp,
                    &mut form.autocomplete,
                    theme,
                    lang,
                );

                if let Some(clicked_idx) = popup_out.clicked_index {
                    if let Some(chosen) = comp.items.get(clicked_idx) {
                        let new_byte = apply_completion(&mut form.script, &comp, chosen);
                        let new_char = byte_to_char(&form.script, new_byte);
                        store_cursor(
                            ui.ctx(),
                            editor_id,
                            CCursorRange::one(CCursor::new(new_char)),
                        );
                        form.close_autocomplete();
                        form.autocomplete.selected = 0;
                        form.autocomplete.dismissed_at = None;
                        if matches!(chosen.kind, CompletionKind::Method)
                            && chosen.insert_text.contains("''")
                        {
                            form.autocomplete.open = true;
                        }
                        ui.memory_mut(|m| m.request_focus(editor_id));
                        ui.ctx().request_repaint();
                    }
                } else {
                    let pointer_in_popup = ui
                        .ctx()
                        .pointer_interact_pos()
                        .is_some_and(|p| popup_out.rect.contains(p));
                    let clicked_outside = ui.input(|i| i.pointer.any_pressed())
                        && ui.ctx().pointer_interact_pos().is_some_and(|p| {
                            !popup_out.rect.contains(p) && !editor_frame_rect.contains(p)
                        });
                    if clicked_outside || (!out.response.has_focus() && !pointer_in_popup) {
                        form.close_autocomplete();
                    }
                }
            }
        }
    }

    let sep = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [pos2(sep.min.x, sep.min.y), pos2(sep.max.x, sep.min.y)],
        Stroke::new(1.0_f32, border_color(theme)),
    );

    QueryBarOutput {
        suggested_pane_height: suggested_pane_h,
        run_requested,
    }
}

struct PopupOutput {
    rect: Rect,
    clicked_index: Option<usize>,
}

fn kind_badge_style(item: &CompletionItem, theme: ThemeMode) -> (&'static str, Color32) {
    let pick = |l: Color32, d: Color32| match theme {
        ThemeMode::Light => l,
        ThemeMode::Dark => d,
    };
    match item.kind {
        CompletionKind::Field | CompletionKind::NestedField => match item.bson_type {
            Some("ObjectId") => (
                "id",
                pick(Color32::from_rgb(130, 70, 200), Color32::from_rgb(190, 150, 250)),
            ),
            Some("String") | Some("Symbol") => (
                "a",
                pick(Color32::from_rgb(196, 26, 22), Color32::from_rgb(252, 106, 93)),
            ),
            Some("Int32") | Some("Int64") | Some("Double") | Some("Decimal128") => {
                ("#", accent_color(theme))
            }
            Some("Object") => (
                "{}",
                pick(Color32::from_rgb(205, 135, 20), Color32::from_rgb(240, 180, 80)),
            ),
            Some("Array") => (
                "[]",
                pick(Color32::from_rgb(20, 135, 150), Color32::from_rgb(90, 200, 210)),
            ),
            Some("Date") | Some("Timestamp") => (
                "d",
                pick(Color32::from_rgb(20, 135, 150), Color32::from_rgb(90, 200, 210)),
            ),
            Some("Boolean") => (
                "b",
                pick(Color32::from_rgb(170, 13, 145), Color32::from_rgb(252, 95, 163)),
            ),
            Some("Null") | Some("Undefined") => ("∅", muted_text_color(theme)),
            _ => (
                "f",
                pick(Color32::from_rgb(11, 110, 128), Color32::from_rgb(103, 183, 164)),
            ),
        },
        CompletionKind::Operator => (
            "$",
            pick(Color32::from_rgb(176, 90, 0), Color32::from_rgb(240, 176, 84)),
        ),
        CompletionKind::Method => (
            "fn",
            pick(Color32::from_rgb(0, 102, 178), Color32::from_rgb(96, 178, 255)),
        ),
        CompletionKind::Collection => (
            "C",
            pick(Color32::from_rgb(40, 170, 70), Color32::from_rgb(50, 215, 75)),
        ),
        CompletionKind::Value => (
            "v",
            pick(Color32::from_rgb(112, 61, 170), Color32::from_rgb(178, 129, 235)),
        ),
    }
}

fn build_highlighted_label_job(
    label: &str,
    match_indices: &[usize],
    is_selected: bool,
    theme: ThemeMode,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let base_color = if is_selected {
        selected_text_color(theme)
    } else {
        text_color(theme)
    };
    let match_color = if is_selected {
        Color32::WHITE
    } else {
        accent_color(theme)
    };
    let font_id = FontId::monospace(12.2);

    for (char_idx, ch) in label.chars().enumerate() {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        let matched = match_indices.binary_search(&char_idx).is_ok();
        let mut fmt = TextFormat {
            font_id: font_id.clone(),
            color: if matched { match_color } else { base_color },
            ..Default::default()
        };
        if matched {
            fmt.underline = if is_selected {
                Stroke::new(1.0_f32, Color32::from_white_alpha(200))
            } else {
                Stroke::NONE
            };
        }
        job.append(s, 0.0, fmt);
    }
    job
}

fn render_autocomplete_popup(
    ctx: &egui::Context,
    tab_id: u64,
    caret_rect: Rect,
    comp: &CompletionResult,
    ac_state: &mut AutocompleteUiState,
    theme: ThemeMode,
    lang: Language,
) -> PopupOutput {
    let row_h = 24.0_f32;
    let max_visible_rows = 8usize;
    let visible_rows = comp.items.len().min(max_visible_rows);
    let list_h = visible_rows as f32 * row_h + 6.0;
    let footer_h = 20.0_f32;
    let total_h = list_h + footer_h + 2.0;

    let longest_chars = comp
        .items
        .iter()
        .take(30)
        .map(|it| it.label.chars().count() + it.detail.chars().count())
        .max()
        .unwrap_or(20);
    let popup_w = (longest_chars as f32 * 7.6 + 62.0).clamp(270.0, 380.0);

    let screen = ctx.screen_rect();
    let x = caret_rect.min.x.clamp(
        screen.min.x + 8.0,
        (screen.max.x - popup_w - 8.0).max(screen.min.x + 8.0),
    );
    let below_y = caret_rect.max.y + 4.0;
    let y = if below_y + total_h <= screen.max.y - 8.0 {
        below_y
    } else {
        (caret_rect.min.y - total_h - 4.0).max(screen.min.y + 8.0)
    };

    let bg = match theme {
        ThemeMode::Light => Color32::from_rgb(252, 252, 254),
        ThemeMode::Dark => Color32::from_rgb(42, 42, 46),
    };

    let mut clicked_index: Option<usize> = None;
    let popup_id = Id::new("query_ac_popup").with(tab_id);

    let area_resp = Area::new(popup_id)
        .order(Order::Foreground)
        .fixed_pos(pos2(x, y))
        .interactable(true)
        .show(ctx, |ui| {
            Frame::new()
                .fill(bg)
                .stroke(Stroke::new(1.0_f32, border_color(theme)))
                .corner_radius(CornerRadius::same(7))
                .shadow(ui.visuals().popup_shadow)
                .inner_margin(Margin::same(0))
                .show(ui, |ui| {
                    ui.set_width(popup_w);
                    ui.spacing_mut().item_spacing.y = 0.0;

                    Frame::new()
                        .inner_margin(Margin::symmetric(4, 3))
                        .show(ui, |ui| {
                            ScrollArea::vertical()
                                .id_salt(format!("query_ac_scroll_{tab_id}"))
                                .max_height(list_h - 6.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    let row_w = ui.available_width();

                                    for (idx, item) in comp.items.iter().enumerate() {
                                        let is_selected = idx == ac_state.selected;
                                        let (rect, resp) = ui.allocate_exact_size(
                                            vec2(row_w, row_h),
                                            Sense::click(),
                                        );

                                        if ac_state.scroll_to_selected && is_selected {
                                            resp.scroll_to_me(Some(Align::Center));
                                            ac_state.scroll_to_selected = false;
                                        }

                                        if resp.hovered() && !is_selected {
                                            ui.painter().rect_filled(
                                                rect,
                                                CornerRadius::same(4),
                                                hover_overlay(theme),
                                            );
                                        } else if is_selected {
                                            ui.painter().rect_filled(
                                                rect,
                                                CornerRadius::same(4),
                                                row_selected_bg(theme),
                                            );
                                        }

                                        if ui.is_rect_visible(rect) {
                                            let p = ui.painter();
                                            let cy = rect.center().y;

                                            let (glyph, badge_color) =
                                                kind_badge_style(item, theme);
                                            let badge_rect = Rect::from_center_size(
                                                pos2(rect.min.x + 14.0, cy),
                                                vec2(17.0, 15.0),
                                            );
                                            let (badge_bg, badge_fg) = if is_selected {
                                                (Color32::from_white_alpha(42), Color32::WHITE)
                                            } else {
                                                let alpha = match theme {
                                                    ThemeMode::Light => 30,
                                                    ThemeMode::Dark => 48,
                                                };
                                                (
                                                    Color32::from_rgba_unmultiplied(
                                                        badge_color.r(),
                                                        badge_color.g(),
                                                        badge_color.b(),
                                                        alpha,
                                                    ),
                                                    badge_color,
                                                )
                                            };
                                            p.rect_filled(
                                                badge_rect,
                                                CornerRadius::same(3),
                                                badge_bg,
                                            );
                                            p.text(
                                                badge_rect.center(),
                                                Align2::CENTER_CENTER,
                                                glyph,
                                                FontId::monospace(8.8),
                                                badge_fg,
                                            );

                                            let detail_color = if is_selected {
                                                Color32::from_white_alpha(205)
                                            } else {
                                                muted_text_color(theme)
                                            };
                                            let detail_galley = p.layout_no_wrap(
                                                item.detail.clone(),
                                                FontId::proportional(10.8),
                                                detail_color,
                                            );
                                            let detail_w = detail_galley.size().x;
                                            let detail_x = rect.max.x - 8.0 - detail_w;
                                            p.galley(
                                                pos2(detail_x, cy - detail_galley.size().y * 0.5),
                                                detail_galley,
                                                detail_color,
                                            );

                                            let label_x = badge_rect.max.x + 7.0;
                                            let label_clip = Rect::from_min_max(
                                                pos2(label_x, rect.min.y),
                                                pos2(
                                                    (detail_x - 8.0).max(label_x + 20.0),
                                                    rect.max.y,
                                                ),
                                            );
                                            let job = build_highlighted_label_job(
                                                &item.label,
                                                &item.match_indices,
                                                is_selected,
                                                theme,
                                            );
                                            let label_galley = ui.fonts(|f| f.layout_job(job));
                                            p.with_clip_rect(label_clip).galley(
                                                pos2(label_x, cy - label_galley.size().y * 0.5),
                                                label_galley,
                                                text_color(theme),
                                            );
                                        }

                                        if resp.clicked() {
                                            clicked_index = Some(idx);
                                        }
                                    }
                                });
                        });

                    let sep = ui.available_rect_before_wrap();
                    ui.painter().line_segment(
                        [pos2(sep.min.x, sep.min.y), pos2(sep.max.x, sep.min.y)],
                        Stroke::new(1.0_f32, gridline_color(theme)),
                    );
                    Frame::new()
                        .fill(gutter_bg(theme))
                        .corner_radius(CornerRadius {
                            nw: 0,
                            ne: 0,
                            sw: 7,
                            se: 7,
                        })
                        .inner_margin(Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                vec2(popup_w - 16.0, footer_h - 4.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    if let Some(coll) = &comp.source_collection {
                                        let label = match lang {
                                            Language::Zh => {
                                                format!("{coll} · {} 项", comp.items.len())
                                            }
                                            Language::En => {
                                                format!("{coll} · {}", comp.items.len())
                                            }
                                        };
                                        ui.label(
                                            RichText::new(label)
                                                .size(10.0)
                                                .color(muted_text_color(theme)),
                                        );
                                    }
                                    ui.with_layout(
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
                                            let hint = lang.t(
                                                "↑↓ 选择  Tab/↵ 插入  Esc",
                                                "↑↓ Move  Tab/↵ Insert  Esc",
                                            );
                                            ui.label(
                                                RichText::new(hint)
                                                    .size(10.0)
                                                    .color(muted_text_color(theme)),
                                            );
                                        },
                                    );
                                },
                            );
                        });
                });
        });

    let rect = area_resp.response.rect;
    let _ = StrokeKind::Inside;
    PopupOutput {
        rect,
        clicked_index,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::code_editor::{
        apply_auto_pair_char, apply_pair_backspace, apply_smart_enter, apply_tab_indent,
    };

    #[test]
    fn smart_enter_expands_empty_braces_and_preserves_indent() {
        let mut s = "db.users.find({})".to_string();
        let pos = byte_to_char(&s, s.find('{').unwrap() + 1);
        let next = apply_smart_enter(&mut s, CCursorRange::one(CCursor::new(pos)));
        assert_eq!(s, "db.users.find({\n  \n})");
        assert_eq!(
            &s[..char_to_byte(&s, next.primary.index)],
            "db.users.find({\n  "
        );

        let line_end = byte_to_char(&s, s.find("  \n").unwrap() + 2);
        s.insert_str(char_to_byte(&s, line_end), "status: 'ok',");
        let after_comma = byte_to_char(&s, s.find("',").unwrap() + 2);
        let next2 = apply_smart_enter(&mut s, CCursorRange::one(CCursor::new(after_comma)));
        assert_eq!(s, "db.users.find({\n  status: 'ok',\n  \n})");
        assert_eq!(
            &s[..char_to_byte(&s, next2.primary.index)],
            "db.users.find({\n  status: 'ok',\n  "
        );
    }

    #[test]
    fn auto_pair_closes_overtypes_wraps_and_pair_backspaces() {
        let mut s = "db.users.find()".to_string();
        let pos = byte_to_char(&s, s.find('(').unwrap() + 1);
        let next = apply_auto_pair_char(&mut s, CCursorRange::one(CCursor::new(pos)), '{').unwrap();
        assert_eq!(s, "db.users.find({})");
        assert_eq!(next.primary.index, pos + 1);

        let skip = apply_auto_pair_char(&mut s, next, '}').unwrap();
        assert_eq!(s, "db.users.find({})");
        assert_eq!(skip.primary.index, pos + 2);

        let del = apply_pair_backspace(&mut s, next).unwrap();
        assert_eq!(s, "db.users.find()");
        assert_eq!(del.primary.index, pos);

        let mut s2 = "db.users.find({ status: active })".to_string();
        let a_start = byte_to_char(&s2, s2.find("active").unwrap());
        let a_end = a_start + 6;
        let wrapped = apply_auto_pair_char(
            &mut s2,
            CCursorRange::two(CCursor::new(a_start), CCursor::new(a_end)),
            '\'',
        )
        .unwrap();
        assert_eq!(s2, "db.users.find({ status: 'active' })");
        assert_eq!(wrapped.primary.index, a_end + 1);
    }

    #[test]
    fn tab_and_shift_tab_indent_and_outdent_multiline_selection() {
        let mut s = "{\n  a: 1,\n  b: 2\n}".to_string();
        let start = byte_to_char(&s, 2);
        let end = byte_to_char(&s, s.len() - 2);
        let indented = apply_tab_indent(
            &mut s,
            CCursorRange::two(CCursor::new(start), CCursor::new(end)),
            false,
        );
        assert_eq!(s, "{\n    a: 1,\n    b: 2\n}");

        let _ = apply_tab_indent(&mut s, indented, true);
        assert_eq!(s, "{\n  a: 1,\n  b: 2\n}");
    }

    #[test]
    fn headless_query_bar_auto_completes_navigates_and_formats() {
        use mongodb::bson::{doc, oid::ObjectId};

        let ctx = egui::Context::default();
        let mut schema = CollectionSchema::new();
        schema.merge_documents(&[doc! {
            "_id": ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap(),
            "status": "active",
            "createdAt": "2026-01-01",
            "profile": { "nickname": "alice" },
        }]);
        schema.sampled = true;

        let mut form = QueryFormState::new("users", 50);
        let colls = vec!["users".to_string(), "orders".to_string()];
        let editor_id = Id::new("query_script_editor_input").with(1_u64);

        let run_frame = |ctx: &egui::Context,
                         raw: egui::RawInput,
                         form: &mut QueryFormState| {
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let det = crate::mongo::extract_collection_target(&form.script, "users");
                    render_query_bar(
                        ui,
                        1,
                        form,
                        "local",
                        "app",
                        "users",
                        det.as_ref(),
                        &colls,
                        Some(&schema),
                        false,
                        140.0,
                        ThemeMode::Light,
                        Language::Zh,
                    );
                });
            });
        };

        run_frame(&ctx, egui::RawInput::default(), &mut form);
        let open_pos = byte_to_char(&form.script, form.script.find('{').unwrap() + 1);
        store_cursor(&ctx, editor_id, CCursorRange::one(CCursor::new(open_pos)));
        ctx.memory_mut(|m| m.request_focus(editor_id));
        run_frame(&ctx, egui::RawInput::default(), &mut form);
        assert!(ctx.memory(|m| m.has_focus(editor_id)));
        assert!(!form.autocomplete.open);

        let mut raw_enter = egui::RawInput::default();
        raw_enter.events.push(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        run_frame(&ctx, raw_enter, &mut form);
        assert_eq!(form.script, "db.getCollection('users').find({\n  \n})");

        let mut raw_st = egui::RawInput::default();
        raw_st.events.push(Event::Text("st".to_string()));
        run_frame(&ctx, raw_st, &mut form);
        assert_eq!(form.script, "db.getCollection('users').find({\n  st\n})");
        assert!(form.autocomplete.open);

        let mut raw_tab = egui::RawInput::default();
        raw_tab.events.push(Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        run_frame(&ctx, raw_tab, &mut form);
        assert_eq!(
            form.script,
            "db.getCollection('users').find({\n  status: \n})"
        );
        assert!(!form.autocomplete.open);

        let mut raw_quote = egui::RawInput::default();
        raw_quote.events.push(Event::Text("'".to_string()));
        run_frame(&ctx, raw_quote, &mut form);
        assert_eq!(
            form.script,
            "db.getCollection('users').find({\n  status: ''\n})"
        );

        let mut raw_val = egui::RawInput::default();
        raw_val.events.push(Event::Text("active".to_string()));
        run_frame(&ctx, raw_val, &mut form);
        assert_eq!(
            form.script,
            "db.getCollection('users').find({\n  status: 'active'\n})"
        );

        form.script = "db.getCollection('users').find({status:'active','profile.nickname':'alice'}).sort({createdAt:-1}).limit(10)".to_string();
        run_frame(&ctx, egui::RawInput::default(), &mut form);
        let mut raw_fmt = egui::RawInput::default();
        raw_fmt.events.push(Event::Key {
            key: Key::F,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND | Modifiers::SHIFT,
        });
        run_frame(&ctx, raw_fmt, &mut form);
        assert!(form
            .script
            .contains("  .find({\n    status: 'active',\n    'profile.nickname': 'alice'\n  })"));
        assert!(form.script.contains("  .sort({ createdAt: -1 })"));
        assert!(form.script.contains("  .limit(10)"));
    }

    #[test]
    fn headless_autocomplete_arrow_enter_escape_ctrl_space_and_mouse_click() {
        use mongodb::bson::doc;

        let ctx = egui::Context::default();
        let mut schema = CollectionSchema::new();
        schema.merge_documents(&[doc! {
            "_id": 1_i32,
            "state": "open",
            "status": "active",
            "storeId": "s01",
            "订单号": "ORD-001",
        }]);
        schema.sampled = true;

        let mut form = QueryFormState::new("orders", 50);
        let colls = vec!["orders".to_string()];
        let editor_id = Id::new("query_script_editor_input").with(2_u64);

        let run_frame = |ctx: &egui::Context,
                         raw: egui::RawInput,
                         form: &mut QueryFormState| {
            ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let det = crate::mongo::extract_collection_target(&form.script, "orders");
                    render_query_bar(
                        ui,
                        2,
                        form,
                        "local",
                        "shop",
                        "orders",
                        det.as_ref(),
                        &colls,
                        Some(&schema),
                        false,
                        140.0,
                        ThemeMode::Dark,
                        Language::Zh,
                    );
                });
            })
        };

        run_frame(&ctx, egui::RawInput::default(), &mut form);
        let open_pos = byte_to_char(&form.script, form.script.find('{').unwrap() + 1);
        store_cursor(&ctx, editor_id, CCursorRange::one(CCursor::new(open_pos)));
        ctx.memory_mut(|m| m.request_focus(editor_id));
        run_frame(&ctx, egui::RawInput::default(), &mut form);

        let mut raw = egui::RawInput::default();
        raw.events.push(Event::Text("st".to_string()));
        run_frame(&ctx, raw, &mut form);
        assert!(form.autocomplete.open);
        assert_eq!(form.autocomplete.selected, 0);

        let mut raw_down = egui::RawInput::default();
        raw_down.events.push(Event::Key {
            key: Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        run_frame(&ctx, raw_down, &mut form);
        assert_eq!(form.autocomplete.selected, 1);

        let mut raw_enter = egui::RawInput::default();
        raw_enter.events.push(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        run_frame(&ctx, raw_enter, &mut form);
        assert!(!form.autocomplete.open);
        assert!(!form.script.contains('\n'));
        assert!(form.script.contains("status: "));

        form.script = "db.getCollection('orders').find({ st })".to_string();
        let st_end = byte_to_char(&form.script, form.script.find("st").unwrap() + 2);
        store_cursor(&ctx, editor_id, CCursorRange::one(CCursor::new(st_end)));
        form.autocomplete.open = true;
        run_frame(&ctx, egui::RawInput::default(), &mut form);
        assert!(form.autocomplete.open);

        let mut raw_esc = egui::RawInput::default();
        raw_esc.events.push(Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        run_frame(&ctx, raw_esc, &mut form);
        assert!(!form.autocomplete.open);
        run_frame(&ctx, egui::RawInput::default(), &mut form);
        assert!(!form.autocomplete.open);

        form.script = "db.getCollection('orders').find({  })".to_string();
        let mid = byte_to_char(&form.script, form.script.find("{ ").unwrap() + 2);
        store_cursor(&ctx, editor_id, CCursorRange::one(CCursor::new(mid)));
        ctx.memory_mut(|m| m.request_focus(editor_id));
        run_frame(&ctx, egui::RawInput::default(), &mut form);
        assert!(!form.autocomplete.open);

        let mut raw_ctrl_space = egui::RawInput::default();
        raw_ctrl_space.events.push(Event::Key {
            key: Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        });
        run_frame(&ctx, raw_ctrl_space, &mut form);
        assert!(form.autocomplete.open);

        let caret_rect = form.autocomplete.last_caret_rect.expect("caret rect saved");
        let click_pos = pos2(caret_rect.min.x + 60.0, caret_rect.max.y + 18.0);

        let mut raw_down_mouse = egui::RawInput::default();
        raw_down_mouse.events.push(Event::PointerMoved(click_pos));
        raw_down_mouse.events.push(Event::PointerButton {
            pos: click_pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        run_frame(&ctx, raw_down_mouse, &mut form);
        assert!(form.autocomplete.open);

        let mut raw_up_mouse = egui::RawInput::default();
        raw_up_mouse.events.push(Event::PointerMoved(click_pos));
        raw_up_mouse.events.push(Event::PointerButton {
            pos: click_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        run_frame(&ctx, raw_up_mouse, &mut form);
        assert!(!form.autocomplete.open);
        assert!(form.script.contains("_id: "));
    }
}

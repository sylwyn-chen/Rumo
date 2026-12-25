use egui::text::{CCursor, CCursorRange};
use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, Event, FontId, Frame, Id, Key, Margin, Modifiers,
    Rect, ScrollArea, Shape, Stroke, StrokeKind, TextEdit, TextStyle, Ui,
};

use crate::config::ThemeMode;
use crate::ui::code_highlight::highlight_mongo_shell;
use crate::ui::theme::{
    accent_color, border_color, gridline_color, gutter_bg, muted_text_color, text_color,
};

pub const INDENT_STEP: &str = "  ";
const FRAME_RADIUS: u8 = 6;
const FRAME_INNER_MARGIN: i8 = 2;

pub fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

pub fn byte_to_char(s: &str, byte_idx: usize) -> usize {
    let mut b = byte_idx.min(s.len());
    while b > 0 && !s.is_char_boundary(b) {
        b -= 1;
    }
    s[..b].chars().count()
}

pub fn sorted_char_bounds(range: CCursorRange) -> (usize, usize) {
    let a = range.primary.index;
    let b = range.secondary.index;
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

pub fn store_cursor(ctx: &egui::Context, editor_id: Id, range: CCursorRange) {
    let mut state = TextEdit::load_state(ctx, editor_id).unwrap_or_default();
    state.cursor.set_char_range(Some(range));
    state.store(ctx, editor_id);
}

#[derive(Clone, Copy, Default)]
struct ImeTrackState {
    last_pass: u64,
    active_this_pass: bool,
    composing_ongoing: bool,
}

pub fn is_ime_active(ctx: &egui::Context, editor_id: Id) -> bool {
    let pass = ctx.cumulative_pass_nr();
    let key = editor_id.with("rumo_ime_track");
    let has_focus = ctx.memory(|m| m.has_focus(editor_id));

    let mut st: ImeTrackState = ctx.data(|d| d.get_temp(key)).unwrap_or_default();
    if st.last_pass == pass {
        return st.active_this_pass;
    }

    let mut composing = if has_focus {
        st.composing_ongoing
    } else {
        false
    };
    let mut active_this_pass = composing;

    ctx.input(|i| {
        for ev in &i.events {
            if let Event::Ime(ime) = ev {
                match ime {
                    egui::ImeEvent::Preedit(s) => {
                        if s.is_empty() {
                            composing = false;
                        } else {
                            composing = true;
                            active_this_pass = true;
                        }
                    }
                    egui::ImeEvent::Commit(_) => {
                        active_this_pass = true;
                        composing = false;
                    }
                    egui::ImeEvent::Disabled => {
                        composing = false;
                    }
                    egui::ImeEvent::Enabled => {}
                }
            }
        }
    });

    st = ImeTrackState {
        last_pass: pass,
        active_this_pass,
        composing_ongoing: composing,
    };
    ctx.data_mut(|d| d.insert_temp(key, st));
    active_this_pass
}

pub fn consume_format_shortcut(ui: &mut Ui) -> bool {
    ui.input_mut(|i| {
        if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::F) {
            return true;
        }
        if i.consume_key(Modifiers::ALT | Modifiers::SHIFT, Key::F) {
            i.events.retain(|ev| !matches!(ev, Event::Text(_)));
            return true;
        }
        false
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LexZone {
    Code,
    String(char),
    Comment,
}

fn cursor_lex_zone(text: &str, cursor_byte: usize) -> LexZone {
    let slice = &text[..cursor_byte.min(text.len())];
    let bytes = slice.as_bytes();
    let mut i = 0;
    let mut in_string: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_string {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_string = None;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            if i >= bytes.len() {
                return LexZone::Comment;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return LexZone::Comment;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            in_string = Some(b);
        }
        i += 1;
    }

    match in_string {
        Some(q) => LexZone::String(q as char),
        None => LexZone::Code,
    }
}

pub fn apply_smart_enter(script: &mut String, range: CCursorRange) -> CCursorRange {
    let (min_idx, max_idx) = sorted_char_bounds(range);
    let start_b = char_to_byte(script, min_idx);
    let end_b = char_to_byte(script, max_idx);
    if start_b != end_b {
        script.replace_range(start_b..end_b, "");
    }

    let line_start = script[..start_b].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let line_before = &script[line_start..start_b];
    let indent: String = line_before
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();

    let before_trim_end = line_before.trim_end_matches([' ', '\t']);
    let line_end = script[start_b..]
        .find('\n')
        .map(|p| start_b + p)
        .unwrap_or(script.len());
    let after_on_line = &script[start_b..line_end];
    let after_trim_start = after_on_line.trim_start_matches([' ', '\t']);

    let prev_non_space = before_trim_end.chars().next_back();
    let next_non_space = after_trim_start.chars().next();

    let is_pair = matches!(
        (prev_non_space, next_non_space),
        (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')'))
    );

    if is_pair {
        let replace_from = line_start + before_trim_end.len();
        let replace_to = start_b + (after_on_line.len() - after_trim_start.len());
        let insert = format!("\n{indent}{INDENT_STEP}\n{indent}");
        let cursor_byte = replace_from + 1 + indent.len() + INDENT_STEP.len();
        script.replace_range(replace_from..replace_to, &insert);
        return CCursorRange::one(CCursor::new(byte_to_char(script, cursor_byte)));
    }

    let increase_indent = matches!(prev_non_space, Some('{') | Some('[') | Some('('));

    let insert = if increase_indent {
        format!("\n{indent}{INDENT_STEP}")
    } else {
        format!("\n{indent}")
    };
    let cursor_byte = start_b + insert.len();
    script.insert_str(start_b, &insert);
    CCursorRange::one(CCursor::new(byte_to_char(script, cursor_byte)))
}

pub fn apply_tab_indent(script: &mut String, range: CCursorRange, outdent: bool) -> CCursorRange {
    let (min_idx, max_idx) = sorted_char_bounds(range);
    let start_b = char_to_byte(script, min_idx);
    let end_b = char_to_byte(script, max_idx);

    if !outdent && start_b == end_b {
        script.insert_str(start_b, INDENT_STEP);
        let new_c = byte_to_char(script, start_b + INDENT_STEP.len());
        return CCursorRange::one(CCursor::new(new_c));
    }

    let first_line_start = script[..start_b].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let effective_end = if end_b > start_b && script[..end_b].ends_with('\n') {
        end_b - 1
    } else {
        end_b
    };
    let last_line_end = script[effective_end..]
        .find('\n')
        .map(|p| effective_end + p)
        .unwrap_or(script.len());

    let block = &script[first_line_start..last_line_end];
    let mut new_block = String::with_capacity(block.len() + 16);
    let mut first_line_delta: isize = 0;
    let mut total_delta: isize = 0;

    for (idx, line) in block.split('\n').enumerate() {
        if idx > 0 {
            new_block.push('\n');
        }
        if outdent {
            let remove_bytes = if line.starts_with(INDENT_STEP) {
                INDENT_STEP.len()
            } else if line.starts_with('\t') || line.starts_with(' ') {
                1
            } else {
                0
            };
            new_block.push_str(&line[remove_bytes..]);
            if idx == 0 {
                first_line_delta = -(remove_bytes as isize);
            }
            total_delta -= remove_bytes as isize;
        } else {
            new_block.push_str(INDENT_STEP);
            new_block.push_str(line);
            if idx == 0 {
                first_line_delta = INDENT_STEP.len() as isize;
            }
            total_delta += INDENT_STEP.len() as isize;
        }
    }

    script.replace_range(first_line_start..last_line_end, &new_block);

    let new_start_b = (start_b as isize + first_line_delta).max(first_line_start as isize) as usize;
    let new_end_b = (end_b as isize + total_delta).max(new_start_b as isize) as usize;

    if start_b == end_b {
        CCursorRange::one(CCursor::new(byte_to_char(script, new_start_b)))
    } else {
        CCursorRange::two(
            CCursor::new(byte_to_char(script, new_start_b)),
            CCursor::new(byte_to_char(script, new_end_b)),
        )
    }
}

pub fn apply_auto_pair_char(
    script: &mut String,
    range: CCursorRange,
    ch: char,
) -> Option<CCursorRange> {
    let (min_idx, max_idx) = sorted_char_bounds(range);
    let start_b = char_to_byte(script, min_idx);
    let end_b = char_to_byte(script, max_idx);
    let has_selection = start_b != end_b;

    let closing_for = |open: char| -> Option<char> {
        match open {
            '{' => Some('}'),
            '[' => Some(']'),
            '(' => Some(')'),
            '\'' => Some('\''),
            '"' => Some('"'),
            _ => None,
        }
    };

    if has_selection {
        let close = closing_for(ch)?;
        let selected = script[start_b..end_b].to_string();
        let replacement = format!("{ch}{selected}{close}");
        script.replace_range(start_b..end_b, &replacement);
        let new_start = byte_to_char(script, start_b + ch.len_utf8());
        let new_end = byte_to_char(script, start_b + ch.len_utf8() + selected.len());
        return Some(CCursorRange::two(
            CCursor::new(new_start),
            CCursor::new(new_end),
        ));
    }

    let zone = cursor_lex_zone(script, start_b);
    let prev_ch = script[..start_b].chars().next_back();
    let next_ch = script[start_b..].chars().next();

    if matches!(ch, '}' | ']' | ')') {
        if zone == LexZone::Code {
            if next_ch == Some(ch) {
                let next_c = byte_to_char(script, start_b + ch.len_utf8());
                return Some(CCursorRange::one(CCursor::new(next_c)));
            }
            let line_start = script[..start_b].rfind('\n').map(|p| p + 1).unwrap_or(0);
            let line_before = &script[line_start..start_b];
            if line_before.len() >= INDENT_STEP.len() && line_before.chars().all(|c| c == ' ') {
                let cut_start = start_b - INDENT_STEP.len();
                let mut s_ch = [0u8; 4];
                let ch_str = ch.encode_utf8(&mut s_ch);
                script.replace_range(cut_start..start_b, ch_str);
                let next_c = byte_to_char(script, cut_start + ch_str.len());
                return Some(CCursorRange::one(CCursor::new(next_c)));
            }
        }
        return None;
    }

    if ch == '\'' || ch == '"' {
        if zone == LexZone::String(ch) && next_ch == Some(ch) && prev_ch != Some('\\') {
            let next_c = byte_to_char(script, start_b + ch.len_utf8());
            return Some(CCursorRange::one(CCursor::new(next_c)));
        }
        if zone != LexZone::Code {
            return None;
        }
        let prev_is_word = prev_ch.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let next_allows = next_ch.is_none_or(|c| {
            c.is_whitespace() || matches!(c, ',' | ')' | ']' | '}' | ';' | ':')
        });
        if !prev_is_word && next_allows {
            let pair = format!("{ch}{ch}");
            script.insert_str(start_b, &pair);
            let mid_c = byte_to_char(script, start_b + ch.len_utf8());
            return Some(CCursorRange::one(CCursor::new(mid_c)));
        }
        return None;
    }

    if let Some(close) = closing_for(ch) {
        if zone != LexZone::Code {
            return None;
        }
        let next_allows = next_ch.is_none_or(|c| {
            c.is_whitespace() || matches!(c, ',' | ')' | ']' | '}' | ';' | ':')
        });
        if next_allows {
            let pair = format!("{ch}{close}");
            script.insert_str(start_b, &pair);
            let mid_c = byte_to_char(script, start_b + ch.len_utf8());
            return Some(CCursorRange::one(CCursor::new(mid_c)));
        }
    }

    None
}

pub fn apply_pair_backspace(script: &mut String, range: CCursorRange) -> Option<CCursorRange> {
    let (min_idx, max_idx) = sorted_char_bounds(range);
    if min_idx != max_idx || min_idx == 0 {
        return None;
    }
    let pos_b = char_to_byte(script, min_idx);
    let prev_ch = script[..pos_b].chars().next_back()?;
    let next_ch = script[pos_b..].chars().next()?;
    let is_empty_pair = matches!(
        (prev_ch, next_ch),
        ('{', '}') | ('[', ']') | ('(', ')') | ('\'', '\'') | ('"', '"')
    );
    if !is_empty_pair {
        return None;
    }
    let del_start = pos_b - prev_ch.len_utf8();
    let del_end = pos_b + next_ch.len_utf8();
    script.replace_range(del_start..del_end, "");
    Some(CCursorRange::one(CCursor::new(byte_to_char(
        script, del_start,
    ))))
}

pub fn handle_smart_code_keys(
    ui: &mut Ui,
    editor_id: Id,
    text: &mut String,
    allow_tab_indent: bool,
) -> bool {
    if !ui.memory(|m| m.has_focus(editor_id)) {
        return false;
    }
    if is_ime_active(ui.ctx(), editor_id) {
        return false;
    }
    let Some(cr) = TextEdit::load_state(ui.ctx(), editor_id).and_then(|s| s.cursor.char_range())
    else {
        return false;
    };

    let has_text_or_paste = ui.input(|i| {
        i.events
            .iter()
            .any(|ev| matches!(ev, Event::Text(_) | Event::Paste(_)))
    });

    if !has_text_or_paste && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
        let next_cr = apply_smart_enter(text, cr);
        store_cursor(ui.ctx(), editor_id, next_cr);
        return true;
    }

    if !has_text_or_paste && allow_tab_indent {
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) {
            let next_cr = apply_tab_indent(text, cr, false);
            store_cursor(ui.ctx(), editor_id, next_cr);
            return true;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Tab)) {
            let next_cr = apply_tab_indent(text, cr, true);
            store_cursor(ui.ctx(), editor_id, next_cr);
            return true;
        }
    }

    if !has_text_or_paste
        && ui.input(|i| {
            i.events.iter().any(|ev| {
                matches!(
                    ev,
                    Event::Key {
                        key: Key::Backspace,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.is_none()
                )
            })
        })
    {
        if let Some(next_cr) = apply_pair_backspace(text, cr) {
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Backspace));
            store_cursor(ui.ctx(), editor_id, next_cr);
            return true;
        }
    }

    let pair_char_idx = ui.input(|i| {
        for (idx, ev) in i.events.iter().enumerate() {
            match ev {
                Event::Text(t) => {
                    let mut chars = t.chars();
                    let c = chars.next()?;
                    if chars.next().is_none()
                        && matches!(c, '{' | '[' | '(' | '\'' | '"' | '}' | ']' | ')')
                    {
                        return Some((idx, c));
                    }
                    return None;
                }
                Event::Paste(_) => return None,
                Event::Key {
                    key: Key::Backspace | Key::Delete | Key::Enter | Key::Tab,
                    pressed: true,
                    ..
                } => return None,
                _ => {}
            }
        }
        None
    });
    if let Some((ev_idx, ch)) = pair_char_idx {
        if let Some(next_cr) = apply_auto_pair_char(text, cr, ch) {
            ui.input_mut(|i| {
                if ev_idx < i.events.len() {
                    i.events.remove(ev_idx);
                }
            });
            store_cursor(ui.ctx(), editor_id, next_cr);
            return true;
        }
    }

    false
}

pub struct CodeEditorParams<'a> {
    pub editor_id: Id,
    pub scroll_id: String,
    pub text: &'a mut String,
    pub height: f32,
    pub hint: &'a str,
    pub lock_focus: bool,
    pub theme: ThemeMode,
    pub bg_color: Color32,
    pub min_gutter_width: f32,
    pub handle_smart_editing: bool,
    pub force_scroll_to_caret: bool,
}

pub struct CodeEditorRenderOutput {
    pub text_edit_output: egui::text_edit::TextEditOutput,
    pub frame_rect: Rect,
    pub content_height: f32,
}

fn compute_gutter_width(text: &str, min_width: f32) -> f32 {
    let line_count = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let digits = (line_count.max(10) as f32).log10().floor() as usize + 1;
    (digits as f32 * 7.2 + 15.0).max(min_width)
}

pub fn render_highlighted_code_editor(
    ui: &mut Ui,
    params: CodeEditorParams<'_>,
) -> CodeEditorRenderOutput {
    let CodeEditorParams {
        editor_id,
        scroll_id,
        text,
        height,
        hint,
        lock_focus,
        theme,
        bg_color,
        min_gutter_width,
        handle_smart_editing,
        force_scroll_to_caret,
    } = params;

    let _ = is_ime_active(ui.ctx(), editor_id);

    let edited_by_smart_key = if handle_smart_editing {
        handle_smart_code_keys(ui, editor_id, text, lock_focus)
    } else {
        false
    };

    let has_focus_before = ui.memory(|m| m.has_focus(editor_id));
    let gutter_total_w = compute_gutter_width(text, min_gutter_width);
    let margin_f = FRAME_INNER_MARGIN as f32;
    let gutter_inner_w = (gutter_total_w - margin_f).max(20.0);
    let row_h = ui.text_style_height(&TextStyle::Monospace);

    let bg_slot = ui.painter().add(Shape::Noop);
    let gutter_bg_slot = ui.painter().add(Shape::Noop);
    let gutter_sep_slot = ui.painter().add(Shape::Noop);

    let mut editor_out: Option<egui::text_edit::TextEditOutput> = None;

    let frame_resp = Frame::new()
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(FRAME_RADIUS))
        .inner_margin(Margin::same(FRAME_INNER_MARGIN))
        .show(ui, |ui| {
            let outer_w = ui.available_width();
            let scroll_h = (height - margin_f * 2.0).max(row_h + 10.0);
            let viewport_rect = Rect::from_min_size(ui.cursor().min, vec2(outer_w, scroll_h));

            ui.visuals_mut().clip_rect_margin = 0.0;

            ScrollArea::vertical()
                .id_salt(scroll_id)
                .min_scrolled_height(0.0)
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let strict_clip = ui.clip_rect().intersect(viewport_rect);
                    ui.set_clip_rect(strict_clip);
                    ui.set_width(outer_w);
                    let content_left = ui.cursor().min.x;

                    let active_line_slot = ui.painter().add(Shape::Noop);

                    let active_cursor_byte = TextEdit::load_state(ui.ctx(), editor_id)
                        .and_then(|s| s.cursor.char_range())
                        .map(|r| char_to_byte(text, r.primary.index));
                    let font_id = TextStyle::Monospace.resolve(ui.style());

                    let mut layouter =
                        |ui: &Ui, s: &str, wrap_width: f32| -> std::sync::Arc<egui::Galley> {
                            let job = highlight_mongo_shell(
                                s,
                                font_id.clone(),
                                wrap_width,
                                theme,
                                if has_focus_before {
                                    active_cursor_byte
                                } else {
                                    None
                                },
                            );
                            ui.fonts(|f| f.layout_job(job))
                        };

                    let out = ui
                        .horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(gutter_inner_w);

                            Frame::new()
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    let code_w = (outer_w - gutter_inner_w - 16.0).max(60.0);
                                    let min_h = (scroll_h - 10.0).max(row_h);
                                    let mut edit = TextEdit::multiline(text)
                                        .id(editor_id)
                                        .code_editor()
                                        .frame(false)
                                        .hint_text(hint)
                                        .desired_width(code_w)
                                        .min_size(vec2(code_w, min_h))
                                        .layouter(&mut layouter);
                                    if lock_focus {
                                        edit = edit.lock_focus(true);
                                    }
                                    edit.show(ui)
                                })
                                .inner
                        })
                        .inner;

                    let active_visual_row = out.cursor_range.map(|cr| cr.primary.rcursor.row);

                    if edited_by_smart_key || force_scroll_to_caret {
                        if let Some(cr) = out.cursor_range {
                            let caret = out
                                .galley
                                .pos_from_cursor(&cr.primary)
                                .translate(out.galley_pos.to_vec2());
                            ui.scroll_to_rect(caret.expand(6.0), None);
                        }
                    }

                    if out.response.has_focus() {
                        if let Some(vrow) = active_visual_row {
                            if let Some(row) = out.galley.rows.get(vrow) {
                                let band = Rect::from_min_max(
                                    pos2(
                                        content_left + gutter_inner_w + 1.0,
                                        out.galley_pos.y + row.rect.min.y,
                                    ),
                                    pos2(
                                        content_left + outer_w,
                                        out.galley_pos.y + row.rect.max.y,
                                    ),
                                );
                                let tint = match theme {
                                    ThemeMode::Light => Color32::from_black_alpha(7),
                                    ThemeMode::Dark => Color32::from_white_alpha(9),
                                };
                                ui.painter().set(
                                    active_line_slot,
                                    Shape::rect_filled(band, 0.0_f32, tint),
                                );
                            }
                        }
                    }

                    let mut active_logical_line: Option<usize> = None;
                    {
                        let mut cur_line = 1usize;
                        for (r_idx, row) in out.galley.rows.iter().enumerate() {
                            if Some(r_idx) == active_visual_row {
                                active_logical_line = Some(cur_line);
                            }
                            if row.ends_with_newline {
                                cur_line += 1;
                            }
                        }
                    }

                    let gutter_clip = ui.clip_rect().intersect(Rect::from_min_max(
                        pos2(content_left, ui.clip_rect().min.y),
                        pos2(content_left + gutter_inner_w - 1.0, ui.clip_rect().max.y),
                    ));
                    let gutter_painter = ui.painter().with_clip_rect(gutter_clip);
                    let num_font = FontId::monospace(10.8);
                    let mut logical_line = 1usize;

                    for (r_idx, row) in out.galley.rows.iter().enumerate() {
                        let is_line_start = r_idx == 0
                            || out
                                .galley
                                .rows
                                .get(r_idx - 1)
                                .is_some_and(|prev| prev.ends_with_newline);
                        if is_line_start {
                            let y_center = out.galley_pos.y + row.rect.center().y;
                            if y_center + row_h >= gutter_clip.min.y
                                && y_center - row_h <= gutter_clip.max.y
                            {
                                let is_active = out.response.has_focus()
                                    && active_logical_line == Some(logical_line);
                                let color = if is_active {
                                    text_color(theme)
                                } else {
                                    muted_text_color(theme)
                                };
                                gutter_painter.text(
                                    pos2(content_left + gutter_inner_w - 6.0, y_center),
                                    Align2::RIGHT_CENTER,
                                    logical_line.to_string(),
                                    num_font.clone(),
                                    color,
                                );
                            }
                            logical_line += 1;
                        }
                    }

                    let measured_h = out.galley.size().y.max(row_h);
                    editor_out = Some(out);
                    measured_h
                })
                .inner
        });

    let frame_rect = frame_resp.response.rect;
    let mut out = editor_out.expect("code editor must render");
    if edited_by_smart_key {
        out.response.mark_changed();
    }

    let is_focused = out.response.has_focus() || has_focus_before;
    let border_stroke = if is_focused {
        Stroke::new(1.2_f32, accent_color(theme))
    } else {
        Stroke::new(1.0_f32, border_color(theme))
    };

    let radius = CornerRadius::same(FRAME_RADIUS);
    let sep_x = frame_rect.min.x + gutter_total_w;

    ui.painter()
        .set(bg_slot, Shape::rect_filled(frame_rect, radius, bg_color));
    ui.painter().set(
        gutter_bg_slot,
        Shape::rect_filled(
            Rect::from_min_max(frame_rect.min, pos2(sep_x, frame_rect.max.y)),
            CornerRadius {
                nw: FRAME_RADIUS,
                ne: 0,
                sw: FRAME_RADIUS,
                se: 0,
            },
            gutter_bg(theme),
        ),
    );
    ui.painter().set(
        gutter_sep_slot,
        Shape::line_segment(
            [
                pos2(sep_x, frame_rect.min.y + 1.0),
                pos2(sep_x, frame_rect.max.y - 1.0),
            ],
            Stroke::new(1.0_f32, gridline_color(theme)),
        ),
    );

    ui.painter()
        .rect_stroke(frame_rect, radius, border_stroke, StrokeKind::Inside);

    CodeEditorRenderOutput {
        text_edit_output: out,
        frame_rect,
        content_height: frame_resp.inner,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gutter_and_scrolled_line_numbers_never_overlap_frame_border() {
        let ctx = egui::Context::default();
        let mut text = (1..=60)
            .map(|i| format!("  \"field_{i}\": {i},"))
            .collect::<Vec<_>>()
            .join("\n");
        let editor_id = Id::new("test_scrolled_editor");

        let mut captured_frame = Rect::NOTHING;

        let run_frame = |ctx: &egui::Context,
                         raw: egui::RawInput,
                         text: &mut String,
                         captured: &mut Rect| {
            ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let out = render_highlighted_code_editor(
                        ui,
                        CodeEditorParams {
                            editor_id,
                            scroll_id: "test_scrolled_editor_scroll".to_string(),
                            text,
                            height: 120.0,
                            hint: "",
                            lock_focus: true,
                            theme: ThemeMode::Light,
                            bg_color: Color32::WHITE,
                            min_gutter_width: 30.0,
                            handle_smart_editing: true,
                            force_scroll_to_caret: false,
                        },
                    );
                    *captured = out.frame_rect;
                });
            })
        };

        run_frame(&ctx, egui::RawInput::default(), &mut text, &mut captured_frame);
        assert!(captured_frame.height() > 50.0);

        let mut scroll_input = egui::RawInput::default();
        scroll_input
            .events
            .push(Event::PointerMoved(captured_frame.center()));
        scroll_input.events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -240.0),
            modifiers: Modifiers::NONE,
        });
        let output = run_frame(&ctx, scroll_input, &mut text, &mut captured_frame);

        let mut last_text_idx: Option<usize> = None;
        let mut border_idx: Option<usize> = None;

        for (idx, clipped) in output.shapes.iter().enumerate() {
            match &clipped.shape {
                Shape::Text(_) => {
                    assert!(
                        clipped.clip_rect.min.y >= captured_frame.min.y + 1.5,
                        "text clip top {:?} should stay inside frame top {:?}",
                        clipped.clip_rect.min.y,
                        captured_frame.min.y
                    );
                    assert!(
                        clipped.clip_rect.max.y <= captured_frame.max.y - 1.5,
                        "text clip bottom {:?} should stay inside frame bottom {:?}",
                        clipped.clip_rect.max.y,
                        captured_frame.max.y
                    );
                    assert!(
                        clipped.clip_rect.min.x >= captured_frame.min.x + 1.5,
                        "text clip left {:?} should stay inside frame left {:?}",
                        clipped.clip_rect.min.x,
                        captured_frame.min.x
                    );
                    last_text_idx = Some(idx);
                }
                Shape::Rect(rs)
                    if rs.rect == captured_frame && rs.stroke.width > 0.0 && rs.fill == Color32::TRANSPARENT =>
                {
                    border_idx = Some(idx);
                }
                _ => {}
            }
        }

        let b_idx = border_idx.expect("outer rounded border must be drawn");
        let t_idx = last_text_idx.expect("scrolled line numbers and code text must be drawn");
        assert!(
            b_idx > t_idx,
            "outer border (idx={b_idx}) must be painted AFTER scrolled text/line numbers (idx={t_idx})"
        );
    }

    #[test]
    fn document_editor_marks_changed_on_smart_enter_and_auto_pair() {
        let ctx = egui::Context::default();
        let mut text = "{\n  \"name\": \"Alice\"\n}".to_string();
        let editor_id = Id::new("test_doc_smart_edit");

        let run_frame = |ctx: &egui::Context, raw: egui::RawInput, text: &mut String| -> bool {
            let mut changed = false;
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let out = render_highlighted_code_editor(
                        ui,
                        CodeEditorParams {
                            editor_id,
                            scroll_id: "test_doc_smart_edit_scroll".to_string(),
                            text,
                            height: 200.0,
                            hint: "",
                            lock_focus: true,
                            theme: ThemeMode::Dark,
                            bg_color: Color32::from_rgb(30, 30, 31),
                            min_gutter_width: 32.0,
                            handle_smart_editing: true,
                            force_scroll_to_caret: false,
                        },
                    );
                    changed = out.text_edit_output.response.changed();
                });
            });
            changed
        };

        run_frame(&ctx, egui::RawInput::default(), &mut text);
        let pos = byte_to_char(&text, text.find("\"Alice\"").unwrap() + 7);
        store_cursor(&ctx, editor_id, CCursorRange::one(CCursor::new(pos)));
        ctx.memory_mut(|m| m.request_focus(editor_id));
        run_frame(&ctx, egui::RawInput::default(), &mut text);

        let mut raw_enter = egui::RawInput::default();
        raw_enter.events.push(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        let changed = run_frame(&ctx, raw_enter, &mut text);
        assert!(changed, "smart Enter must mark editor response as changed");
        assert_eq!(text, "{\n  \"name\": \"Alice\"\n  \n}");
    }
}

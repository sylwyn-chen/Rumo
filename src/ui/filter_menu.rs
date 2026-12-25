use egui::{RichText, Ui};
use mongodb::bson::Bson;

use crate::config::ThemeMode;
use crate::i18n::Language;
use crate::mongo::filter_builder::{
    build_field_condition_menu, ConditionMenuEntry, FieldConditionContext, FilterEntry,
};
use crate::mongo::format_bson_type_tag;
use crate::mongo::model::truncate_chars;
use crate::ui::theme::{muted_text_color, style_context_menu, type_tag_color};

pub fn render_field_condition_submenu(
    ui: &mut Ui,
    ctx: &FieldConditionContext,
    theme: ThemeMode,
    lang: Language,
) -> Option<FilterEntry> {
    let entries = build_field_condition_menu(ctx);
    if entries.is_empty() {
        return None;
    }

    let mut chosen: Option<FilterEntry> = None;
    ui.menu_button(
        lang.t("添加查询条件", "Add Query Condition"),
        |ui| {
            style_context_menu(ui, theme);
            ui.set_min_width(226.0);

            let field_label = truncate_chars(&ctx.field_path, 28);
            let (type_label, type_color) = match &ctx.value {
                Some(Bson::Array(arr)) => (
                    match lang {
                        Language::Zh => format!("Array ({} 项)", arr.len()),
                        Language::En => format!("Array ({} items)", arr.len()),
                    },
                    type_tag_color("Array", theme),
                ),
                Some(Bson::Document(doc)) => (
                    match lang {
                        Language::Zh => format!("Object ({} 字段)", doc.len()),
                        Language::En => format!("Object ({} fields)", doc.len()),
                    },
                    type_tag_color("Object", theme),
                ),
                Some(v) => {
                    let tag = format_bson_type_tag(v);
                    (tag.to_string(), type_tag_color(tag, theme))
                }
                None => (
                    lang.t("缺失字段", "Missing").to_string(),
                    muted_text_color(theme),
                ),
            };

            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(field_label)
                        .small()
                        .monospace()
                        .color(muted_text_color(theme)),
                );
                ui.label(RichText::new("·").small().color(muted_text_color(theme)));
                ui.label(RichText::new(type_label).small().color(type_color));
            });
            ui.separator();

            render_entries(ui, &entries, theme, lang, &mut chosen);
        },
    );

    chosen
}

fn render_entries(
    ui: &mut Ui,
    entries: &[ConditionMenuEntry],
    theme: ThemeMode,
    lang: Language,
    chosen: &mut Option<FilterEntry>,
) {
    for entry in entries {
        match entry {
            ConditionMenuEntry::Separator => {
                ui.separator();
            }
            ConditionMenuEntry::Item(it) => {
                let preview = it.entry.format_pair();
                if ui
                    .button(it.label(lang))
                    .on_hover_text(preview)
                    .clicked()
                {
                    *chosen = Some(it.entry.clone());
                    ui.close_menu();
                }
            }
            ConditionMenuEntry::Submenu {
                label_zh,
                label_en,
                entries: sub_entries,
            } => {
                let lbl = lang.t(label_zh, label_en);
                ui.menu_button(lbl, |ui| {
                    style_context_menu(ui, theme);
                    ui.set_min_width(220.0);
                    render_entries(ui, sub_entries, theme, lang, chosen);
                });
            }
        }
    }
}

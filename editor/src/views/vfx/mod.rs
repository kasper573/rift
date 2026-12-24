//! The vfx views: a vfx row beside its preview, and a shader row beside its code and preview.

mod colour;
mod keys;
pub(crate) mod page;
mod params;
mod preview;
mod shader_code;

pub use page::fresh_layer;
pub use params::{ParamOwner, ParamSpec, param_fill, params_of, shader_params};
pub(crate) use params::{let_choose, remove_value, rename_value};
pub use preview::VfxViews;
pub(crate) use preview::{APART, PlayedOnKind};

use std::sync::Arc;
use ui::controls;
use ui::egui;
use ui::form;
use ui::input;
use ui::panel;
use ui::sheet;
use ui::theme;

use engine::core::content::{ContentFile, ErrorPlace, fields_file, opening_comment};
use engine::core::units::{Degrees, Seconds};
use engine::core::vfx::{
    LayerMotion, LayerPlace, LayerSpan, ParamFill, ShaderLayer, ShaderShape, StageKind, VfxBlend,
    VfxDef, VfxLayer, VfxShaderDef, names_read,
};
use ui::egui::{Color32, FontId, Ui, Vec2 as EVec2};

use self::preview::{CodeDraft, Previewed, preview};
use crate::app::Editor;
use crate::project::ContentEdit;
use crate::row_form;
use crate::widgets;

const HEADING_HEIGHT: f32 = 24.0;
const MIN_TITLE_WIDTH: f32 = 60.0;

/// The effect at `key` played by itself, on what it can play on.
pub(crate) fn show_played(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let specs = params_of(project, ParamOwner::Vfx, key);
    let shown = editor.loaded().and_then(|content| {
        let effect = content.by_path::<VfxDef>(key)?;
        Some((effect, effect.get(&content).clone()))
    });
    let Some((effect, def)) = shown else {
        ui.label(theme::muted("the preview plays once the effect loads"));
        return;
    };
    let shown = Previewed {
        key,
        effect,
        inside: def.on_actors_inside,
        def,
        made_up: false,
        specs: &specs,
    };
    preview(editor, ui, shown);
}

pub(crate) fn show_vfx(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    if !project.files.contains(&fields_file(key)) {
        ui.label(theme::muted(format!("{} is gone", fields_file(key))));
        return;
    }
    row_form::page_beside(editor, ui, VfxDef::TABLE, key);
    panel::scrolled(ui, |ui| {
        crate::shell::preview_heading(ui);
        crate::views::returned::cards_of_named(editor, ui, key);
        show_played(editor, ui, key);
    });
}

pub(crate) fn show_shader(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(read) = editor.read::<VfxShaderDef>(key) else {
        return;
    };
    let file = fields_file(key);
    let current = editor
        .project
        .as_ref()
        .and_then(|project| project.files.text(&file))
        .unwrap_or_default();
    panel::told_below(ui, editor, "shader code", |editor, ui| match &read {
        Ok(def) => code_pane(editor, ui, def, key, &file, &current),
        Err(errors) => {
            sheet::section(ui, &format!("code · {file}"));
            widgets::unreadable(ui, key, errors);
        }
    });
    row_form::page_beside(editor, ui, VfxShaderDef::TABLE, key);
    panel::scrolled(ui, |ui| {
        crate::shell::preview_heading(ui);
        show_shader_played(editor, ui, key);
        ui.add_space(6.0);
        crate::row_form::usages::places(editor, ui, key);
    });
}

/// The shader at `key` on a ball, where it draws an effect's layers: one that draws anything else is
/// built for the place it draws in, and shows there alone.
fn show_shader_played(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let loaded = editor.loaded().and_then(|content| {
        let shader = content.by_path::<VfxShaderDef>(key)?;
        let effect = content.table::<VfxDef>().ids().next()?;
        Some((shader, shader.get(&content).clone(), effect))
    });
    let Some((shader, def, effect)) = loaded else {
        ui.label(theme::muted("the preview plays once the shader loads"));
        return;
    };
    if def.stage.kind() != StageKind::Effect {
        ui.label(theme::muted(
            "Only an effect's shader plays here. What this one draws shows where it is used.",
        ));
        return;
    }
    let layer = VfxLayer::Shader(ShaderLayer {
        name: None,
        on: ShaderShape::Sphere {
            angle: Degrees(360.0),
            from: Degrees(-90.0),
            to: Degrees(90.0),
        },
        fit: None,
        shader,
        params: def
            .params
            .names()
            .map(|name| (name.to_owned(), ParamFill::Param(name.to_owned())))
            .collect(),
        blend: VfxBlend::Alpha,
        place: LayerPlace::default(),
        motion: LayerMotion::default(),
        faces_viewer: false,
        time: LayerSpan::default(),
    });
    let declared = def.params.iter();
    let specs: Vec<ParamSpec> = declared
        .map(|(name, param)| ParamSpec::of_shader(name, param))
        .collect();
    let shown = VfxDef {
        lasts: Seconds(1.0),
        params: specs
            .iter()
            .map(|spec| (spec.name.clone(), spec.default))
            .collect(),
        layers: vec![layer],
        socket: None,
        on_actors_inside: None,
    };
    let shown = Previewed {
        key,
        effect,
        def: shown,
        made_up: true,
        inside: None,
        specs: &specs,
    };
    preview(editor, ui, shown);
}

const READS: f32 = 230.0;

/// The names the engine gives a shader of `def`'s stage and its own params: the one pressed, to
/// put in the place of what is marked.
fn reads(ui: &mut Ui, def: &VfxShaderDef) -> Option<String> {
    let mut put = None;
    ui.label(form::section_heading("Reads"));
    egui::ScrollArea::vertical()
        .id_salt("reads")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let own = def.params.names().map(|name| format!("params.{name}"));
            for name in own.chain(names_read(def.stage)) {
                let line = egui::RichText::new(&name).monospace().size(11.5);
                if ui.selectable_label(false, line).clicked() {
                    put = Some(name);
                }
            }
        });
    put
}

/// The code of `text`, from the line after the comment that opens it.
fn code_under(text: &str) -> &str {
    let code = opening_comment(text).map_or(text, |(_, code)| code);
    code.strip_prefix('\n').unwrap_or(code)
}

/// Puts `name` into `code`, which the box `id` holds, in the place of what is marked there, and the
/// caret behind it.
fn put_in(ui: &Ui, id: egui::Id, code: &mut String, name: &str) {
    let state = egui::TextEdit::load_state(ui.ctx(), id);
    let marked = state.and_then(|state| state.cursor.char_range());
    let [from, to] = marked.map_or([usize::MAX; 2], |range| {
        range.sorted_cursors().map(|cursor| cursor.index.0)
    });
    let place = |letter: usize| {
        let found = code.char_indices().nth(letter);
        found.map_or(code.len(), |(at, _)| at)
    };
    let (start, end) = (place(from), place(to));
    let before = code[..start].chars().count();
    code.replace_range(start..end, name);
    input::caret_to(ui.ctx(), id, before + name.chars().count());
    ui.memory_mut(|memory| memory.request_focus(id));
}

/// The shader's code, edited in place: every change that compiles is a step in the editor's history,
/// merged with the last, so the preview follows the typing and undo takes it back. What doesn't
/// compile stays as it is typed, and the file as it was.
fn code_pane(
    editor: &mut Editor,
    ui: &mut Ui,
    def: &VfxShaderDef,
    key: &str,
    file: &str,
    current: &str,
) {
    let heading_slot = ui.available_rect_before_wrap();
    ui.add_space(HEADING_HEIGHT);
    let height = ui.available_height();
    let id = egui::Id::new(("shader-code", key));
    let unfolds = id.with("comment");
    let unfolded = ui.data(|data| data.get_temp(unfolds)).unwrap_or(false);
    let unfinished = &mut editor.views.vfx.unfinished;
    if unfinished
        .get(file)
        .is_some_and(|draft| *draft.over != *current)
    {
        unfinished.remove(file);
    }
    let draft = unfinished.get(file).map(|draft| draft.text.clone());
    let typed = draft.as_deref().unwrap_or(current);
    let (above, code) = match typed.len() - code_under(typed).len() {
        apart if !unfolded => typed.split_at(apart),
        _ => ("", typed),
    };
    let mut code = code.to_owned();
    let mut put = None;
    let (response, verdict) = ui
        .horizontal_top(|ui| {
            ui.allocate_ui(EVec2::new(READS, height), |ui| {
                ui.set_width(READS);
                ui.vertical(|ui| {
                    let turns = if unfolded {
                        "Fold what it says of itself"
                    } else {
                        "Show what it says of itself"
                    };
                    if controls::faded(ui, turns).clicked() {
                        ui.data_mut(|data| data.insert_temp(unfolds, !unfolded));
                    }
                    put = reads(ui, def);
                });
            });
            shader_code::show(ui, id, (above, &mut code), def, height)
        })
        .inner;
    if let Some(name) = &put {
        put_in(ui, response.id, &mut code, name);
    }
    if response.changed() || put.is_some() {
        let draft = CodeDraft {
            over: Arc::from(current),
            text: format!("{above}{code}"),
        };
        editor.views.vfx.unfinished.insert(file.to_owned(), draft);
        ui.ctx().request_repaint();
    } else if verdict.is_ok() && draft.is_some() {
        editor.views.vfx.unfinished.remove(file);
        if typed != current {
            let label = format!("Edit the code of {}", editor.name_of(key));
            let mut edit = ContentEdit::new(label).merging();
            edit.write_as_is(file.to_owned(), Arc::from(typed.as_bytes()));
            editor.apply(edit);
        }
    }
    let status = match &verdict {
        Ok(()) => theme::ok("compiles"),
        Err(error) => {
            let place = match error.place {
                ErrorPlace::Text { line, column } => format!("line {line}:{column} · "),
                _ => String::new(),
            };
            theme::warn(format!(
                "{place}{} · the last that compiled goes on drawing",
                error.message
            ))
        }
    };
    let heading = egui::Rect::from_min_size(
        heading_slot.min,
        EVec2::new(heading_slot.width(), HEADING_HEIGHT),
    );
    let title = ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(heading)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            let status = status.size(11.0);
            let status_width = ui.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(
                        status.text().to_owned(),
                        FontId::proportional(11.0),
                        Color32::WHITE,
                    )
                    .size()
                    .x
            });
            let title_room = ui.available_width() - status_width - ui.spacing().item_spacing.x;
            let title = ui.scope(|ui| {
                ui.set_max_width(title_room.max(MIN_TITLE_WIDTH));
                ui.add(
                    egui::Label::new(form::section_heading(&format!("code · {file} · ")))
                        .truncate(),
                )
            });
            ui.add(egui::Label::new(status).truncate());
            title.inner
        },
    );
    response.labelled_by(title.inner.id);
}

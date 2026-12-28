//! The parameters a vfx or shader row declares, and the one set of controls that fills them: the
//! preview's knobs, a shader layer's fills, and a step's values for a vfx.

use engine::core::content::{
    ContentFile, InOrder, SchemaMark, fields_file, locate, serial, table_of,
};
use engine::core::math::{Rgb, Rgba};
use engine::core::vfx::{
    ColorFill, ParamFill, ParamKind, ParamValue, ShaderLayer, ShaderParam, VfxColor, VfxDef,
    VfxLayer, VfxShaderDef,
};
use engine::field;
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::chip;
use ui::controls;
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::egui::{self, AsId, Ui};
use ui::face;
use ui::field::FieldRoom;
use ui::form;
use ui::glyph::{self, Mark};
use ui::input::{self, InputField, NumberField, SliderField};
use ui::list_row::{self, ListRow, RowAct};
use ui::menu;
use ui::theme;

use super::colour::{self, FieldOffers, LET_CHOOSE};
use super::page;
use crate::app::Editor;
use crate::forms::{self, FormAction, FormChange, FormCx};
use crate::names::title_of_file;
use crate::project::files::content_holding;
use crate::project::{ContentEdit, FileBytes, Project, scene_kept_in};
use crate::rows;
use crate::scene_graph::written_node;
use crate::schema;

const PARAM_INDENT: f32 = 22.0;
const BOUND_WIDTH: f32 = 64.0;
const SOURCE_WIDTH: f32 = 110.0;
/// The room the words take that say a value is the shader's own.
const DEFAULTED: f32 = 150.0;
const VALUE_AND_RESET: f32 = 110.0;
const MIN_SLIDER: f32 = 60.0;

/// A parameter as a row declares it: the kind of value that fills it, the value when nothing
/// does, and for a ranged number, the slider's bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamSpec {
    pub name: String,
    pub kind: ParamKind,
    pub default: ParamValue,
    pub range: Option<(f32, f32)>,
}

impl ParamSpec {
    pub fn of_shader(name: &str, param: &ShaderParam) -> ParamSpec {
        ParamSpec {
            name: name.to_owned(),
            kind: param.kind(),
            default: param.default,
            range: param.range(),
        }
    }

    pub fn of_vfx(name: &str, default: ParamValue) -> ParamSpec {
        ParamSpec {
            name: name.to_owned(),
            kind: default.kind(),
            default,
            range: None,
        }
    }
}

/// What declares parameters: a vfx, or a shader a vfx layers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ParamOwner {
    Vfx,
    Shader,
}

impl ParamOwner {
    pub fn of_table(table: &str) -> Option<ParamOwner> {
        match table {
            VfxDef::TABLE => Some(ParamOwner::Vfx),
            VfxShaderDef::TABLE => Some(ParamOwner::Shader),
            _ => None,
        }
    }
}

/// The parameters the `owner` row at `key` declares, when it reads.
pub fn params_of(project: &Project, owner: ParamOwner, key: &str) -> Vec<ParamSpec> {
    match owner {
        ParamOwner::Shader => project.read::<VfxShaderDef>(key).map_or_else(
            |_| Vec::new(),
            |shader| {
                let params = shader.params.iter();
                params
                    .map(|(name, param)| ParamSpec::of_shader(name, param))
                    .collect()
            },
        ),
        ParamOwner::Vfx => project.read::<VfxDef>(key).map_or_else(
            |_| Vec::new(),
            |vfx| {
                let params = vfx.params.iter();
                params
                    .map(|(name, param)| ParamSpec::of_vfx(name, *param))
                    .collect()
            },
        ),
    }
}

/// Has whoever plays the effect at `key` set what it holds at `pointer`.
pub(crate) fn let_choose(editor: &mut Editor, key: &str, pointer: &str) -> Result<(), String> {
    let def = {
        let project = editor.project.as_ref().ok_or("no folder is open")?;
        let mut def = project
            .read::<VfxDef>(key)
            .map_err(|_| "it doesn't read")?
            .as_ref()
            .clone();
        let reader = project.reader();
        let declared = |layer: &ShaderLayer, name: &str| {
            let shader = project
                .read::<VfxShaderDef>(reader.path_of(layer.shader)?)
                .ok()?;
            shader.params.get(name).map(|param| param.default)
        };
        page::let_choose(&mut def, pointer, declared).ok_or("nothing there can be chosen")?;
        def
    };
    let label = format!("Let whoever plays {} choose it", editor.name_of(key));
    editor.write_content_as(ContentEdit::new(label), key, &def);
    Ok(())
}

/// Renames the value `from` the effect or the shader at `key` lets others set to `to`: where it is
/// declared, where its own layers or its code take it, and wherever another file sets it.
pub(crate) fn rename_value(
    editor: &mut Editor,
    key: &str,
    from: &str,
    to: &str,
) -> Result<(), String> {
    let called = editor.name_of(key);
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let reader = project.reader();
    let unread = |_| format!("{} doesn't read", title_of_file(key));
    let mut edit = ContentEdit::new(format!("Rename {from} of {called} to {to}"));
    if table_of(key) == Some(VfxDef::TABLE) {
        let mut def = project
            .read::<VfxDef>(key)
            .map_err(unread)?
            .as_ref()
            .clone();
        renamed_in(&mut def, from, to);
        let json = reader.to_json(&def)?;
        edit.write_laid(project, key, &json);
    } else {
        let mut def = project
            .read::<VfxShaderDef>(key)
            .map_err(unread)?
            .as_ref()
            .clone();
        for (name, _) in &mut def.params.0 {
            if name == from {
                *name = to.to_owned();
            }
        }
        let json = reader.to_json(&def)?;
        edit.write_laid(project, key, &json);
        let file = fields_file(key);
        let written = edit.pending_bytes(&project.files, &file);
        if let Some(code) = written.and_then(|bytes| String::from_utf8(bytes.to_vec()).ok()) {
            edit.write(
                file,
                FileBytes::from(taken_as(&code, from, to).into_bytes()),
            );
        }
    }
    wherever_set(project, key, &mut edit, |fields| {
        let renamed = std::mem::take(fields).into_iter().map(|(name, value)| {
            if name == from {
                (to.to_owned(), value)
            } else {
                (name, value)
            }
        });
        *fields = renamed.collect();
    });
    editor.try_apply(edit)
}

/// Takes the value `name` off those the effect at `key` lets others set: what took it holds what it
/// is otherwise as its own, and no file sets it any more.
pub(crate) fn remove_value(editor: &mut Editor, key: &str, name: &str) -> Result<(), String> {
    let called = editor.name_of(key);
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let read = project.read::<VfxDef>(key);
    let mut def = read
        .map_err(|_| format!("{} doesn't read", title_of_file(key)))?
        .as_ref()
        .clone();
    let place = def.params.names().position(|held| held == name);
    let (_, value) = def
        .params
        .0
        .remove(place.ok_or("the effect has no such value")?);
    for layer in &mut def.layers {
        hold_as_own(layer, name, value);
    }
    let mut edit = ContentEdit::new(format!("Take {name} off what {called} lets others set"));
    let json = project.reader().to_json(&def)?;
    edit.write_laid(project, key, &json);
    wherever_set(project, key, &mut edit, |fields| {
        fields.remove(name);
    });
    editor.try_apply(edit)
}

/// `layer` with `value` as its own wherever it took it by `name`.
fn hold_as_own(layer: &mut VfxLayer, name: &str, value: ParamValue) {
    if let ParamValue::Color(colour) = value {
        let [r, g, b, _] = colour.into();
        for colour in layer.colors_mut() {
            if colour.named() == Some(name) {
                colour.color = ColorFill::Value(Rgb([r, g, b]));
            }
        }
    }
    if let ParamValue::Number(added) = value
        && let Some(place) = layer.place_mut()
        && place.roll_by.as_deref() == Some(name)
    {
        place.roll_by = None;
        place.roll.0 += added;
    }
    if let VfxLayer::Shader(shader) = layer {
        for fill in shader.params.values_mut() {
            if matches!(fill, ParamFill::Param(taken) if taken == name) {
                *fill = filling(value, None);
            }
        }
    }
}

/// Has `edit` change with `change` what each file sets of the thing at `key`.
fn wherever_set(
    project: &Project,
    key: &str,
    edit: &mut ContentEdit,
    change: impl Fn(&mut Map<String, Value>),
) {
    for usage in project.usages_now().of_content(key).iter() {
        let Some((holder, named_at)) = usage.pointer.rsplit_once('/') else {
            continue;
        };
        let file = usage.file.as_str();
        edit.update_at_places(project, file, [usage.pointer.as_str()], |json| {
            let (root, thing) = match scene_kept_in(file) {
                Some(_) => (&project.shapes.scene_module, written_node(holder)),
                None => {
                    let table = table_of(content_holding(file)?)?;
                    (project.shapes.shape_of(table), String::new())
                }
            };
            let held = json.pointer(&thing)?;
            let schema = schema::at_pointer(root, root, held, holder.strip_prefix(&thing)?)?;
            let fields = schema::properties(schema);
            let mut set = fields
                .into_iter()
                .filter(|(_, field)| SchemaMark::ParamsOf.text_on(field) == Some(named_at));
            let set = set.next().map(|(name, _)| name.clone())?;
            let set = json.pointer_mut(holder)?.as_object_mut()?.get_mut(&set)?;
            change(set.as_object_mut()?);
            Some(())
        });
    }
}

/// `def` with its value `from` called `to`, and taken by that name in its layers.
fn renamed_in(def: &mut VfxDef, from: &str, to: &str) {
    for (name, _) in &mut def.params.0 {
        if name == from {
            *name = to.to_owned();
        }
    }
    for layer in &mut def.layers {
        for colour in layer.colors_mut() {
            if colour.named() == Some(from) {
                colour.color = ColorFill::Param(to.to_owned());
            }
        }
        if let Some(by) = layer.place_mut().and_then(|place| place.roll_by.as_mut())
            && by == from
        {
            *by = to.to_owned();
        }
        if let VfxLayer::Shader(shader) = layer {
            for fill in shader.params.values_mut() {
                if matches!(fill, ParamFill::Param(name) if name == from) {
                    *fill = ParamFill::Param(to.to_owned());
                }
            }
        }
    }
}

/// `code` with every `params.` followed by `from` taking `to` instead.
fn taken_as(code: &str, from: &str, to: &str) -> String {
    const PARAMS: &str = "params.";
    let mut pieces = code.split(PARAMS);
    let mut out = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        out.push_str(PARAMS);
        let named = |c: char| c.is_alphanumeric() || c == '_';
        match piece
            .strip_prefix(from)
            .filter(|rest| !rest.starts_with(named))
        {
            Some(rest) => {
                out.push_str(to);
                out.push_str(rest);
            }
            None => out.push_str(piece),
        }
    }
    out
}

/// One knob for a parameter's value, by its kind: a checkbox, a slider within the range or a
/// number field without one, or a color button. Says whether it moved.
pub(crate) fn param_control(
    ui: &mut Ui,
    name: impl AsId,
    spec: &ParamSpec,
    value: &mut ParamValue,
) -> bool {
    match spec.kind {
        ParamKind::Bool => {
            let mut flag = matches!(value, ParamValue::Bool(true));
            if controls::tick(ui, &spec.name, &mut flag).changed() {
                *value = ParamValue::Bool(flag);
                return true;
            }
        }
        ParamKind::Number => {
            let mut amount = match value {
                ParamValue::Number(number) => *number,
                _ => 1.0,
            };
            let moved = match spec.range {
                Some((min, max)) => SliderField::new(name, &mut amount, min..=max).show(ui),
                None => NumberField::new(name, &mut amount)
                    .width(BOUND_WIDTH)
                    .show(ui),
            };
            if moved {
                *value = ParamValue::Number(tidy(f64::from(amount)) as f32);
                return true;
            }
        }
        ParamKind::Color => {
            let held = match value {
                ParamValue::Color(color) => *color,
                _ => Rgba::WHITE,
            };
            let mut channels = <[u8; 4]>::from(held);
            if ui::colour::clear(ui, name, &mut channels) {
                *value = ParamValue::Color(Rgba::from(channels));
                return true;
            }
        }
    }
    false
}

/// A shader layer's fill for one of its shader's parameters: a value of its own, or one of the
/// owning vfx row's parameters of the same kind to take it from. A parameter left at its
/// default writes nothing.
pub fn param_fill(
    ui: &mut Ui,
    cx: &mut FormCx,
    spec: &ParamSpec,
    fills: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let fill = fills
        .get(&spec.name)
        .and_then(|fill| serde_json::from_value::<ParamFill>(fill.clone()).ok());
    let bindable: Vec<String> = match (&cx.row_table, &cx.row_key) {
        (Some(table), Some(key)) if table == VfxDef::TABLE => {
            params_of(cx.project, ParamOwner::Vfx, key)
                .into_iter()
                .filter(|own| own.kind == spec.kind)
                .map(|own| own.name)
                .collect()
        }
        _ => Vec::new(),
    };
    let named = match (&cx.row_table, &cx.row_key) {
        (Some(table), Some(key)) if table == VfxDef::TABLE => cx
            .project
            .read::<VfxDef>(key)
            .map_or_else(|_| Vec::new(), |def| colour::named_colours(&def)),
        _ => Vec::new(),
    };
    let within = cx.row_key.is_some() && cx.row_table.as_deref() == Some(VfxDef::TABLE);
    let mut changed = FormChange::default();
    let mut set = |fills: &mut Map<String, Value>, next: Option<ParamFill>| {
        match next {
            Some(next) => fills.insert(
                spec.name.clone(),
                serial::json_of(&next).unwrap_or(Value::Null),
            ),
            None => fills.remove(&spec.name),
        };
        changed = FormChange::at(path);
    };
    let row = ui.horizontal(|ui| {
        forms::label_column(ui, cx.room).label(theme::muted(&spec.name).monospace().size(13.0));
        let sourced = if bindable.is_empty() {
            0.0
        } else {
            SOURCE_WIDTH
        };
        let wordy = cx.room == FieldRoom::Page;
        let beside = VALUE_AND_RESET + sourced + if wordy { DEFAULTED } else { 0.0 };
        ui.spacing_mut().slider_width = (ui.available_width() - beside).max(MIN_SLIDER);
        match &fill {
            Some(ParamFill::Color(held)) => {
                let mut held = held.clone();
                if colour::colour(ui, cx, &mut held, &named, path).is_some() {
                    set(fills, Some(ParamFill::Color(held)));
                }
            }
            Some(ParamFill::Param(param)) => {
                chip::plain(ui, format!("◇ {param}"));
            }
            other => {
                let mut value = match other {
                    Some(ParamFill::Flag(flag)) => ParamValue::Bool(*flag),
                    Some(ParamFill::Number(number)) => ParamValue::Number(*number),
                    _ => spec.default,
                };
                if other.is_none() {
                    ui.style_mut().visuals.override_text_color = Some(theme::MUTED);
                }
                if param_control(ui, path, spec, &mut value) {
                    set(fills, Some(filling(value, other.as_ref())));
                }
            }
        }
        let taken = matches!(fill, Some(ParamFill::Param(_)));
        if within && !taken && !matches!(fill, Some(ParamFill::Color(_))) && bindable.is_empty() {
            menu::button(ui, "…", |ui| {
                if menu::entry(ui, LET_CHOOSE).clicked() {
                    cx.actions.push(FormAction::LetChoose {
                        pointer: path.to_owned(),
                    });
                }
            });
        }
        if !bindable.is_empty() && !matches!(fill, Some(ParamFill::Color(_))) {
            let source = match &fill {
                Some(ParamFill::Param(param)) => format!("◇ {param}"),
                _ => "value".to_owned(),
            };
            controls::combo(ui.id().with(path).with("source"))
                .width(SOURCE_WIDTH)
                .selected_text(face::mono(source).size(12.5))
                .show_ui(ui, |ui| {
                    if ui.selectable_label(false, "value").clicked() {
                        set(fills, Some(filling(spec.default, None)));
                    }
                    for param in &bindable {
                        if ui.selectable_label(false, format!("◇ {param}")).clicked() {
                            set(fills, Some(ParamFill::Param(param.clone())));
                        }
                    }
                    if !taken && ui.selectable_label(false, LET_CHOOSE).clicked() {
                        cx.actions.push(FormAction::LetChoose {
                            pointer: path.to_owned(),
                        });
                    }
                });
        }
        if fill.is_none() && wordy {
            ui.label(face::small_faint("from the shader's default"));
        }
        if fill.is_some()
            && glyph::button(
                ui,
                Mark::Undo,
                12.0,
                theme::FAINT,
                "Back to the shader's default",
            )
            .clicked()
        {
            set(fills, None);
        }
    });
    let choice = match &fill {
        Some(ParamFill::Param(_)) => false,
        Some(ParamFill::Color(held)) => held.named().is_none(),
        _ => true,
    };
    let offers = FieldOffers {
        choice: within && choice,
        ..FieldOffers::default()
    };
    colour::field_menu(ui, cx, row.response.rect, path, offers);
    forms::error_line(ui, cx, path);
    changed
}

/// A layer's fill that is `value` itself, as bright as `before` was.
fn filling(value: ParamValue, before: Option<&ParamFill>) -> ParamFill {
    match value {
        ParamValue::Bool(flag) => ParamFill::Flag(flag),
        ParamValue::Number(number) => ParamFill::Number(number),
        ParamValue::Color(color) => {
            let [r, g, b, seen] = color.into();
            ParamFill::Color(VfxColor {
                brightness: match before {
                    Some(ParamFill::Color(before)) => before.brightness,
                    _ => 1.0,
                },
                alpha: f32::from(seen) / 255.0,
                ..VfxColor::plain(Rgb([r, g, b]))
            })
        }
    }
}

/// The parameters of the shader row `value`: each a name, a kind, a default, and for a number its
/// range.
pub fn shader_params(ui: &mut Ui, cx: &mut FormCx, value: &mut Value) -> FormChange {
    let path = field!(VfxShaderDef, params);
    forms::of_row(ui, cx, value, path, |ui, cx, shader: &mut VfxShaderDef| {
        params(ui, cx, &mut shader.params, path)
    })
}

fn params(
    ui: &mut Ui,
    cx: &mut FormCx,
    params: &mut InOrder<ShaderParam>,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    form::section_count(ui, "Params", params.len());
    let taken: Vec<String> = params.names().map(str::to_owned).collect();
    let mut remove = None;
    for (index, (name, param)) in params.0.iter_mut().enumerate() {
        let name = name.clone();
        let param_path = format!("{path}/{}", locate::escape(&name));
        let shown = ListRow {
            list: ui.id().with("params"),
            index,
            name: &name,
            ordered: false,
            copies: false,
            kept: None,
        }
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let mut typed = draft_of(ui, ui.id().with(&param_path)).unwrap_or(name.clone());
                let named = InputField::new(&mut typed).width(NAME_WIDTH).show(ui);
                if named.changed() {
                    set_draft(ui, ui.id().with(&param_path), &typed);
                }
                if input::committed(ui, &named) {
                    clear_draft(ui, ui.id().with(&param_path));
                    let typed = rows::name_from(&typed);
                    if !typed.is_empty() && !taken.contains(&typed) {
                        cx.actions.push(FormAction::RenameValue {
                            from: name.clone(),
                            to: typed,
                        });
                    }
                }
                let kind = param.kind();
                let mut picked = kind;
                controls::combo(("param-kind", index))
                    .width(KIND_WIDTH)
                    .selected_text(kind_name(kind))
                    .show_ui(ui, |ui| {
                        for &kind in ParamKind::VARIANTS {
                            ui.selectable_value(&mut picked, kind, kind_name(kind));
                        }
                    });
                if picked != kind {
                    *param = fresh_param(picked);
                    changed |= FormChange::at(&param_path);
                }
                let default_path = format!("{param_path}{}", field!(ShaderParam, default));
                match &mut param.default {
                    ParamValue::Color(color) => {
                        let mut channels = <[u8; 4]>::from(*color);
                        if ui::colour::clear(ui, default_path.as_str(), &mut channels) {
                            *color = Rgba::from(channels);
                            changed |= FormChange::at(&default_path);
                        }
                    }
                    ParamValue::Bool(flag) => {
                        if controls::tick(ui, "Default", flag).changed() {
                            changed |= FormChange::at(&default_path);
                        }
                    }
                    ParamValue::Number(_) => {}
                }
            });
            if param.kind() == ParamKind::Number {
                changed |= number_param_fields(ui, cx, param, &param_path);
            }
            forms::error_line(ui, cx, &param_path);
        });
        cx.drawn(ui, &param_path, shown.rect);
        if shown.act == Some(RowAct::Remove) {
            remove = Some(index);
        }
    }
    if let Some(index) = remove {
        params.0.remove(index);
        changed = FormChange::at(path);
    }
    forms::error_line(ui, cx, path);
    let add = list_row::adder(ui, true, "Param");
    egui::Popup::menu(&add).show(|ui| {
        for &kind in ParamKind::VARIANTS {
            if menu::entry(ui, kind_name(kind)).clicked() {
                let taken = taken.iter().cloned().collect();
                params
                    .0
                    .push((rows::free_name("param", &taken), fresh_param(kind)));
                changed = FormChange::at(path);
            }
        }
    });
    changed
}

const NAME_WIDTH: f32 = 130.0;
const KIND_WIDTH: f32 = 100.0;

/// A parameter of `kind` as one is first declared: a number from 0 to 1, a white colour, a yes or
/// no that is no.
fn fresh_param(kind: ParamKind) -> ShaderParam {
    let number = kind == ParamKind::Number;
    ShaderParam {
        default: fresh_value(kind),
        min: number.then_some(0.0),
        max: number.then_some(1.0),
    }
}

/// What a value of `kind` is as it is first named.
pub(super) fn fresh_value(kind: ParamKind) -> ParamValue {
    match kind {
        ParamKind::Number => ParamValue::Number(0.0),
        ParamKind::Bool => ParamValue::Bool(false),
        ParamKind::Color => ParamValue::Color(Rgba::WHITE),
    }
}

pub(super) fn kind_name(kind: ParamKind) -> &'static str {
    match kind {
        ParamKind::Number => "a number",
        ParamKind::Bool => "a yes or no",
        ParamKind::Color => "a colour",
    }
}

fn number_param_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    param: &mut ShaderParam,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    ui.horizontal(|ui| {
        ui.add_space(PARAM_INDENT);
        for (bound, held, at) in [
            ("min", &mut param.min, field!(ShaderParam, min)),
            ("max", &mut param.max, field!(ShaderParam, max)),
        ] {
            ui.label(theme::faint(bound).size(12.0));
            let mut amount = held.unwrap_or_default();
            if NumberField::new((path, bound), &mut amount)
                .width(BOUND_WIDTH)
                .show(ui)
            {
                *held = Some(tidy(f64::from(amount)) as f32);
                changed |= FormChange::at(&format!("{path}{at}"));
            }
        }
        ui.label(theme::faint("default").size(12.0));
        let range = param.range().filter(|(min, max)| min < max);
        let mut amount = match param.default {
            ParamValue::Number(number) => number,
            _ => 0.0,
        };
        let moved = match range {
            Some((min, max)) => {
                SliderField::new((path, "default"), &mut amount, min..=max).show(ui)
            }
            None => NumberField::new((path, "default"), &mut amount)
                .width(BOUND_WIDTH)
                .show(ui),
        };
        if moved {
            param.default = ParamValue::Number(tidy(f64::from(amount)) as f32);
            changed |= FormChange::at(&format!("{path}{}", field!(ShaderParam, default)));
        }
    });
    for at in [
        field!(ShaderParam, min),
        field!(ShaderParam, max),
        field!(ShaderParam, default),
    ] {
        forms::error_line(ui, cx, &format!("{path}{at}"));
    }
    changed
}

/// A slider's position as a number worth writing into a row: four decimals, no float noise.
fn tidy(number: f64) -> f64 {
    (number * 10_000.0).round() / 10_000.0
}

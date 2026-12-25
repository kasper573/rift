//! What an effect's page draws in place of the form of its type: how long it is, the colours its
//! layers share, the layers on a timeline with the open one's fields under it, and what whoever
//! plays it may set.

use std::collections::{BTreeSet, HashSet};

use engine::core::content::serial::TypeTag;
use engine::core::content::{ContentFile, default_file, name_of};
use engine::core::math::{Rgb, Rgba};
use engine::core::units::Seconds;
use engine::core::vfx::{
    ColorFill, LayerMotion, LayerPlace, LayerSpan, LightLayer, MAX_LAYERS, ModelLayer,
    NOT_OF_ITS_SHAPE, ParamFill, ParamKind, ParamValue, ParticleLayer, ParticleLook, PlayedSites,
    ShaderLayer, ShaderShape, SiteKind, SurfaceLayer, VfxDef, VfxLayer,
};
use engine::field;
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::draft::{clear_draft, draft_of, drafted, set_draft};
use ui::egui::{self, Ui};
use ui::field::{self as control, Choice};
use ui::glyph::{self, Mark};
use ui::input::{self, InputField};
use ui::timeline::{Timeline, TimelineAct, TimelineHolds, TimelineRow};
use ui::{chip, controls, face, list_row, menu, sheet, theme};

use super::colour::{self, FieldOffers, LET_CHOOSE, named_colours};
use super::keys::{self, CurveField, CurveHolds};
use super::params::{ParamSpec, fresh_value, kind_name, param_control};
use crate::forms::{self, AbsentPart, Added, FieldOf, FormAction, FormChange, FormCx};
use crate::keymap::EditorKey;
use crate::names::in_words;
use crate::project::ProjectFiles;
use crate::rows::{free_name, name_from};
use crate::schema::{self, Nearby, SchemaKind, SchemaVariant};
use crate::shown;
use crate::views::own_row::OwnRow;

/// How wide a colour is with how many layers it is in.
const SWATCH: f32 = 164.0;

/// How the page of one effect stands, which no file holds.
#[derive(Default)]
pub struct EffectView {
    /// The layer open under the timeline.
    pub open: Option<usize>,
    /// The layers the preview leaves out.
    pub hidden: BTreeSet<usize>,
    /// Where in the effect the preview is.
    pub playhead: Seconds,
    /// How long it has played for, over and over.
    pub elapsed: Seconds,
    /// Whether the preview is held at the playhead.
    pub held: bool,
    /// The values that change over time whose keys are shown.
    pub curves: HashSet<String>,
    renaming: bool,
    /// What was last pressed on the page, which the key that renames is for.
    chosen: Option<Chosen>,
    /// A run typed for a layer that ends after the effect does.
    past: Option<(usize, LayerSpan)>,
}

/// What of an effect is worked on.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Chosen {
    /// The layer that is open.
    Layer,
    /// What whoever plays the effect may set, by its name.
    Value(String),
}

impl EffectView {
    /// Holds the preview at `at`.
    pub fn seek(&mut self, at: Seconds) {
        self.playhead = at;
        self.held = true;
    }

    /// Plays a preview that is held, from where it is, and holds one that plays.
    pub(super) fn turn(&mut self) {
        self.elapsed = self.playhead;
        self.held = !self.held;
    }
}

/// The fields of an effect this draws, which the form of its type leaves out.
pub(crate) const EFFECT_FIELDS: [&str; 3] = [
    field!(VfxDef, lasts).split_at(1).1,
    field!(VfxDef, layers).split_at(1).1,
    field!(VfxDef, params).split_at(1).1,
];

pub(crate) fn effect_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    value: &mut Value,
    view: &mut EffectView,
) -> FormChange {
    let Ok(def) = cx.project.reader().row_from_json::<VfxDef>(value) else {
        return FormChange::default();
    };
    if ui.input(|input| input.pointer.primary_pressed()) && on_page(ui) {
        view.chosen = None;
    }
    let mut changed = length(ui, cx, value);
    changed |= colours(ui, cx, &def, value);
    changed |= layers(ui, cx, &def, value, view);
    changed |= settable(ui, cx, &def, value, view);
    let renames = view.chosen.is_some()
        && !ui.ctx().text_edit_focused()
        && ui.input_mut(|input| EditorKey::Rename.consume(input));
    match &view.chosen {
        Some(Chosen::Layer) if renames && view.open.is_some() => view.renaming = true,
        Some(Chosen::Value(name)) if renames => {
            let id = value_box(name);
            ui.memory_mut(|memory| memory.request_focus(id));
            input::select_all(ui.ctx(), id, name);
        }
        _ => {}
    }
    if changed.is_some()
        && let Ok(read) = cx.project.reader().row_from_json::<VfxDef>(value)
        && let Ok(written) = cx.project.reader().to_json(&read)
    {
        *value = written;
    }
    changed
}

/// Whether the pointer is on the page itself rather than on a menu or a window over it.
fn on_page(ui: &Ui) -> bool {
    let at = ui.input(|input| input.pointer.interact_pos());
    at.and_then(|at| ui.ctx().layer_id_at(at)) == Some(ui.layer_id())
}

fn pressed_within(ui: &Ui, rect: egui::Rect) -> bool {
    ui.input(|input| input.pointer.primary_pressed()) && ui.rect_contains_pointer(rect)
}

/// The box the name of a value of the effect is typed in.
fn value_box(name: &str) -> egui::Id {
    egui::Id::new(("name of a value", name))
}

/// Writes `def` into `value`, changed at `path`.
fn keep(cx: &FormCx, value: &mut Value, def: &VfxDef, path: &str) -> FormChange {
    match cx.project.reader().to_json(def) {
        Ok(json) => {
            *value = json;
            FormChange::at(path)
        }
        Err(_) => FormChange::default(),
    }
}

fn length(ui: &mut Ui, cx: &mut FormCx, value: &mut Value) -> FormChange {
    let path = field!(VfxDef, lasts);
    let Some(object) = value.as_object_mut() else {
        return FormChange::default();
    };
    own(ui, cx, object, ("Length", cx.root), path, path)
}

/// The field at `at` of the object `within` describes, on a row of its own under `label`.
fn own(
    ui: &mut Ui,
    cx: &mut FormCx,
    object: &mut Map<String, Value>,
    (label, within): (&str, &Value),
    at: &str,
    path: &str,
) -> FormChange {
    let name = at.trim_start_matches('/');
    let schema = schema::property(within, name);
    let blank = schema::blank_words(cx.root, schema).map(str::to_owned);
    let required = schema::required(within).contains(&name);
    let while_empty = blank.clone().or_else(|| {
        let usual = schema::usual(schema).and_then(|usual| forms::worded(cx, schema, usual));
        usual.or_else(|| (!required).then(|| "none".to_owned()))
    });
    OwnRow {
        label,
        about: forms::about(cx.root, schema),
        field: FieldOf {
            name,
            schema,
            required,
        },
        path,
        width: Some(if blank.is_some() { WORDED } else { NUMBER }),
        back: None,
    }
    .show(ui, cx, object, |ui, cx, held| {
        cx.says_while_empty(while_empty);
        forms::value(ui, cx, schema, held, path)
    })
}

const NUMBER: f32 = 104.0;
const WORDED: f32 = 190.0;

/// A swatch for each colour the layers draw in, which changes it in all of them.
fn colours(ui: &mut Ui, cx: &mut FormCx, def: &VfxDef, value: &mut Value) -> FormChange {
    let mut found: Vec<(Rgb, BTreeSet<usize>)> = Vec::new();
    for (index, layer) in def.layers.iter().enumerate() {
        for colour in layer.colors() {
            let ColorFill::Value(rgb) = colour.color else {
                continue;
            };
            match found.iter_mut().find(|(known, _)| *known == rgb) {
                Some((_, layers)) => {
                    layers.insert(index);
                }
                None => found.push((rgb, BTreeSet::from([index]))),
            }
        }
    }
    if found.is_empty() {
        return FormChange::default();
    }
    let mut painted = None;
    let mut choose = None;
    let top = ui.cursor().min;
    sheet::section(ui, "Colours");
    cx.heading("Colours", top);
    ui.horizontal_wrapped(|ui| {
        for (index, (rgb, layers)) in found.iter().enumerate() {
            if ui.available_size_before_wrap().x < SWATCH {
                ui.end_row();
            }
            ui.push_id(("swatch", index), |ui| {
                chip::holding(ui, theme::RAISED, theme::BORDER, |ui| {
                    let mut channels = rgb.0;
                    if ui::colour::solid(ui, "colour", &mut channels) {
                        painted = Some((*rgb, Rgb(channels)));
                    }
                    let layers = match layers.len() {
                        1 => "in 1 layer".to_owned(),
                        many => format!("in {many} layers"),
                    };
                    menu::button(ui, layers, |ui| {
                        if menu::entry(ui, LET_CHOOSE).clicked() {
                            choose = Some(*rgb);
                        }
                    });
                });
            });
        }
    });
    let mut def = def.clone();
    if let Some((was, now)) = painted {
        for colour in def.layers.iter_mut().flat_map(VfxLayer::colors_mut) {
            if colour.color == ColorFill::Value(was) {
                colour.color = ColorFill::Value(now);
            }
        }
        return keep(cx, value, &def, field!(VfxDef, layers));
    }
    if let Some(was) = choose {
        let name = add_value(&mut def, "colour", ParamValue::Color(opaque(was)));
        for colour in def.layers.iter_mut().flat_map(VfxLayer::colors_mut) {
            if colour.color == ColorFill::Value(was) {
                colour.color = ColorFill::Param(name.clone());
            }
        }
        return keep(cx, value, &def, field!(VfxDef, params));
    }
    FormChange::default()
}

fn opaque(Rgb([r, g, b]): Rgb) -> Rgba {
    Rgba::from([r, g, b, u8::MAX])
}

/// Gives `def` something whoever plays it may set, which is `value` otherwise: the name it gets.
fn add_value(def: &mut VfxDef, name: &str, value: ParamValue) -> String {
    let taken: HashSet<String> = def.params.names().map(str::to_owned).collect();
    let name = free_name(name, &taken);
    def.params.0.push((name.clone(), value));
    name
}

/// `def` with what `pointer` holds set by whoever plays it, and otherwise as it is: a colour, a
/// roll, or what a layer hands its shader.
pub(super) fn let_choose(
    def: &mut VfxDef,
    pointer: &str,
    declared: impl Fn(&ShaderLayer, &str) -> Option<ParamValue>,
) -> Option<()> {
    let within = pointer
        .strip_prefix(field!(VfxDef, layers))?
        .strip_prefix('/')?;
    let (index, at) = within.split_once('/')?;
    let index: usize = index.parse().ok()?;
    let mut layer = def.layers.get(index)?.clone();
    let place = layer.colors_at().iter().position(|(held, _)| held == at);
    if let Some(place) = place {
        let colour = layer.colors_mut().into_iter().nth(place)?;
        let ColorFill::Value(rgb) = colour.color else {
            return None;
        };
        let name = add_value(def, "colour", ParamValue::Color(opaque(rgb)));
        colour.color = ColorFill::Param(name);
    } else if at == field!(ShaderLayer, place.roll).trim_start_matches('/') {
        let place = layer.place_mut()?;
        let name = add_value(def, "roll", ParamValue::Number(place.roll.0));
        place.roll = Default::default();
        place.roll_by = Some(name);
    } else {
        let name = at.rsplit('/').next()?;
        let VfxLayer::Shader(shader) = &mut layer else {
            return None;
        };
        let held = match shader.params.get(name) {
            Some(ParamFill::Flag(flag)) => ParamValue::Bool(*flag),
            Some(ParamFill::Number(number)) => ParamValue::Number(*number),
            Some(ParamFill::Param(_)) => return None,
            _ => declared(shader, name)?,
        };
        let given = add_value(def, name, held);
        shader
            .params
            .insert(name.to_owned(), ParamFill::Param(given));
    }
    def.layers[index] = layer;
    Some(())
}

/// What a layer is called: its own name, or what it draws.
pub(super) fn called(cx: &FormCx, layer: &VfxLayer) -> String {
    if let Some(name) = layer.name() {
        return name.to_owned();
    }
    let reader = cx.project.reader();
    let named = |path: Option<&str>| path.map(|path| in_words(name_of(path)));
    match layer {
        VfxLayer::Shader(ShaderLayer { shader, .. }) => {
            named(reader.path_of(*shader)).unwrap_or_else(|| "Shader".to_owned())
        }
        VfxLayer::Model(ModelLayer { model, .. }) => {
            named(Some(model.as_str())).unwrap_or_default()
        }
        VfxLayer::Particles(ParticleLayer { look, .. }) => match look {
            ParticleLook::Glow => "Glows",
            ParticleLook::Twinkle => "Twinkles",
            ParticleLook::Streak { .. } => "Sparks",
            ParticleLook::Puff => "Puffs",
            ParticleLook::Shard => "Shards",
            ParticleLook::Model { .. } => "Models",
            ParticleLook::Rune => "Runes",
            ParticleLook::Flame => "Flames",
            ParticleLook::Smoke => "Smoke",
        }
        .to_owned(),
        VfxLayer::Surface(SurfaceLayer {
            tint, rim, glow, ..
        }) => {
            let has = [
                ("tint", tint.is_some()),
                ("rim", rim.is_some()),
                ("glow", glow.is_some()),
            ];
            let has: Vec<&str> = has.iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect();
            match has.as_slice() {
                [] => "Surface".to_owned(),
                has => in_words(&has.join(" and ")),
            }
        }
        VfxLayer::Light(_) => "Light".to_owned(),
        VfxLayer::Shake(_) => "Shake".to_owned(),
    }
}

/// What kind of layer it is, as its card says it.
fn kind_said(layer: &VfxLayer) -> &'static str {
    match layer {
        VfxLayer::Shader(layer) => match layer.on {
            ShaderShape::Ring { .. } => "Shader · drawn on a ring",
            ShaderShape::Tube { .. } => "Shader · drawn on a tube",
            ShaderShape::Sphere { .. } => "Shader · drawn on a sphere",
            ShaderShape::Bolt { .. } => "Shader · drawn on a bolt",
            ShaderShape::Jaw { .. } => "Shader · drawn on a jaw",
            ShaderShape::Burst { .. } => "Shader · drawn on a burst",
            ShaderShape::Body { .. } => "Shader · drawn on the body",
            ShaderShape::Ground { .. } => "Shader · drawn on the ground",
        },
        VfxLayer::Model(_) => "Model",
        VfxLayer::Particles(_) => "Particles",
        VfxLayer::Surface(_) => "On the surface of whatever it plays on",
        VfxLayer::Light(_) => "Light",
        VfxLayer::Shake(_) => "Shakes the camera",
    }
}

fn mark_of(layer: &VfxLayer) -> Mark {
    match layer {
        VfxLayer::Shader(_) => Mark::Paint,
        VfxLayer::Model(_) => Mark::Grid,
        VfxLayer::Particles(_) => Mark::Fine,
        VfxLayer::Surface(_) => Mark::Tag,
        VfxLayer::Light(_) => Mark::Dot,
        VfxLayer::Shake(_) => Mark::Move,
    }
}

fn layers(
    ui: &mut Ui,
    cx: &mut FormCx,
    def: &VfxDef,
    value: &mut Value,
    view: &mut EffectView,
) -> FormChange {
    let path = field!(VfxDef, layers);
    let top = ui.cursor().min;
    sheet::section(ui, "Layers");
    cx.heading("Layers", top);
    let mut changed = FormChange::default();
    if let Some(landed) = cx.landed_under(path)
        && let Some(index) = landed
            .split('/')
            .nth(1)
            .and_then(|index| index.parse().ok())
    {
        view.open = Some(index);
    }
    view.open = view.open.filter(|open| *open < def.layers.len());
    let names: Vec<String> = def.layers.iter().map(|layer| called(cx, layer)).collect();
    let bars: Vec<(f32, f32, String)> = def
        .layers
        .iter()
        .map(|layer| {
            let run = def.run(layer);
            let whole = layer.time() == LayerSpan::default();
            let said = if whole {
                "the whole effect".to_owned()
            } else {
                format!("{} s", hundredths(run.duration.0))
            };
            (run.delay.0, run.ends().0, said)
        })
        .collect();
    let rows: Vec<TimelineRow> = def
        .layers
        .iter()
        .enumerate()
        .map(|(index, layer)| TimelineRow {
            name: &names[index],
            mark: mark_of(layer),
            open: view.open == Some(index),
            seen: Some(!view.hidden.contains(&index)),
            holds: TimelineHolds::Bar {
                from: bars[index].0,
                to: bars[index].1,
                said: &bars[index].2,
            },
        })
        .collect();
    if !rows.is_empty() {
        let line = Timeline {
            id: ui.id().with("layers"),
            lasts: def.lasts.0,
            playhead: view.playhead.0,
            rows: &rows,
        }
        .show(ui);
        cx.drawn(ui, path, line.rect);
        for (index, row) in line.rows.iter().enumerate() {
            cx.drawn(ui, &format!("{path}/{index}"), row.name);
        }
        shown::timeline(
            ui.ctx(),
            path,
            (def.lasts.0, view.playhead.0),
            (&rows, &line),
            |index| format!("{path}/{index}"),
        );
        if line.focused || pressed_within(ui, line.rect) {
            view.chosen = Some(Chosen::Layer);
        }
        match line.act {
            Some(TimelineAct::Open(index)) => {
                view.open = Some(index);
                view.past = None;
            }
            Some(TimelineAct::Turn(index)) => {
                if !view.hidden.remove(&index) {
                    view.hidden.insert(index);
                }
            }
            Some(TimelineAct::Seek(at)) => view.seek(Seconds(at)),
            Some(TimelineAct::Bar { row, from, to }) => {
                let mut def = def.clone();
                let fills = to >= def.lasts.0 - END;
                let was = def.layers[row].time();
                *def.layers[row].time_mut() = LayerSpan {
                    delay: Seconds(hundredths(from)),
                    lasts: (!fills || was.lasts.is_some()).then(|| Seconds(hundredths(to - from))),
                };
                view.open = Some(row);
                let at = format!("{path}/{row}{}", field!(ShaderLayer, time));
                changed |= keep(cx, value, &def, &at);
            }
            _ => {}
        }
    }
    changed |= add_layer(ui, cx, def, value, view);
    if changed.is_some() {
        return changed;
    }
    if let Some(open) = view.open {
        changed |= layer_card(ui, cx, (def, open), &names[open], value, view);
    }
    changed
}

/// How near the end of the effect a layer ends that runs to its end.
const END: f32 = 0.005;

fn hundredths(seconds: f32) -> f32 {
    (seconds * 100.0).round() / 100.0
}

fn add_layer(
    ui: &mut Ui,
    cx: &mut FormCx,
    def: &VfxDef,
    value: &mut Value,
    view: &mut EffectView,
) -> FormChange {
    let path = field!(VfxDef, layers);
    let list = schema::property(cx.root, path.trim_start_matches('/'));
    let SchemaKind::Array(item) = schema::kind(cx.root, list) else {
        return FormChange::default();
    };
    let add = list_row::adder(ui, def.layers.len() < MAX_LAYERS, "Add layer");
    let mut picked = None;
    egui::Popup::menu(&add).width(ADDS).show(|ui| {
        for kind in schema::tagged_variants(cx.root, item) {
            let about = schema::description(kind.schema).unwrap_or_default();
            if ui::menu::line(ui, &schema::title(&kind.tag), about, None, false).clicked() {
                picked = Some(fresh_layer(cx.files, cx.root, &kind, cx.nearby()));
            }
        }
    });
    let Some(layer) = picked else {
        return FormChange::default();
    };
    let Some(object) = value.as_object_mut() else {
        return FormChange::default();
    };
    let held = object
        .entry(path.trim_start_matches('/'))
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(held) = held.as_array_mut() {
        held.push(layer);
        view.open = Some(held.len() - 1);
    }
    FormChange::at(&format!("{path}/{}", def.layers.len()))
}

/// A new layer of `kind`: as the default effect among `files` has one, and the rest as little as its
/// type can hold.
pub fn fresh_layer(
    files: &ProjectFiles,
    root: &Value,
    kind: &SchemaVariant,
    nearby: Nearby,
) -> Value {
    let mut fresh = schema::variant_template(root, kind, nearby);
    let default = files.json(&default_file(VfxDef::TABLE));
    let layers = default
        .as_deref()
        .and_then(|default| default.pointer(field!(VfxDef, layers))?.as_array());
    let alike = layers
        .into_iter()
        .flatten()
        .find(|layer| TypeTag::of_json(layer).is_some_and(|tag| *tag == *kind.tag));
    if let (Some(fresh), Some(alike)) = (fresh.as_object_mut(), alike.and_then(Value::as_object)) {
        fresh.extend(alike.clone());
    }
    fresh
}

const ADDS: f32 = 320.0;

/// Everything of the open layer: its head, its fields, when it runs, where it stands and how it
/// moves, what of it changes over time, and what it could have besides.
fn layer_card(
    ui: &mut Ui,
    cx: &mut FormCx,
    (def, open): (&VfxDef, usize),
    name: &str,
    value: &mut Value,
    view: &mut EffectView,
) -> FormChange {
    let layer = &def.layers[open];
    let path = format!("{}/{open}", field!(VfxDef, layers));
    let Some(within) = schema::at_pointer(cx.root, cx.root, value, &path) else {
        return FormChange::default();
    };
    let mut held = value.pointer(&path).cloned().unwrap_or_default();
    let mut changed = FormChange::default();
    let mut act = None;
    let card = egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(controls::RADIUS)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            changed |= head(ui, (layer, name), &mut held, &path, view, &mut act);
            changed |= layer_fields(ui, cx, (def, open), within, &mut held, &path, view);
        });
    cx.drawn(ui, &path, card.response.rect);
    if pressed_within(ui, card.response.rect) {
        view.chosen = Some(Chosen::Layer);
    }
    match act {
        Some(LayerAct::Copy) if def.layers.len() < MAX_LAYERS => {
            let mut def = def.clone();
            def.layers.insert(open + 1, layer.clone());
            view.open = Some(open + 1);
            view.hidden.clear();
            return keep(cx, value, &def, &path);
        }
        Some(LayerAct::Remove) => {
            let mut def = def.clone();
            def.layers.remove(open);
            view.open = None;
            view.hidden.clear();
            return keep(cx, value, &def, &path);
        }
        _ => {}
    }
    if changed.is_some()
        && let Some(place) = value.pointer_mut(&path)
    {
        *place = held;
    }
    if let Some((_, time)) = view.past.filter(|(layer, _)| *layer == open)
        && let Some(lasts) = longer(ui, def, time)
    {
        let mut def = def.clone();
        def.lasts = lasts;
        *def.layers[open].time_mut() = time;
        view.past = None;
        changed = keep(
            cx,
            value,
            &def,
            &format!("{path}{}", field!(ShaderLayer, time)),
        );
    }
    changed
}

enum LayerAct {
    Copy,
    Remove,
}

fn head(
    ui: &mut Ui,
    (layer, name): (&VfxLayer, &str),
    held: &mut Value,
    path: &str,
    view: &mut EffectView,
    act: &mut Option<LayerAct>,
) -> FormChange {
    let mut changed = FormChange::default();
    ui.horizontal(|ui| {
        glyph::show(ui, mark_of(layer), 16.0, theme::TEXT);
        if view.renaming {
            let id = ui.id().with("layer name");
            let was = layer.name().unwrap_or_default();
            let mut left = false;
            let typed = drafted(ui, id, was, |ui, draft| {
                let field = InputField::new(draft).hint(name).width(NAME);
                let response = field.show(ui);
                if !response.has_focus() && !response.lost_focus() {
                    response.request_focus();
                }
                left = response.lost_focus();
                response
            });
            if left {
                view.renaming = false;
            }
            if let (Some(typed), Some(fields)) = (typed, held.as_object_mut()) {
                let key = field!(ShaderLayer, name).trim_start_matches('/');
                match typed.trim() {
                    "" => fields.remove(key),
                    typed => fields.insert(key.to_owned(), Value::String(typed.to_owned())),
                };
                changed = FormChange::at(&format!("{path}/{key}"));
            }
        } else {
            let title = ui.add(egui::Label::new(face::bold(name)).sense(egui::Sense::click()));
            let said = format!("{} renames it", EditorKey::Rename.name());
            if title.on_hover_text(said).double_clicked() {
                view.renaming = true;
            }
        }
        ui.label(face::small_faint(kind_said(layer)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if controls::remove(ui, "Remove the layer").clicked() {
                *act = Some(LayerAct::Remove);
            }
            if glyph::button(ui, Mark::Duplicate, 14.0, theme::TEXT, "Copy the layer").clicked() {
                *act = Some(LayerAct::Copy);
            }
        });
    });
    changed
}

const NAME: f32 = 170.0;

fn layer_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    (def, open): (&VfxDef, usize),
    within: &Value,
    held: &mut Value,
    path: &str,
    view: &mut EffectView,
) -> FormChange {
    let layer = &def.layers[open];
    let named = named_colours(def);
    let mut changed = FormChange::default();
    let mut absent: Vec<(Option<&str>, AbsentPart)> = Vec::new();
    let (place, motion, time) = (
        field!(ShaderLayer, place).trim_start_matches('/'),
        field!(ShaderLayer, motion).trim_start_matches('/'),
        field!(ShaderLayer, time).trim_start_matches('/'),
    );
    let curves = curves_of(layer);
    let colour = field!(LightLayer, color).trim_start_matches('/');
    let mut apart = vec![
        field!(ShaderLayer, name).trim_start_matches('/'),
        place,
        motion,
        time,
    ];
    apart.extend(
        curves
            .iter()
            .filter(|(_, there, ..)| *there)
            .map(|(name, ..)| *name),
    );
    if matches!(layer, VfxLayer::Light(_)) {
        apart.push(colour);
    }
    let left = forms::fields(ui, cx, within, held, path, &apart, &mut changed);
    absent.extend(left.into_iter().map(|part| (None, part)));

    if let VfxLayer::Light(_) = layer
        && let Some(object) = held.as_object_mut()
    {
        let at = format!("{path}/{colour}");
        let schema = schema::property(within, colour);
        let row = OwnRow {
            label: "Colour",
            about: forms::about(cx.root, schema),
            field: FieldOf {
                name: colour,
                schema,
                required: true,
            },
            path: &at,
            width: None,
            back: None,
        };
        let shown = ui.scope(|ui| {
            row.show(ui, cx, object, |ui, cx, held| {
                forms::as_type(ui, cx, held, &at, |ui, cx, held| {
                    colour::colour(ui, cx, held, &named, &at)
                })
            })
        });
        changed |= shown.inner;
        let offers = FieldOffers {
            choice: matches!(layer, VfxLayer::Light(light) if light.color.named().is_none()),
            ..FieldOffers::default()
        };
        colour::field_menu(ui, cx, shown.response.rect, &at, offers);
    }
    let run = def.run(layer);
    for (name, there, label, holds, listed) in curves {
        if there && let Some(object) = held.as_object_mut() {
            let schema = schema::property(within, name);
            let curve = CurveField {
                label,
                about: forms::about(cx.root, schema),
                field: FieldOf {
                    name,
                    schema,
                    required: schema::required(within).contains(&name),
                },
                path: &format!("{path}/{name}"),
                run,
                listed,
                holds,
                named: &named,
            };
            changed |= keys::show(ui, cx, &curve, object, view);
        }
    }
    changed |= runs(ui, cx, (def, open), within, held, path, view);
    let placed = match layer {
        VfxLayer::Shader(layer) => !matches!(layer.on, ShaderShape::Body { .. }),
        VfxLayer::Surface(_) | VfxLayer::Shake(_) => false,
        _ => true,
    };
    if placed {
        let at = format!("{path}/{place}");
        let schema = schema::non_null(cx.root, schema::property(within, place));
        with_part(held, place, |object| {
            sheet::section(ui, "Place");
            let roll = field!(LayerPlace, roll).trim_start_matches('/');
            let by = field!(LayerPlace, roll_by).trim_start_matches('/');
            let there = layer
                .place()
                .is_some_and(|place| place.roll.0 != 0.0 || place.roll_by.is_some())
                || object.get(roll).is_some();
            let apart: &[&str] = if there { &[roll, by] } else { &[by] };
            let left = forms::fields(ui, cx, schema, object, &at, apart, &mut changed);
            absent.extend(left.into_iter().map(|part| (Some(place), part)));
            if there {
                changed |= rolled(ui, cx, def, schema, object, &at);
            }
        });
    }
    let moves = match layer {
        VfxLayer::Shader(layer) => !matches!(
            layer.on,
            ShaderShape::Body { .. } | ShaderShape::Ground { .. }
        ),
        VfxLayer::Model(_) => true,
        _ => false,
    };
    if moves {
        let at = format!("{path}/{motion}");
        let schema = schema::non_null(cx.root, schema::property(within, motion));
        with_part(held, motion, |object| {
            sheet::section(ui, "Motion");
            let curves = [
                (field!(LayerMotion, size), "Size", CurveHolds::Scale),
                (field!(LayerMotion, drift), "Drift", CurveHolds::Numbers),
                (field!(LayerMotion, swing), "Swing", CurveHolds::Numbers),
            ];
            let apart = curves.map(|(name, ..)| name.trim_start_matches('/'));
            let left = forms::fields(ui, cx, schema, object, &at, &apart, &mut changed);
            absent.extend(left.into_iter().map(|part| (Some(motion), part)));
            let Some(object) = object.as_object_mut() else {
                return;
            };
            for (name, label, holds) in curves {
                let name = name.trim_start_matches('/');
                let field = schema::property(schema, name);
                let curve = CurveField {
                    label,
                    about: forms::about(cx.root, field),
                    field: FieldOf {
                        name,
                        schema: field,
                        required: false,
                    },
                    path: &format!("{at}/{name}"),
                    run,
                    listed: false,
                    holds,
                    named: &named,
                };
                changed |= keys::show(ui, cx, &curve, object, view);
            }
        });
    }
    let offered = absent
        .into_iter()
        .filter_map(|(within, part)| fitted(cx, (def, open), held, within, part))
        .collect();
    changed |= add_part(ui, cx, offered, held, path);
    changed
}

/// `part` of the layer at `open` with the first of what it may begin as that the layer and all that
/// plays the effect take: barred where none is taken, and none where the layer's shape never has
/// such a part.
fn fitted<'a>(
    cx: &FormCx,
    (def, open): (&VfxDef, usize),
    held: &Value,
    within: Option<&'a str>,
    mut part: AbsentPart,
) -> Option<(Option<&'a str>, AbsentPart)> {
    let played = cx.row_key.as_deref().and_then(|key| {
        let effect = cx.content.as_ref()?.by_path::<VfxDef>(key)?;
        Some(PlayedSites::of(cx.content.as_ref()?, effect))
    });
    let played = played.unwrap_or_default();
    let known = def.wrong_with(open);
    let mut refused = None;
    let mut out_of_shape = false;
    for start in part.starts() {
        let mut layer = held.clone();
        let put = |fields: &mut Value| {
            if let Some(fields) = fields.as_object_mut() {
                fields.insert(part.name().to_owned(), start.clone());
            }
        };
        match within {
            Some(group) => with_part(&mut layer, group, put),
            None => put(&mut layer),
        }
        let Ok(layer) = cx.project.reader().from_json::<VfxLayer>(&layer) else {
            continue;
        };
        let mut tried = def.clone();
        tried.layers[open] = layer;
        let wrong = tried
            .wrong_with(open)
            .into_iter()
            .find(|wrong| !known.contains(wrong));
        if let Some(wrong) = wrong {
            out_of_shape |= wrong.problem.rule == NOT_OF_ITS_SHAPE;
            refused = Some(format!("It takes {}", wrong.problem.expected));
            continue;
        }
        match off_site(&tried, played) {
            None => {
                part.begin_as(start);
                return Some((within, part));
            }
            Some(why) => refused = Some(why),
        }
    }
    if out_of_shape {
        return None;
    }
    if let Some(why) = refused {
        part.bar(why);
    }
    Some((within, part))
}

/// Why the layers of `def` can't play on all of `played`, the kinds of site it is played on, or on
/// any one site while nothing plays it.
fn off_site(def: &VfxDef, played: &[SiteKind]) -> Option<String> {
    let carries = |site: &SiteKind| def.layers.iter().all(|layer| layer.plays_on(*site));
    if played.is_empty() {
        let none = !SiteKind::VARIANTS.iter().any(carries);
        return none.then(|| "No one place takes this and what its layers have already".to_owned());
    }
    let off = played.iter().find(|site| !carries(site))?;
    Some(format!(
        "The effect plays on {}, which takes no such thing",
        off.label()
    ))
}

/// Edits the part `name` of `held` with `edit`, which a thing without it is taken to have empty.
fn with_part(held: &mut Value, name: &str, edit: impl FnOnce(&mut Value)) {
    let Some(object) = held.as_object_mut() else {
        return;
    };
    let mut part = object
        .get(name)
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    edit(&mut part);
    let empty = part.as_object().is_some_and(Map::is_empty);
    if !empty || object.contains_key(name) {
        object.insert(name.to_owned(), part);
    }
}

/// The adder of the layer at `path`, for the parts it lacks: `absent`, each with the part of the
/// layer it goes into, where that isn't the layer itself.
fn add_part(
    ui: &mut Ui,
    cx: &mut FormCx,
    absent: Vec<(Option<&str>, AbsentPart)>,
    held: &mut Value,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    if absent.is_empty() {
        return changed;
    }
    ui.add_space(4.0);
    let button = controls::marked(ui, Mark::Plus, "Add");
    let (within, offered): (Vec<Option<&str>>, Vec<AbsentPart>) = absent.into_iter().unzip();
    let around: BTreeSet<String> = within
        .iter()
        .map(|part| part.map_or_else(|| path.to_owned(), |part| format!("{path}/{part}")))
        .collect();
    for around in &around {
        forms::add_refused(ui, cx, &button, around);
    }
    let mut picked = None;
    egui::Popup::from_toggle_button_response(&button)
        .id(ui.id().with("add to the layer"))
        .width(forms::ADDS_WIDTH)
        .show(|ui| picked = forms::adds(ui, &offered, &[]));
    let picked = picked.and_then(Added::part);
    for (index, (within, part)) in within.iter().zip(&offered).enumerate() {
        let picked = (picked == Some(index)).then_some(0);
        let part = std::slice::from_ref(part);
        match within {
            None => changed |= forms::add_part(ui, cx, &button, part, picked, held),
            Some(name) => with_part(held, name, |object| {
                changed |= forms::add_part(ui, cx, &button, part, picked, object);
            }),
        }
    }
    changed
}

type LayerCurve = (&'static str, bool, &'static str, CurveHolds, bool);

/// The values of `layer` that change over its run: each by its field, whether it has it, what it is
/// called, what it holds and whether it is a bare list of keys.
fn curves_of(layer: &VfxLayer) -> Vec<LayerCurve> {
    let bare = |field: &'static str| field.trim_start_matches('/');
    let colours = CurveHolds::Colours;
    match layer {
        VfxLayer::Light(_) => vec![(
            bare(field!(LightLayer, intensity)),
            true,
            "Brightness",
            CurveHolds::Numbers,
            false,
        )],
        VfxLayer::Particles(_) => vec![
            (
                bare(field!(ParticleLayer, size)),
                true,
                "Size",
                CurveHolds::Numbers,
                true,
            ),
            (
                bare(field!(ParticleLayer, color)),
                true,
                "Colour",
                colours,
                true,
            ),
        ],
        VfxLayer::Surface(layer) => vec![
            (
                bare(field!(SurfaceLayer, tint)),
                layer.tint.is_some(),
                "Tint",
                colours,
                false,
            ),
            (
                bare(field!(SurfaceLayer, rim)),
                layer.rim.is_some(),
                "Rim",
                colours,
                false,
            ),
            (
                bare(field!(SurfaceLayer, glow)),
                layer.glow.is_some(),
                "Glow",
                colours,
                false,
            ),
        ],
        _ => Vec::new(),
    }
}

/// When the layer starts and how long it lasts. A run that ends after the effect does is kept from
/// the file until the effect is made longer.
fn runs(
    ui: &mut Ui,
    cx: &mut FormCx,
    (def, open): (&VfxDef, usize),
    within: &Value,
    held: &mut Value,
    path: &str,
    view: &mut EffectView,
) -> FormChange {
    let time = field!(ShaderLayer, time).trim_start_matches('/');
    let at = format!("{path}/{time}");
    let schema = schema::non_null(cx.root, schema::property(within, time));
    let mut changed = FormChange::default();
    let mut typed = held.clone();
    with_part(&mut typed, time, |object| {
        let Some(object) = object.as_object_mut() else {
            return;
        };
        for (label, field) in [
            ("Starts", field!(LayerSpan, delay)),
            ("Lasts", field!(LayerSpan, lasts)),
        ] {
            let path = format!("{at}{field}");
            changed |= own(ui, cx, object, (label, schema), field, &path);
        }
    });
    if !changed.is_some() {
        return changed;
    }
    let read = typed.get(time).map_or(Ok(LayerSpan::default()), |json| {
        cx.project.reader().from_json::<LayerSpan>(json)
    });
    match read {
        Ok(span) if ends(def, span) > def.lasts.0 + END => {
            view.past = Some((open, span));
            FormChange::default()
        }
        _ => {
            view.past = None;
            *held = typed;
            changed
        }
    }
}

fn ends(def: &VfxDef, span: LayerSpan) -> f32 {
    match span.lasts {
        Some(lasts) => span.delay.0 + lasts.0,
        None if span.delay.0 >= def.lasts.0 => span.delay.0 + def.lasts.0,
        None => def.lasts.0,
    }
}

/// Says that `time` ends after the effect does, and offers to make it longer: how long it is then.
fn longer(ui: &mut Ui, def: &VfxDef, time: LayerSpan) -> Option<Seconds> {
    let end = hundredths(ends(def, time));
    control::refusal(
        ui,
        &format!(
            "It would end at {end} s, and the effect at {} s",
            def.lasts.0
        ),
    );
    controls::button(ui, "Make the effect longer")
        .clicked()
        .then_some(Seconds(end))
}

/// How far the layer is tipped, and which of the effect's numbers is added to that.
fn rolled(
    ui: &mut Ui,
    cx: &mut FormCx,
    def: &VfxDef,
    within: &Value,
    held: &mut Value,
    path: &str,
) -> FormChange {
    let Some(object) = held.as_object_mut() else {
        return FormChange::default();
    };
    let at = format!("{path}{}", field!(LayerPlace, roll));
    let row = ui.scope(|ui| {
        let field = field!(LayerPlace, roll);
        own(ui, cx, object, ("Roll", within), field, &at)
    });
    let mut changed = row.inner;
    let by = field!(LayerPlace, roll_by).trim_start_matches('/');
    let adds = object.get(by).and_then(Value::as_str).map(str::to_owned);
    let numbers: Vec<&str> = def
        .params
        .iter()
        .filter(|(_, value)| value.kind() == ParamKind::Number)
        .map(|(name, _)| name)
        .collect();
    let by_at = format!("{path}/{by}");
    let offers = FieldOffers {
        choice: adds.is_none(),
        ..FieldOffers::default()
    };
    colour::field_menu(ui, cx, row.response.rect, &at, offers);
    ui.horizontal(|ui| {
        ui.add_space(INDENT);
        ui.label(face::small("plus"));
        if let Some(name) = &adds {
            let (_, off) = chip::closable(ui, name);
            ui.label(face::small_faint("set by whoever plays it"));
            if off {
                object.remove(by);
                changed = FormChange::at(&by_at);
            }
            return;
        }
        let mut picked = None;
        if !numbers.is_empty() {
            let choices: Vec<Choice> = numbers
                .iter()
                .map(|title| Choice { title, about: None })
                .collect();
            let shown = theme::muted("nothing");
            picked = control::dropdown(ui, "added to the roll", shown, WORDED, &choices, None).1;
        }
        if controls::faded(ui, LET_CHOOSE).clicked() {
            cx.actions.push(FormAction::LetChoose {
                pointer: at.clone(),
            });
        }
        if let Some(picked) = picked {
            object.insert(by.to_owned(), Value::String(numbers[picked].to_owned()));
            changed = FormChange::at(&by_at);
        }
    });
    changed
}

const INDENT: f32 = 170.0;

/// What whoever plays the effect may set: each by its name, with the value it has otherwise and
/// what takes it.
fn settable(
    ui: &mut Ui,
    cx: &mut FormCx,
    def: &VfxDef,
    value: &mut Value,
    view: &mut EffectView,
) -> FormChange {
    let path = field!(VfxDef, params);
    let top = ui.cursor().min;
    ui.add_space(6.0);
    sheet::section(ui, "Set by whoever plays it");
    cx.heading("Set by whoever plays it", top);
    let mut changed = FormChange::default();
    let mut edited = def.clone();
    let taken: HashSet<String> = def.params.names().map(str::to_owned).collect();
    for (index, (name, held)) in edited.params.0.iter_mut().enumerate() {
        let at = format!("{path}/{}", engine::core::content::locate::escape(name));
        let users = takers(cx, def, name);
        let row = ui.horizontal(|ui| {
            let typed = drafted(ui, ui.id().with(("value", index)), name, |ui, draft| {
                let field = InputField::new(draft).id(value_box(name));
                field.width(NAME).show(ui)
            });
            if let Some(typed) = typed.map(|typed| name_from(&typed))
                && !typed.is_empty()
                && !taken.contains(&typed)
            {
                cx.actions.push(FormAction::RenameValue {
                    from: name.clone(),
                    to: typed,
                });
            }
            let spec = ParamSpec::of_vfx(name, *held);
            if param_control(ui, &at, &spec, held) {
                changed = FormChange::at(&at);
            }
            let said = match users.as_slice() {
                [] => "nothing takes it yet".to_owned(),
                users => users.join(", "),
            };
            ui.add(egui::Label::new(face::small_faint(&said)).truncate())
                .on_hover_text(said);
            if controls::remove(ui, "Take the value off").clicked() {
                cx.actions.push(FormAction::RemoveValue(name.clone()));
            }
        });
        cx.drawn(ui, &at, row.response.rect);
        if pressed_within(ui, row.response.rect) {
            view.chosen = Some(Chosen::Value(name.clone()));
        }
    }
    let add = list_row::adder(ui, true, "Value");
    let added = egui::Popup::menu(&add)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(asked_value);
    if let Some((name, kind)) = added.and_then(|asked| asked.inner) {
        let name = add_value(&mut edited, &name, fresh_value(kind));
        view.chosen = Some(Chosen::Value(name));
        changed = FormChange::at(path);
    }
    if changed.is_some() {
        return keep(cx, value, &edited, changed.0.as_deref().unwrap_or(path));
    }
    changed
}

/// Asks what a new value is called and what it is: `Enter` makes it the first of the kinds.
fn asked_value(ui: &mut Ui) -> Option<(String, ParamKind)> {
    let id = ui.id().with("new value");
    if menu::opened_afresh(ui, id) {
        clear_draft(ui, id);
    }
    let mut typed = draft_of(ui, id).unwrap_or_default();
    let field = InputField::new(&mut typed).hint("What it is called");
    let named = menu::typed_in(ui, |ui| field.width(NAME).show(ui));
    if named.changed() {
        set_draft(ui, id, &typed);
    }
    input::default_focus(ui, &named);
    let name = name_from(&typed);
    let confirmed = !name.is_empty() && ui.input(|input| EditorKey::Confirm.pressed(input));
    let mut picked = confirmed.then_some(ParamKind::VARIANTS[0]);
    for &kind in ParamKind::VARIANTS {
        if menu::entry_if(ui, !name.is_empty(), kind_name(kind)).clicked() {
            picked = Some(kind);
        }
    }
    let picked = picked?;
    ui.close();
    Some((name, picked))
}

/// What takes the value `name` of the effect: *added to Roll of Arc*, *colour of Sparks*.
fn takers(cx: &FormCx, def: &VfxDef, name: &str) -> Vec<String> {
    let mut found = Vec::new();
    for layer in &def.layers {
        let layer_name = called(cx, layer);
        if layer
            .colors()
            .iter()
            .any(|colour| colour.named() == Some(name))
        {
            found.push(format!("colour of {layer_name}"));
        }
        if layer
            .place()
            .is_some_and(|place| place.roll_by.as_deref() == Some(name))
        {
            found.push(format!("added to Roll of {layer_name}"));
        }
        let fills = layer.shader().into_iter().flat_map(|(_, params)| params);
        found.extend(
            fills
                .filter(|(_, fill)| matches!(fill, ParamFill::Param(taken) if taken == name))
                .map(|(param, _)| format!("{} of {layer_name}", in_words(param))),
        );
    }
    found
}

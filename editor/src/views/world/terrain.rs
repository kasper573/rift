//! A terrain's page: its ground from the start, and what stands and lies on it, a card a layer.

use engine::core::ground::Clumps;
use engine::core::math::Rng;
use engine::systems::area::prop::{PropId, SizeRange};
use engine::systems::area::terrain::{
    Among, GrownKind, GrowthLayer, KeepsTo, Litter, TerrainDef, Tint,
};
use engine::{field, field_name, field_names};
use serde_json::{Map, Value};
use ui::egui::{self, Id, Ui};
use ui::field::{self, Choice, FieldRow, FieldState};
use ui::fold::FoldCard;
use ui::glyph::{self, Mark};
use ui::{controls, face, theme, words};

use super::field_of;
use super::words::{BLADE, name_of};
use crate::forms::{self, FormChange, FormCx, PageTerms};
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownList, ShownListRow};
use crate::views::own_row::OwnRow;

pub(super) fn terms() -> PageTerms {
    PageTerms {
        first: field_names!(TerrainDef, color, footstep, blocks),
        tucked: field_names!(
            TerrainDef, picture, mottle, silt, sounds, clumps, stands, litter
        ),
        begin_empty: field_names!(TerrainDef, silt, stands, litter),
        drawn: vec![
            (field_name!(TerrainDef, blocks), walked),
            (field_name!(TerrainDef, wet), wet),
            (field_name!(TerrainDef, clumps), clumps),
            (field_name!(TerrainDef, stands), stands),
            (field_name!(TerrainDef, litter), litter),
        ],
        ..PageTerms::default()
    }
}

/// How thick a stand's first prop is sown, and litter's first prop and first blades lie, when a
/// layer is added: its designer sets what the ground should carry from there.
const STAND_STARTS: f32 = 0.02;
const STREWN_STARTS: f32 = 1.0;
const BLADES_START: f32 = 48.0;

const WALKED: &str = "Can be walked on";

/// How the ground looks wet: a row that stands for it while nothing says, where a press gives
/// it a look of its own, on a card from then on.
fn wet(ui: &mut Ui, cx: &mut FormCx, object: &mut Map<String, Value>) -> FormChange {
    let root = cx.root;
    let at = field!(TerrainDef, wet);
    let field = field_of(root, name_of(at));
    if object.get(field.name).is_some_and(|held| !held.is_null()) {
        return forms::own_card(ui, cx, (field, false), object, at, |ui, cx, held| {
            let shape = schema::non_null(root, field.schema);
            forms::object_without(ui, cx, shape, held, at, &[])
        });
    }
    let row = OwnRow {
        label: &field.label(),
        about: forms::about(root, field.schema),
        field,
        path: at,
        width: None,
        back: None,
    };
    row.show(ui, cx, object, |ui, cx, held| {
        if !field::blank(ui, "Looks the same when wet", "Give it a look when wet").clicked() {
            return FormChange::default();
        }
        *held = schema::template(root, field.schema, cx.nearby());
        FormChange::at(at)
    })
}

/// Whether anyone walks on the ground, which its file says the other way round.
fn walked(ui: &mut Ui, cx: &mut FormCx, object: &mut Map<String, Value>) -> FormChange {
    let root = cx.root;
    let at = field!(TerrainDef, blocks);
    let blocks = name_of(at);
    let field = field_of(root, blocks);
    let stands = forms::standing(cx, field, object.get(blocks), at);
    let walked = !object.get(blocks).and_then(Value::as_bool).unwrap_or(false);
    let refused = forms::refused_at(cx, &stands, at);
    let mut pressed = None;
    let shown = FieldRow {
        label: WALKED,
        about: Some("Whether anyone can walk on it."),
        state: stands.state(),
        refused: refused.as_deref(),
        width: Some(ANSWERS),
        room: cx.room,
    }
    .show(ui, |ui| {
        let answers = ["No", "Yes"].map(|title| Choice { title, about: None });
        pressed = field::sides(ui, WALKED, &answers, Some(usize::from(walked))).1;
    });
    let mut changed = FormChange::default();
    if let Some(pressed) = pressed.filter(|pressed| *pressed != usize::from(walked)) {
        object.insert(blocks.to_owned(), Value::Bool(pressed == 0));
        changed = FormChange::at(at);
    }
    let said = if walked { "yes" } else { "no" };
    let told = (WALKED, &stands, at);
    forms::report(ui, cx, told, Some(said.to_owned()), &shown);
    changed |= forms::settled(cx, blocks, object, at, shown.beside.act);
    changed
}

const ANSWERS: f32 = 96.0;

/// Where what grows on the ground gathers and where it leaves glades.
fn clumps(ui: &mut Ui, cx: &mut FormCx, object: &mut Map<String, Value>) -> FormChange {
    let root = cx.root;
    let at = field!(TerrainDef, clumps);
    let field = field_of(root, name_of(at));
    forms::own_card(ui, cx, (field, false), object, at, |ui, cx, held| {
        let shape = schema::non_null(root, field.schema);
        let mut changed = forms::object_without(ui, cx, shape, held, at, &[]);
        changed |= another_way(ui, cx, held, at, |clumps: &mut Clumps, seed| {
            clumps.seed = seed;
        });
        changed
    })
}

/// What stands on the ground, a card a stand.
fn stands(ui: &mut Ui, cx: &mut FormCx, object: &mut Map<String, Value>) -> FormChange {
    let root = cx.root;
    let lie_with = lying(cx, object);
    let at = field!(TerrainDef, stands);
    let field = field_of(root, name_of(at));
    forms::own_card(ui, cx, (field, true), object, at, |ui, cx, held| {
        let list = LayerList {
            kind: LayerKind::Stand,
            shape: layer_shape(root, field.schema),
            at,
            lie_with: &lie_with,
        };
        list.show(ui, cx, held, &mut None)
    })
}

/// What lies or grows on the ground near the viewer, and the layer of it that was moved to the
/// stands.
fn litter(ui: &mut Ui, cx: &mut FormCx, object: &mut Map<String, Value>) -> FormChange {
    let root = cx.root;
    let lie_with = lying(cx, object);
    let mut to_stands = None;
    let changed = litter_card(ui, cx, root, object, &lie_with, &mut to_stands);
    if let Some(layer) = to_stands {
        let stands = name_of(field!(TerrainDef, stands));
        let moved = object.entry(stands).or_insert(Value::Array(Vec::new()));
        if let Some(moved) = moved.as_array_mut() {
            moved.push(layer);
        }
    }
    changed
}

/// What lies or grows on the ground near the viewer: how it is drawn, and its layers.
fn litter_card(
    ui: &mut Ui,
    cx: &mut FormCx,
    root: &Value,
    object: &mut Map<String, Value>,
    lie_with: &[LyingClumps],
    to_stands: &mut Option<Value>,
) -> FormChange {
    let at = field!(TerrainDef, litter);
    let litter = name_of(at);
    let layers = name_of(field!(Litter, layers));
    let field = (field_of(root, litter), false);
    forms::own_card(ui, cx, field, object, at, |ui, cx, held| {
        let shape = schema::non_null(root, field_of(root, litter).schema);
        if !held.is_object() {
            *held = Value::Object(Map::new());
        }
        let mut changed = FormChange::default();
        let mut held_layers = held.get(layers).cloned().unwrap_or(Value::Null);
        let list = LayerList {
            kind: LayerKind::Litter,
            shape: layer_shape(root, field_of(shape, layers).schema),
            at: &format!("{at}/{layers}"),
            lie_with,
        };
        let layered = list.show(ui, cx, &mut held_layers, to_stands);
        if layered.is_some()
            && let Some(fields) = held.as_object_mut()
        {
            fields.insert(layers.to_owned(), held_layers);
            changed |= layered;
        }
        changed |= forms::object_without(ui, cx, shape, held, at, &[layers]);
        changed |= another_way(ui, cx, held, at, |litter: &mut Litter, seed| {
            litter.seed = seed;
        });
        changed
    })
}

/// *Lay it another way*: has what `value` holds laid out from another seed, which nothing shows.
fn another_way<Laid: serde::Serialize + serde::de::DeserializeOwned>(
    ui: &mut Ui,
    cx: &mut FormCx,
    value: &mut Value,
    at: &str,
    reseed: impl FnOnce(&mut Laid, u64),
) -> FormChange {
    let reader = cx.project.reader();
    let Ok(mut laid) = reader.from_json::<Laid>(value) else {
        return FormChange::default();
    };
    let pressed = controls::marked(ui, Mark::Reload, "Lay it another way")
        .on_hover_text("Scatters it afresh. Nothing else changes.")
        .clicked();
    if !pressed {
        return FormChange::default();
    }
    reseed(&mut laid, Rng::random_seed());
    match reader.to_json(&laid) {
        Ok(json) => {
            *value = json;
            FormChange::at(at)
        }
        Err(error) => {
            cx.state.errors.insert(at.to_owned(), error);
            FormChange::default()
        }
    }
}

/// The shape of one layer of the list the field `list` holds.
fn layer_shape<'s>(root: &'s Value, list: &'s Value) -> &'s Value {
    match schema::kind(root, schema::non_null(root, list)) {
        SchemaKind::Array(items) => schema::resolve(root, items),
        _ => &Value::Null,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LayerKind {
    Stand,
    Litter,
}

impl LayerKind {
    fn noun(self) -> &'static str {
        match self {
            LayerKind::Stand => "stand",
            LayerKind::Litter => "layer",
        }
    }
}

/// Clumps of the terrain a layer's own can lie with: whose they are, and the clumps.
struct LyingClumps {
    /// Where in the terrain they are held.
    at: String,
    whose: String,
    clumps: Clumps,
}

/// Every clumps of the terrain laid as `fields`: its own, and each layer's.
fn lying(cx: &FormCx, fields: &Map<String, Value>) -> Vec<LyingClumps> {
    let laid = Value::Object(fields.clone());
    let Ok(terrain) = cx.project.reader().row_from_json::<TerrainDef>(&laid) else {
        return Vec::new();
    };
    let stands = field!(TerrainDef, stands);
    let litter = format!("{}{}", field!(TerrainDef, litter), field!(Litter, layers));
    let clumps = field!(GrowthLayer, clumps);
    let own = terrain.clumps.map(|clumps| LyingClumps {
        at: field!(TerrainDef, clumps).to_owned(),
        whose: "The terrain's clumps".to_owned(),
        clumps,
    });
    let of_layers = |layers: &[GrowthLayer], at: &str, kind: LayerKind| {
        let lying = layers.iter().enumerate().filter_map(|(index, layer)| {
            Some(LyingClumps {
                at: format!("{at}/{index}{clumps}"),
                whose: format!(
                    "{} {} · {}",
                    words::capitalised(kind.noun()),
                    index + 1,
                    layer_title(cx, layer)
                ),
                clumps: layer.clumps?,
            })
        });
        lying.collect::<Vec<_>>()
    };
    let litter_layers = terrain.litter.as_ref().map(|litter| &litter.layers[..]);
    own.into_iter()
        .chain(of_layers(&terrain.stands, stands, LayerKind::Stand))
        .chain(of_layers(
            litter_layers.unwrap_or_default(),
            &litter,
            LayerKind::Litter,
        ))
        .collect()
}

/// What a layer is called by: the props it grows, or its blades.
fn layer_title(cx: &FormCx, layer: &GrowthLayer) -> String {
    if layer.blade.is_some() {
        return "Blades".to_owned();
    }
    let reader = cx.project.reader();
    let named: Vec<String> = (layer.props.iter())
        .filter_map(|kind| reader.to_json(&kind.prop).ok())
        .filter_map(|path| Some(forms::name_of_thing(cx.project, path.as_str()?)))
        .collect();
    match named.as_slice() {
        [] => "Nothing yet".to_owned(),
        named => words::clip(&named.join(" · "), 48),
    }
}

/// What a folded layer says of itself.
fn layer_sentence(root: &Value, shape: &Value, layer: &GrowthLayer) -> String {
    let among = name_of(field!(GrowthLayer, among));
    let side = serde_json::to_value(layer.among).unwrap_or_default();
    let side = schema::called(
        root,
        field_of(shape, among).schema,
        side.as_str().unwrap_or_default(),
    );
    let thick = format!(
        "{} on a square metre",
        forms::metres(f64::from(layer.per_square_meter))
    );
    match layer.blade {
        Some(_) => thick,
        None => format!("{thick} · {}", side.to_lowercase()),
    }
}

/// What was done to a layer by the marks of its card.
enum LayerAct {
    Remove(usize),
    Copy(usize),
    Move(usize, usize),
    ToStands(usize),
}

/// The layers of a terrain's stands or of its litter, a card each, and what adds one.
struct LayerList<'a> {
    kind: LayerKind,
    shape: &'a Value,
    at: &'a str,
    lie_with: &'a [LyingClumps],
}

impl LayerList<'_> {
    fn show(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        list: &mut Value,
        to_stands: &mut Option<Value>,
    ) -> FormChange {
        if !list.is_array() {
            *list = Value::Array(Vec::new());
        }
        let Some(layers) = list.as_array_mut() else {
            return FormChange::default();
        };
        let mut changed = FormChange::default();
        let mut act = None;
        let mut rows = Vec::new();
        let count = layers.len();
        for (index, layer) in layers.iter_mut().enumerate() {
            let (row, edited) = self.card(ui, cx, layer, (index, count), &mut act);
            rows.push(row);
            changed |= edited;
        }
        match act {
            Some(LayerAct::Remove(index)) => {
                layers.remove(index);
                changed = FormChange::at(self.at);
            }
            Some(LayerAct::Copy(index)) => {
                layers.insert(index + 1, layers[index].clone());
                changed = FormChange::at(self.at);
            }
            Some(LayerAct::Move(from, to)) => {
                let moved = layers.remove(from);
                layers.insert(to, moved);
                changed = FormChange::at(self.at);
            }
            Some(LayerAct::ToStands(index)) => {
                *to_stands = stand_of(cx, &layers[index]);
                if to_stands.is_some() {
                    layers.remove(index);
                    changed = FormChange::at(self.at);
                }
            }
            None => {}
        }
        let (added, add) = self.adder(ui, cx);
        if let Some(added) = added {
            let at = format!("{}/{}", self.at, layers.len());
            cx.come_to(&at);
            if !cx.entry_open(&at) {
                cx.turn_card(&at, false);
            }
            layers.push(added);
            changed = FormChange::at(self.at);
        }
        if shown::probed(ui.ctx()) {
            shown::list(
                ui.ctx(),
                ShownList {
                    pointer: self.at.to_owned(),
                    heading: words::capitalised(&words::several(self.kind.noun())),
                    rows,
                    add: Some(add),
                },
            );
        }
        changed
    }

    /// The card of the layer at `index` of `count`.
    fn card(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        layer: &mut Value,
        (index, count): (usize, usize),
        act: &mut Option<LayerAct>,
    ) -> (ShownListRow, FormChange) {
        let root = cx.root;
        let path = format!("{}/{index}", self.at);
        let typed = cx.project.reader().from_json::<GrowthLayer>(layer).ok();
        let title = typed.as_ref().map_or_else(
            || "A layer the game can't read".to_owned(),
            |typed| layer_title(cx, typed),
        );
        let sentence = typed
            .as_ref()
            .map_or_else(String::new, |typed| layer_sentence(root, self.shape, typed));
        let open = cx.entry_open(&path);
        let mut changed = FormChange::default();
        let mut marks = ui::list_row::RowMarks::default();
        let noun = self.kind.noun();
        let (mut marked, mut asked) = (None, None);
        let shown = FoldCard {
            id: Id::new(("layer", cx.row_key.as_deref(), &path)),
            title: &title,
            about: None,
            sentence: &sentence,
            state: FieldState::Set { off: false },
            said: None,
            open,
            marked: false,
            room: cx.room,
        }
        .show(
            ui,
            |ui| {
                if let Some(to) = controls::reorder(ui, index, count) {
                    marked = Some(LayerAct::Move(index, to));
                }
                let said = format!("Copy {noun}");
                let copy = glyph::button(ui, Mark::Duplicate, 16.0, theme::FAINT, &said);
                marks.copy = Some(copy.rect);
                if copy.on_hover_text(&said).clicked() {
                    marked = Some(LayerAct::Copy(index));
                }
                let remove = controls::remove(ui, &format!("Remove {noun}"));
                marks.remove = Some(remove.rect);
                if remove.clicked() {
                    marked = Some(LayerAct::Remove(index));
                }
            },
            |ui| {
                forms::error_line(ui, cx, &path);
                changed = self.body(ui, cx, layer, typed.as_ref(), &path);
                if self.kind == LayerKind::Litter {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(face::small_faint("Nobody bumps into litter."));
                        let stands = typed.as_ref().is_some_and(|typed| typed.blade.is_none());
                        let moved = ui
                            .add_enabled_ui(stands, |ui| controls::button(ui, "Move to stands"))
                            .inner
                            .on_hover_text("Makes it a stand, which bodies walk round.")
                            .on_disabled_hover_text("Only props can stand: blades are litter.");
                        if moved.clicked() {
                            asked = Some(LayerAct::ToStands(index));
                        }
                    });
                }
            },
        );
        if let Some(done) = marked.or(asked) {
            *act = Some(done);
        }
        ui.add_space(4.0);
        if shown.turned {
            cx.turn_card(&path, open);
        }
        cx.drawn(ui, &path, shown.rect);
        let row = ShownListRow {
            pointer: path,
            said: title,
            rect: shown.rect,
            open: Some(open),
            marked: false,
            marks,
            step: None,
        };
        (row, changed)
    }

    /// What an open layer's card holds: what it grows, how thickly and where, its clumps, and
    /// under its own *+ Add* what only some layers say.
    fn body(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        layer: &mut Value,
        typed: Option<&GrowthLayer>,
        path: &str,
    ) -> FormChange {
        let (props, blade, clumps) = (
            name_of(field!(GrowthLayer, props)),
            name_of(field!(GrowthLayer, blade)),
            name_of(field!(GrowthLayer, clumps)),
        );
        let stand_only = [
            field!(GrowthLayer, apart),
            field!(GrowthLayer, patches),
            field!(GrowthLayer, wading),
        ]
        .map(name_of);
        let litter_only = [name_of(field!(GrowthLayer, tint))];
        let blades = typed.is_some_and(|typed| typed.blade.is_some());
        let mut changed = FormChange::default();
        if self.kind == LayerKind::Litter {
            changed |= self.props_or_blades(ui, cx, layer, typed, path);
        }
        let lies = !blades && layer.get(clumps).is_some_and(|clumps| !clumps.is_null());
        let mut hidden = Vec::new();
        if lies || blades {
            hidden.push(clumps);
        }
        match self.kind {
            LayerKind::Stand => hidden.extend(litter_only.into_iter().chain([blade])),
            LayerKind::Litter => hidden.extend(stand_only),
        }
        if blades {
            // Blades grow evenly, so they are never asked where.
            hidden.extend([props, name_of(field!(GrowthLayer, among))]);
        } else {
            hidden.push(blade);
        }
        let absent = forms::fields(ui, cx, self.shape, layer, path, &hidden, &mut changed);
        if lies {
            changed |= self.clumps(ui, cx, layer, path);
        }
        changed |= forms::offer_parts(ui, cx, &absent, layer, path);
        if self.kind == LayerKind::Stand {
            changed |= another_way(ui, cx, layer, path, |stand: &mut GrowthLayer, seed| {
                stand.seed = seed;
            });
        }
        changed
    }

    /// Whether litter's layer is copies of props or bare blades: blades take the props' place.
    fn props_or_blades(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        layer: &mut Value,
        typed: Option<&GrowthLayer>,
        path: &str,
    ) -> FormChange {
        let Some(typed) = typed else {
            return FormChange::default();
        };
        let blades = typed.blade.is_some();
        let made = ["Props", "Blades"].map(|title| Choice { title, about: None });
        let mut pressed = None;
        ui.horizontal(|ui| {
            ui.label(theme::muted("Made of"));
            pressed = field::sides(ui, "Made of", &made, Some(usize::from(blades))).1;
        });
        let Some(to_blades) = pressed.map(|pressed| pressed == 1) else {
            return FormChange::default();
        };
        if to_blades == blades || !to_blades {
            // Props are picked one by one: the layer keeps its blades until the first is.
            return FormChange::default();
        }
        let bare = GrowthLayer {
            props: Vec::new(),
            blade: Some(BLADE),
            per_square_meter: BLADES_START,
            among: Among::Anywhere,
            clumps: None,
            ..typed.clone()
        };
        match cx.project.reader().to_json(&bare) {
            Ok(json) => {
                *layer = json;
                FormChange::at(path)
            }
            Err(_) => FormChange::default(),
        }
    }

    /// The clumps of a layer's own, and what they lie with.
    fn clumps(&self, ui: &mut Ui, cx: &mut FormCx, layer: &mut Value, path: &str) -> FormChange {
        let clumps = name_of(field!(GrowthLayer, clumps));
        let at = format!("{path}/{clumps}");
        let Some(fields) = layer.as_object_mut() else {
            return FormChange::default();
        };
        let field = field_of(self.shape, clumps);
        let root = cx.root;
        let lie_with = self.lie_with;
        forms::own_card(ui, cx, (field, false), fields, &at, |ui, cx, held| {
            let shape = schema::non_null(root, field.schema);
            let mut changed = forms::object_without(ui, cx, shape, held, &at, &[]);
            changed |= clumps_with(ui, cx, held, &at, lie_with);
            changed |= another_way(ui, cx, held, &at, |clumps: &mut Clumps, seed| {
                clumps.seed = seed;
            });
            changed
        })
    }

    /// What adds a layer: the prop a stand or a litter's layer begins with, picked, or for litter
    /// a layer of blades. Where the button stands.
    fn adder(&self, ui: &mut Ui, cx: &mut FormCx) -> (Option<Value>, egui::Rect) {
        let props = field_of(self.shape, name_of(field!(GrowthLayer, props)));
        let prop = match schema::kind(cx.root, schema::non_null(cx.root, props.schema)) {
            SchemaKind::Array(kind) => schema::property(
                schema::resolve(cx.root, kind),
                name_of(field!(GrownKind, prop)),
            ),
            _ => &Value::Null,
        };
        let noun = self.kind.noun();
        let mut added = None;
        let row = ui.horizontal(|ui| {
            glyph::show(ui, Mark::Plus, 13.0, theme::MUTED);
            let mut picked = Value::Null;
            cx.says_while_empty(Some(format!("Add a {noun} of…")));
            ui.scope(|ui| {
                ui.set_max_width(PICKER);
                let at = format!("{}/new", self.at);
                if forms::value(ui, cx, prop, &mut picked, &at).is_some() {
                    added = self.of_prop(cx, &picked);
                }
            });
            if self.kind == LayerKind::Litter && controls::button(ui, "Blades").clicked() {
                added = self.of_blades(cx);
            }
        });
        (added, row.response.rect)
    }

    fn of_prop(&self, cx: &FormCx, picked: &Value) -> Option<Value> {
        let reader = cx.project.reader();
        let prop = reader.from_json::<PropId>(picked).ok()?;
        let layer = GrowthLayer {
            props: vec![GrownKind {
                prop,
                share: 1.0,
                keeps_to: KeepsTo::Anywhere,
            }],
            per_square_meter: match self.kind {
                LayerKind::Stand => STAND_STARTS,
                LayerKind::Litter => STREWN_STARTS,
            },
            ..bare_layer()
        };
        reader.to_json(&layer).ok()
    }

    fn of_blades(&self, cx: &FormCx) -> Option<Value> {
        let layer = GrowthLayer {
            blade: Some(BLADE),
            per_square_meter: BLADES_START,
            ..bare_layer()
        };
        cx.project.reader().to_json(&layer).ok()
    }
}

const PICKER: f32 = 260.0;

/// A layer that says nothing yet.
fn bare_layer() -> GrowthLayer {
    GrowthLayer {
        props: Vec::new(),
        blade: None,
        per_square_meter: 0.0,
        size: SizeRange::default(),
        among: Among::Anywhere,
        clumps: None,
        apart: 0.0,
        patches: None,
        wading: None,
        tint: Tint::default(),
        seed: 0,
    }
}

/// Litter's layer `layer` as the stand it becomes: what only litter says left behind.
fn stand_of(cx: &FormCx, layer: &Value) -> Option<Value> {
    let reader = cx.project.reader();
    let litter = reader.from_json::<GrowthLayer>(layer).ok()?;
    let stand = GrowthLayer {
        blade: None,
        tint: Tint::default(),
        per_square_meter: litter
            .per_square_meter
            .min(engine::systems::area::terrain::MAX_STAND_DENSITY),
        ..litter
    };
    reader.to_json(&stand).ok()
}

/// *Clumps with*: has the clumps `value` holds lie where another's of the terrain do, by taking
/// that one's seed and width.
fn clumps_with(
    ui: &mut Ui,
    cx: &mut FormCx,
    value: &mut Value,
    at: &str,
    lie_with: &[LyingClumps],
) -> FormChange {
    let reader = cx.project.reader();
    let Ok(own) = reader.from_json::<Clumps>(value) else {
        return FormChange::default();
    };
    let others: Vec<&LyingClumps> = lie_with.iter().filter(|other| other.at != at).collect();
    if others.is_empty() {
        return FormChange::default();
    }
    let lies_with =
        |other: &&LyingClumps| other.clumps.seed == own.seed && other.clumps.across == own.across;
    let with = others.iter().position(lies_with);
    let choices: Vec<Choice> = others
        .iter()
        .map(|other| Choice {
            title: &other.whose,
            about: None,
        })
        .collect();
    let said = with.map_or("places of its own", |with| others[with].whose.as_str());
    let mut picked = None;
    let shown = FieldRow {
        label: "Clumps with",
        about: Some("Lies in the same places as another's clumps, by taking their width."),
        state: FieldState::Set { off: false },
        refused: None,
        width: Some(PICKER),
        room: cx.room,
    }
    .show(ui, |ui| {
        let shown = face::body(said);
        picked = field::dropdown(ui, "Clumps with", shown, PICKER, &choices, with).1;
    });
    let stands = forms::Standing::Set { off: false };
    let told = ("Clumps with", &stands, &*format!("{at}#with"));
    forms::report(ui, cx, told, Some(said.to_owned()), &shown);
    let Some(other) = picked.map(|picked| others[picked]) else {
        return FormChange::default();
    };
    let together = Clumps {
        seed: other.clumps.seed,
        across: other.clumps.across,
        ..own
    };
    match reader.to_json(&together) {
        Ok(json) => {
            *value = json;
            FormChange::at(at)
        }
        Err(_) => FormChange::default(),
    }
}

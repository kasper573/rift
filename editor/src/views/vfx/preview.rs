//! The vfx preview: a row's layers played on a site of the designer's choosing (an actor, an area,
//! a crowd in an area, or the screen), on the stage every preview shares.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use engine::core::content::Content;
use engine::core::geometry::{PlacedShape, Shape};
use engine::core::math::Offset;
use engine::core::units::{Degrees, Meters, Seconds};
use engine::core::vfx::render::VfxPreview;
use engine::core::vfx::{ParamValue, SiteKind, VfxDef, VfxId, VfxParams};
use engine::systems::actor::{BodyDef, BodyId};
use engine::systems::area::PropDef;
use strum::VariantArray;
use ui::egui::{self, Pos2, Stroke, Ui};
use ui::field::{self, Choice};
use ui::input::NumberField;
use ui::{controls, face, space, theme};

use super::page::EffectView;
use super::params::{ParamSpec, param_control};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::names::title_of_file;
use crate::row_form::preview::starting_body;
use crate::stage::{self, PosedActor, PosedScene, PosedVfx};
use crate::views::EditorViews;
use crate::views::area::camera::OrbitCamera;
use crate::views::area::viewport::{EffectRound, PlayedOn};
use crate::views::not_shown;
use crate::views::rounds::RoundTakes;
use crate::views::stage as view_stage;

const SLIDER_SURROUND: f32 = 130.0;
const MOST_ACTORS: u32 = 100;
const ON: f32 = 150.0;
/// How far apart the two a path runs between stand.
const APART: Meters = Meters(3.0);
const FIELD_WIDTH: f32 = 72.0;
/// How far from its middle a view of an effect alone takes in: a body, the two an effect runs
/// between, or a patch of ground.
const REACH: Meters = Meters(1.9);
const REACH_OF_A_PATH: Meters = Meters(3.0);
const REACH_OF_GROUND: Meters = Meters(3.2);
const PITCH: Degrees = Degrees(30.0);
/// How far over the ground the middle of such a view lies: about that of a body.
const MIDDLE: Meters = Meters(0.9);

/// The vfx previews: what the open row asked to see, and the values tried for its parameters in
/// place of their defaults, which the rest follow as they change.
pub struct VfxViews {
    on: PlayedOnKind,
    model: String,
    shape: Shape,
    facing: Degrees,
    crowd: u32,
    pub tried: HashMap<String, BTreeMap<String, ParamValue>>,
    /// How the page of each effect stands, by its file.
    pub pages: HashMap<String, EffectView>,
    /// The code typed for each shader that doesn't compile yet, by its file.
    pub(super) unfinished: HashMap<String, CodeDraft>,
}

/// Code that stands in the editor alone until it compiles, so the last that did goes on drawing.
pub(super) struct CodeDraft {
    /// What the file held as it was typed: another change to the file ends the draft.
    pub over: Arc<str>,
    pub text: String,
}

impl Default for VfxViews {
    fn default() -> VfxViews {
        VfxViews {
            on: PlayedOnKind::default(),
            model: String::new(),
            shape: Shape::Circle {
                radius: Meters(2.5),
            },
            facing: Degrees(0.0),
            crowd: 0,
            tried: HashMap::new(),
            pages: HashMap::new(),
            unfinished: HashMap::new(),
        }
    }
}

/// What the vfx plays on, as whoever picks it is told it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray)]
pub(crate) enum PlayedOnKind {
    #[default]
    Person,
    Thing,
    Ground,
    Path,
}

impl PlayedOnKind {
    fn title(self) -> &'static str {
        match self {
            PlayedOnKind::Person => "A person",
            PlayedOnKind::Thing => "A thing",
            PlayedOnKind::Ground => "The ground",
            PlayedOnKind::Path => "A path",
        }
    }

    fn site(self) -> SiteKind {
        match self {
            PlayedOnKind::Person => SiteKind::Actor,
            PlayedOnKind::Thing => SiteKind::Object,
            PlayedOnKind::Ground => SiteKind::Area,
            PlayedOnKind::Path => SiteKind::Path,
        }
    }

    /// The kinds of thing that take every layer of `def`, the likeliest first.
    pub(crate) fn fitting(def: &VfxDef) -> Vec<PlayedOnKind> {
        let fits = |kind: &PlayedOnKind| def.layers.iter().all(|layer| layer.plays_on(kind.site()));
        PlayedOnKind::VARIANTS
            .iter()
            .copied()
            .filter(fits)
            .collect()
    }

    /// The scene an effect plays on such a thing in, bodies of `model` in it, what of the scene it
    /// plays on, and the patch of ground when that is what it does.
    pub(crate) fn pose(
        self,
        content: &Content,
        model: Option<BodyId>,
        ground: Ground,
    ) -> (PosedScene, PlayedOn, Option<PlacedShape>) {
        let center = view_stage::center();
        let model = model.or_else(|| content.table::<BodyDef>().ids().next());
        let mut posed = PosedScene::default();
        let mut footprint = None;
        let played = match self {
            PlayedOnKind::Person => {
                posed
                    .actors
                    .extend(model.map(|model| PosedActor::standing(model, center)));
                PlayedOn::Cast(0)
            }
            PlayedOnKind::Path => {
                let far = center + Offset::new(APART.0, 0.0);
                let ends = [center, far].map(|at| Some(PosedActor::standing(model?, at)));
                posed.actors.extend(ends.into_iter().flatten());
                PlayedOn::Between(0, 1)
            }
            PlayedOnKind::Thing => {
                posed.prop = content.table::<PropDef>().ids().next();
                PlayedOn::Ghost
            }
            PlayedOnKind::Ground => {
                let placed = PlacedShape {
                    at: center,
                    facing: ground.facing.radians(),
                    shape: ground.shape,
                };
                let stands: Vec<_> = content.table::<BodyDef>().ids().collect();
                if !stands.is_empty() {
                    for (index, at) in placed.spread(ground.crowd).into_iter().enumerate() {
                        let model = stands[index % stands.len()];
                        posed.actors.push(PosedActor::standing(model, at));
                    }
                }
                footprint = Some(placed);
                PlayedOn::Area(placed)
            }
        };
        (posed, played, footprint)
    }

    /// Where an effect that plays on such a thing is seen from up close. A camera looks at a point
    /// of the ground, so one with a body's `MIDDLE` in the middle of its picture looks at the ground
    /// its line of sight meets behind it.
    pub(crate) fn camera(self) -> OrbitCamera {
        let (reach, along, over) = match self {
            PlayedOnKind::Path => (REACH_OF_A_PATH, Meters(APART.0 / 2.0), MIDDLE),
            PlayedOnKind::Ground => (REACH_OF_GROUND, Meters(0.0), Meters(0.0)),
            PlayedOnKind::Person | PlayedOnKind::Thing => (REACH, Meters(0.0), MIDDLE),
        };
        let framing = view_stage::framing(reach.0);
        let pitch = PITCH.radians();
        let behind = over.0 / f64::from(pitch.0.tan());
        let (sin, cos) = framing.yaw.0.sin_cos();
        let past = Offset::new(along.0 - behind * f64::from(sin), -behind * f64::from(cos));
        OrbitCamera {
            target: view_stage::center() + past,
            pitch,
            ..framing
        }
    }
}

/// The patch of ground an effect plays on, and how many stand on it.
pub(crate) struct Ground {
    shape: Shape,
    facing: Degrees,
    crowd: u32,
}

impl Default for Ground {
    fn default() -> Ground {
        let views = VfxViews::default();
        Ground {
            shape: views.shape,
            facing: views.facing,
            crowd: views.crowd,
        }
    }
}

/// The effect a preview plays: a file's, or one made to show a shader.
pub(super) struct Previewed<'a> {
    /// The file whose page it is on.
    pub key: &'a str,
    pub effect: VfxId,
    pub def: VfxDef,
    /// Whether no file holds `def`.
    pub made_up: bool,
    pub inside: Option<VfxId>,
    pub specs: &'a [ParamSpec],
}

pub(super) fn preview(editor: &mut Editor, ui: &mut Ui, shown: Previewed) {
    let Some(content) = editor.loaded() else {
        let size = crate::stage::size(ui);
        not_shown(editor, ui, shown.key, size);
        return;
    };
    let Previewed {
        key,
        effect,
        def,
        made_up,
        inside,
        specs,
    } = shown;
    let rounds = editor.views.toggles.rounds;
    let views = &mut editor.views.vfx;
    let fits = PlayedOnKind::fitting(&def);
    let Some(on) = fits
        .iter()
        .copied()
        .find(|kind| *kind == views.on)
        .or(fits.first().copied())
    else {
        field::refusal(ui, "No one thing takes all of its layers");
        return;
    };
    if views.model.is_empty() {
        views.model = starting_body(&content);
    }
    let view = views.pages.entry(key.to_owned()).or_default();
    let takes = RoundTakes {
        lasts: def.lasts,
        ends: def.ends(),
    };
    if ui.input_mut(|input| EditorKey::PlayPreview.consume(input)) {
        view.turn(!view.held && view.round.is_held_at_its_end(rounds, takes));
    }
    if !view.held {
        let dt = Seconds(ui.input(|input| input.stable_dt));
        view.round.advance(rounds, takes, dt);
        view.playhead = view.round.within(def.lasts);
        ui.ctx().request_repaint();
    }
    let (at, round) = if view.held {
        (view.playhead, None)
    } else {
        let apart = view.round.apart();
        let round = apart.map(|number| EffectRound {
            number,
            ends: takes.ends,
        });
        (view.round.age, round)
    };
    let hidden = view.hidden.clone();
    let tried = views.tried.entry(key.to_owned()).or_default();
    let params = specs
        .iter()
        .map(|spec| {
            let tried = tried.get(&spec.name).copied();
            let tried = tried.filter(|value| value.kind() == spec.kind);
            (spec.name.clone(), tried.unwrap_or(spec.default))
        })
        .collect();
    let params = VfxParams(params);
    let model = content.by_path::<BodyDef>(&views.model);
    let ground = Ground {
        shape: views.shape,
        facing: views.facing,
        crowd: views.crowd,
    };
    let (mut posed, played, footprint) = on.pose(&content, model, ground);
    let lasts = def.lasts;
    posed.vfx = Some(PosedVfx {
        effect,
        preview: VfxPreview {
            def: made_up.then(|| Arc::new(def)),
            hidden,
        },
        on: played,
        inside,
        params,
        at,
        round,
    });
    let drawn = stage::show_seen_from(editor, ui, &format!("vfx/{key}"), posed, on.camera());
    let EditorViews {
        vfx: views,
        toggles,
        ..
    } = &mut editor.views;
    let view = views.pages.entry(key.to_owned()).or_default();
    ui.horizontal(|ui| {
        let over = !view.held && view.round.is_held_at_its_end(rounds, takes);
        let word = if view.held || over { "Play" } else { "Stop" };
        if controls::keyed(ui, word, Some(&EditorKey::PlayPreview.cap()), true).clicked() {
            view.turn(over);
        }
        let mut moment = (view.playhead.0 * 100.0).round() / 100.0;
        let field = NumberField::new("playhead", &mut moment)
            .range(0.0..=lasts.0)
            .unit("s");
        if field.width(FIELD_WIDTH).show(ui) {
            view.seek(Seconds(moment));
        }
    });
    ui.horizontal(|ui| toggles.rounds.options(ui));
    played_on(ui, views, &content, &fits, on);
    let tried = views.tried.entry(key.to_owned()).or_default();
    if !specs.is_empty() {
        space::group(ui);
        ui.spacing_mut().slider_width = (ui.available_width() - SLIDER_SURROUND).max(60.0);
        for spec in specs {
            let held = tried.get(&spec.name).copied();
            let held = held.filter(|value| value.kind() == spec.kind);
            let mut value = held.unwrap_or(spec.default);
            ui.horizontal(|ui| {
                ui.label(theme::muted(&spec.name).monospace().size(12.5));
                if param_control(ui, &spec.name, spec, &mut value) {
                    tried.insert(spec.name.clone(), value);
                }
            });
        }
        if !tried.is_empty() && controls::button(ui, "Back to what it has otherwise").clicked() {
            tried.clear();
        }
    }
    let Some(shown) = drawn else {
        return;
    };
    if let Some(footprint) = footprint {
        let outline: Vec<Pos2> = footprint
            .outline()
            .into_iter()
            .map(|point| shown.canvas.to_screen(point))
            .collect();
        if let (Some(first), true) = (outline.first().copied(), outline.len() > 1) {
            let mut closed = outline.clone();
            closed.push(first);
            ui::paint::dashed_line(
                ui.painter(),
                &closed,
                Stroke::new(1.0, theme::WARN),
                4.0,
                3.0,
            );
        }
    }
}

fn played_on(
    ui: &mut Ui,
    views: &mut VfxViews,
    content: &Content,
    fits: &[PlayedOnKind],
    on: PlayedOnKind,
) {
    ui.horizontal(|ui| {
        ui.label(face::small("Played on"));
        let choices: Vec<Choice> = fits
            .iter()
            .map(|kind| Choice {
                title: kind.title(),
                about: None,
            })
            .collect();
        let picked = fits.iter().position(|kind| *kind == on);
        let shown = egui::RichText::new(on.title());
        let (_, pressed) = field::dropdown(ui, "played on", shown, ON, &choices, picked);
        if let Some(pressed) = pressed {
            views.on = fits[pressed];
        }
    });
    ui.horizontal_wrapped(|ui| match on {
        PlayedOnKind::Person | PlayedOnKind::Path => {
            controls::combo("preview-model")
                .width(160.0)
                .truncate()
                .selected_text(title_of_file(&views.model))
                .show_ui(ui, |ui| {
                    for candidate in content.table::<BodyDef>().paths() {
                        let title = title_of_file(candidate);
                        ui.selectable_value(&mut views.model, candidate.clone(), title);
                    }
                });
        }
        PlayedOnKind::Thing => {}
        PlayedOnKind::Ground => {
            shape_fields(ui, &mut views.shape);
            facing_field(ui, &mut views.facing);
        }
    });
    if on == PlayedOnKind::Ground {
        ui.horizontal(|ui| {
            ui.label(face::small("People on it"));
            let mut crowd = views.crowd as f32;
            if NumberField::new("crowd", &mut crowd)
                .range(0.0..=MOST_ACTORS as f32)
                .width(FIELD_WIDTH)
                .show(ui)
            {
                views.crowd = crowd.round() as u32;
            }
        });
    }
}

fn facing_field(ui: &mut Ui, facing: &mut Degrees) {
    NumberField::new("facing", &mut facing.0)
        .range(0.0..=360.0)
        .unit("°")
        .width(FIELD_WIDTH)
        .show(ui);
}

fn shape_fields(ui: &mut Ui, shape: &mut Shape) {
    let kinds = ["circle", "rect", "cone", "line"];
    let current = match shape {
        Shape::Circle { .. } => "circle",
        Shape::Rect { .. } => "rect",
        Shape::Cone { .. } => "cone",
        Shape::Line { .. } => "line",
    };
    let mut picked = current;
    controls::combo("preview-shape")
        .width(80.0)
        .selected_text(face::mono(current).size(13.0))
        .show_ui(ui, |ui| {
            for kind in kinds {
                ui.selectable_value(&mut picked, kind, kind);
            }
        });
    if picked != current {
        *shape = match picked {
            "rect" => Shape::Rect {
                width: Meters(3.0),
                height: Meters(2.0),
            },
            "cone" => Shape::Cone {
                angle: Degrees(90.0),
                length: Meters(2.5),
            },
            "line" => Shape::Line {
                length: Meters(4.0),
                width: Meters(1.0),
            },
            _ => Shape::Circle {
                radius: Meters(1.5),
            },
        };
    }
    let metres = |ui: &mut Ui, label: &str, value: &mut Meters| {
        ui.label(theme::faint(label).size(12.0));
        NumberField::new(label, &mut value.0)
            .range(0.1..=12.0)
            .width(FIELD_WIDTH)
            .show(ui);
    };
    match shape {
        Shape::Circle { radius } => metres(ui, "radius", radius),
        Shape::Rect { width, height } => {
            metres(ui, "width", width);
            metres(ui, "height", height);
        }
        Shape::Cone { angle, length } => {
            ui.label(theme::faint("angle").size(12.0));
            NumberField::new("angle", &mut angle.0)
                .range(5.0..=360.0)
                .unit("°")
                .width(FIELD_WIDTH)
                .show(ui);
            metres(ui, "length", length);
        }
        Shape::Line { length, width } => {
            metres(ui, "length", length);
            metres(ui, "width", width);
        }
    }
}

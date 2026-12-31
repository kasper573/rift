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
use ui::egui::{Pos2, Stroke, Ui};
use ui::field;
use ui::input::NumberField;
use ui::{controls, form, space, theme};

use super::page::EffectView;
use super::params::{ParamSpec, param_control};
use crate::app::Editor;
use crate::names::title_of_file;
use crate::row_form::preview::starting_body;
use crate::stage::{self, PosedActor, PosedScene, PosedVfx};
use crate::views::area::camera::OrbitCamera;
use crate::views::area::viewport::{EffectRound, PlayedOn};
use crate::views::not_shown;
use crate::views::options;
use crate::views::rounds::RoundTakes;
use crate::views::stage as view_stage;

const SLIDER_SURROUND: f32 = 130.0;
const MOST_ACTORS: u32 = 100;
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
            PlayedOnKind::Person => "a person",
            PlayedOnKind::Thing => "a thing",
            PlayedOnKind::Ground => "the ground",
            PlayedOnKind::Path => "a path",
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
        let size = crate::views::options::stage_size(ui);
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
    let dt = Seconds(ui.input(|input| input.stable_dt));
    let paused = editor.views.toggles.is_paused(key);
    if !paused {
        view.round.advance(takes, dt);
        view.playhead = view.round.within(def.lasts);
        ui.ctx().request_repaint();
    }
    let round = EffectRound {
        number: view.round.number,
        ends: takes.ends,
    };
    let (at, round) = if paused {
        (view.playhead, None)
    } else {
        (view.round.age, Some(round))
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
    options::play_or_pause(editor, ui, key, true);
    let views = &mut editor.views.vfx;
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
    options::lights(editor, ui);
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
    let kinds: Vec<(PlayedOnKind, String)> = fits
        .iter()
        .map(|kind| (*kind, kind.title().to_owned()))
        .collect();
    let mut picked = on;
    options::pick(ui, "On", &kinds, &mut picked);
    if picked != on {
        views.on = picked;
    }
    match on {
        PlayedOnKind::Person | PlayedOnKind::Path => {
            let bodies: Vec<(String, String)> = (content.table::<BodyDef>().paths().iter())
                .map(|path| (path.clone(), title_of_file(path)))
                .collect();
            options::pick(ui, "Body", &bodies, &mut views.model);
        }
        PlayedOnKind::Thing => {}
        PlayedOnKind::Ground => {
            shape_fields(ui, &mut views.shape);
            if !matches!(views.shape, Shape::Circle { .. }) {
                form::kv(ui, "Facing", |ui| facing_field(ui, &mut views.facing));
            }
            form::kv(ui, "People on it", |ui| {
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
}

fn facing_field(ui: &mut Ui, facing: &mut Degrees) {
    NumberField::new("facing", &mut facing.0)
        .range(0.0..=360.0)
        .unit("°")
        .width(FIELD_WIDTH)
        .show(ui);
}

fn shape_fields(ui: &mut Ui, shape: &mut Shape) {
    let kinds = ["circle", "rectangle", "cone", "line"].map(|kind| (kind, kind.to_owned()));
    let current = match shape {
        Shape::Circle { .. } => "circle",
        Shape::Rect { .. } => "rectangle",
        Shape::Cone { .. } => "cone",
        Shape::Line { .. } => "line",
    };
    let mut picked = current;
    options::pick(ui, "Shape", &kinds, &mut picked);
    if picked != current {
        *shape = match picked {
            "rectangle" => Shape::Rect {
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
    let sized = |ui: &mut Ui, asked: &str, value: &mut f64| {
        form::kv(ui, asked, |ui| {
            NumberField::new(asked, value)
                .range(0.1..=12.0)
                .unit("m")
                .width(FIELD_WIDTH)
                .show(ui);
        });
    };
    match shape {
        Shape::Circle { radius } => sized(ui, "Radius", &mut radius.0),
        Shape::Rect { width, height } => {
            sized(ui, "Width", &mut width.0);
            sized(ui, "Height", &mut height.0);
        }
        Shape::Cone { angle, length } => {
            form::kv(ui, "Angle", |ui| {
                NumberField::new("angle", &mut angle.0)
                    .range(5.0..=360.0)
                    .unit("°")
                    .width(FIELD_WIDTH)
                    .show(ui);
            });
            sized(ui, "Length", &mut length.0);
        }
        Shape::Line { length, width } => {
            sized(ui, "Length", &mut length.0);
            sized(ui, "Width", &mut width.0);
        }
    }
}

//! The stage scenes play on: the game's starting area, drawn as the game draws it, with the
//! actors of a scene standing on it and their plates over them. A scene is either posed by the
//! designer, or taken live from a server world running the game's own mechanics.

pub mod live;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use bevy::prelude::*;
use engine::core::content::Content;
use engine::core::ground::Heightfield;
use engine::core::math::Pos;
use engine::core::render::WorldPlace;
use engine::core::units::{Meters, Seconds};
use engine::core::vfx::render::{SiteExtent, VfxPreview};
use engine::core::vfx::{VfxId, VfxParams};
use engine::systems::GameSettings;
use engine::systems::actor::plate::{self, PlateLabel};
use engine::systems::actor::{ActorModel, Appearance, BodyId, appearance};
use engine::systems::area::prop::PropId;
use engine::systems::area::{Picture, Pictured};
use engine::systems::skill::SkillId;
use engine::systems::status::StatusEffectId;
use ui::egui::{self, Ui, Vec2 as EVec2};
use ui::theme;

use self::live::LiveWorld;
use crate::app::Editor;
use crate::views::area::camera::{AreaCanvas, OrbitCamera};
use crate::views::area::viewport::{AlwaysShows, Ghost, PlayedEffect, PlayedOn, StandingActor};
use crate::views::stage::{self as view_stage, StagePicture, StageShot};

/// The widest a stage is drawn, in points, and how tall it is to that.
const SIZE: [f32; 2] = [384.0, 288.0];
/// How far from its middle the stage takes in.
const REACH: Meters = Meters(6.0);

#[derive(Default)]
pub struct Stages {
    live: HashMap<String, LiveWorld>,
    shown: HashSet<String>,
    picture: StagePicture,
}

/// What a window asks to see this frame.
#[derive(Clone, PartialEq)]
pub enum Scene {
    Posed(PosedScene),
    Live(Scenario),
}

/// A scene arranged by the designer: actors standing as told, one vfx played
/// on a site of it.
#[derive(Clone, PartialEq, Default)]
pub struct PosedScene {
    pub actors: Vec<PosedActor>,
    /// A prop standing in its middle.
    pub prop: Option<PropId>,
    pub vfx: Option<PosedVfx>,
}

/// An actor as the stage places it: where it stands and the plate over its head.
#[derive(Clone, PartialEq)]
pub struct PosedActor {
    pub look: Appearance,
    pub at: Pos<Meters>,
    pub plate: Option<PlateLabel>,
}

impl PosedActor {
    pub fn standing(body: BodyId, at: Pos<Meters>) -> PosedActor {
        PosedActor {
            look: Appearance::of(body),
            at,
            plate: None,
        }
    }
}

/// An effect played over and over on the scene, held where `at` says of its run.
#[derive(Clone, PartialEq)]
pub struct PosedVfx {
    pub effect: VfxId,
    /// What it is drawn as, and without which of its layers.
    pub preview: VfxPreview,
    pub on: PlayedOn,
    /// What each actor standing inside an area site also plays, as the game plays a vfx's
    /// `on_actors_inside` on whoever an area catches.
    pub inside: Option<VfxId>,
    pub params: VfxParams,
    pub at: Seconds,
}

/// A scene the game's mechanics play out in a live world.
#[derive(Clone, PartialEq)]
pub enum Scenario {
    Status {
        body: BodyId,
        effect: StatusEffectId,
        applied: bool,
    },
    Skill {
        skill: SkillId,
    },
}

/// Where a stage was drawn, for a window to draw over it.
pub struct DrawnStage {
    pub canvas: AreaCanvas,
    /// What a live scenario reports: how many times its skill was used, or why it is refused.
    pub report: Option<String>,
}

/// Where the stage stands: the game's initial spawn, which every scene is laid out around.
pub fn center(content: &Content) -> Pos<Meters> {
    content.built::<GameSettings>().start.at
}

/// Draws the stage for `key` as wide as the window allows, playing `scene` on it.
pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str, scene: Scene) -> Option<DrawnStage> {
    show_seen_from(editor, ui, key, scene, camera)
}

/// [`show`], seen from where `camera` stands.
pub(crate) fn show_seen_from(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    scene: Scene,
    camera: impl FnOnce(&Content) -> OrbitCamera,
) -> Option<DrawnStage> {
    let Some((content, generation)) = editor
        .project
        .as_ref()
        .and_then(|project| Some((project.content.clone()?, project.generation)))
    else {
        ui.label(theme::muted("the preview plays once the content loads"));
        return None;
    };
    let stages = &mut editor.views.stage;
    stages.shown.insert(key.to_owned());
    let prop = match &scene {
        Scene::Posed(posed) => posed.prop,
        Scene::Live(_) => None,
    };
    let (actors, unshown, effect, report) = match &scene {
        Scene::Posed(posed) => (posed.actors.clone(), None, posed.vfx.clone(), None),
        Scene::Live(scenario) => {
            let live = match stages.live.get_mut(key) {
                Some(live) if live.generation == generation && !live.stale => live,
                _ => match LiveWorld::build(&content, scenario, generation) {
                    Ok(live) => stages
                        .live
                        .entry(key.to_owned())
                        .insert_entry(live)
                        .into_mut(),
                    Err(problem) => {
                        ui.label(theme::warn(problem));
                        return None;
                    }
                },
            };
            live.reconcile(scenario);
            live.step(Duration::from_secs_f32(ui.input(|i| i.stable_dt)));
            (
                live.actors(),
                Some(!live.vfx().is_empty()),
                None,
                Some(live.report.clone()),
            )
        }
    };
    let picture = stages.picture(&content, generation);
    let width = ui.available_width().min(SIZE[0]);
    let (rect, _) = ui.allocate_exact_size(
        EVec2::new(width, width * SIZE[1] / SIZE[0]),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::CANVAS);
    let Some(picture) = picture else {
        ui.label(theme::warn("the starting area has no terrain to stand on"));
        return None;
    };
    let view_key = format!("stage/{key}");
    view_stage::show_picture(editor, ui, &painter, rect, &view_key);
    let camera = camera(&content);
    let canvas = AreaCanvas::new(rect, camera, picture.area.clone());
    for actor in &actors {
        if let Some(label) = &actor.plate {
            let height = ActorModel::get(&content, actor.look.body).hitbox().height;
            plate::draw_label(ui, canvas.lifted(actor.at, height), label);
        }
    }
    if let Some(unshown) = unshown {
        let line = theme::warn("What it plays shows on the page of each effect, not here");
        if unshown {
            ui.label(line);
        } else {
            // Effects come and go from one use to the next, and nothing under the line may jump.
            let kept = egui::WidgetText::from(line).into_galley(
                ui,
                None,
                ui.available_width(),
                egui::TextStyle::Body,
            );
            ui.allocate_exact_size(kept.size(), egui::Sense::hover());
        }
    }
    let posed = PosedScene {
        actors,
        prop,
        vfx: effect,
    };
    ui.ctx().request_repaint();
    let shot = StageShot {
        camera,
        ..shot(&content, picture, posed)
    };
    view_stage::request(editor, ui, &view_key, rect, shot);
    Some(DrawnStage { canvas, report })
}

/// `posed` round the middle of the stage `picture` is of, as the stage's camera sees it.
pub(crate) fn shot(content: &Content, picture: Arc<Picture>, posed: PosedScene) -> StageShot {
    let spawn = &content.built::<GameSettings>().start;
    let PosedScene { actors, prop, vfx } = posed;
    let heights = &picture.area.heights;
    let size = |actor: &PosedActor| {
        let hitbox = ActorModel::get(content, actor.look.body).hitbox();
        SiteExtent {
            footprint: bevy::math::Vec2::splat(hitbox.radius.0 as f32 * 2.0),
            height: hitbox.height.0 as f32,
        }
    };
    let effect = vfx.map(|posed| PlayedEffect {
        on: posed.on,
        vfx: posed.effect,
        params: posed.params,
        preview: posed.preview,
        inside: posed.inside,
        sizes: actors.iter().map(size).collect(),
        ghost: prop.map(|prop| {
            let body = prop.get(content).body(content);
            SiteExtent {
                footprint: bevy::math::Vec2::splat(body.radius.0 as f32 * 2.0),
                height: body.height.0 as f32,
            }
        }),
        at: posed.at,
    });
    StageShot {
        camera: camera(content),
        cast: actors
            .iter()
            .map(|actor| standing(content, heights, actor))
            .collect(),
        effect,
        prop: prop.map(|prop| Ghost {
            prop,
            place: WorldPlace::at(spawn.at, heights.height_at(spawn.at)),
        }),
        lit: view_stage::StageLight::default(),
        picture,
    }
}

/// Where the stage is seen from.
pub(crate) fn camera(content: &Content) -> OrbitCamera {
    OrbitCamera {
        target: center(content),
        ..view_stage::framing(REACH.0)
    }
}

impl Stages {
    /// The place every scene is played at, as the game draws it.
    pub(crate) fn picture(&mut self, content: &Content, generation: u64) -> Option<Arc<Picture>> {
        let area = content.built::<GameSettings>().start.area;
        self.picture.of(content, generation, Pictured::Area(area))
    }
}

/// Lets go of the live worlds of the stages no window showed since the last call.
pub fn sync(editor: &mut Editor) {
    let stages = &mut editor.views.stage;
    let shown = std::mem::take(&mut stages.shown);
    stages.live.retain(|key, _| shown.contains(key));
}

fn standing(content: &Content, heights: &Heightfield, actor: &PosedActor) -> StandingActor {
    let model = ActorModel::get(content, actor.look.body);
    let ground = heights.height_at(actor.at);
    StandingActor {
        body: model.dressed(&appearance::look(content, &actor.look, &BTreeMap::new())),
        clip: Some(view_stage::model_idle_clip(model)),
        place: WorldPlace::at(actor.at, ground),
        held: None,
        crossed: Vec::new(),
        props: Vec::new(),
        layers: None,
        shows: AlwaysShows::of(model),
    }
}

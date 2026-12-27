//! The stage scenes play on: the practice ground, drawn as the game draws an area, with the
//! actors of a scene standing on it and their plates over them. A scene is either posed by the
//! designer, or taken live from a server world running the game's own mechanics.

pub mod live;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use bevy::prelude::*;
use engine::core::content::Content;
use engine::core::ground::Heightfield;
use engine::core::gui::ImageSource;
use engine::core::math::Pos;
use engine::core::render::WorldPlace;
use engine::core::units::{Meters, Seconds};
use engine::core::vfx::render::{SiteExtent, VfxPreview};
use engine::core::vfx::{VfxId, VfxParams};
use engine::systems::actor::plate::{self, PlateLabel};
use engine::systems::actor::{ActorModel, Appearance, BodyId};
use engine::systems::area::prop::PropId;
use engine::systems::area::{Picture, Pictured};
use engine::systems::skill::SkillId;
use engine::systems::status::{StatusEffectId, widget};
use ui::egui::{self, Ui, Vec2 as EVec2};
use ui::theme;

use self::live::LiveWorld;
use crate::app::Editor;
use crate::thumbs::ProjectImages;
use crate::views::area::camera::{AreaCanvas, OrbitCamera};
use crate::views::area::viewport::{Ghost, PlayedEffect, PlayedOn, StandingActor};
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
    /// `effect` put on a character of `body`, held a moment and taken off, over and over.
    Status {
        body: BodyId,
        effect: StatusEffectId,
    },
    /// `skill` aimed and used, over and over, on whom it is for.
    Skill { skill: SkillId },
}

/// Where a stage was drawn, for a window to draw over it.
pub struct DrawnStage {
    pub canvas: AreaCanvas,
}

/// Draws the stage for `key` as wide as the window allows, playing `scene` on it.
pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str, scene: Scene) -> Option<DrawnStage> {
    match scene {
        Scene::Posed(posed) => show_seen_from(editor, ui, key, posed, view_stage::framing(REACH.0)),
        Scene::Live(scenario) => show_live(editor, ui, key, &scenario),
    }
}

/// Draws the stage for `key` with `posed` on it, seen from where `camera` stands.
pub(crate) fn show_seen_from(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    posed: PosedScene,
    camera: OrbitCamera,
) -> Option<DrawnStage> {
    let (content, _) = loaded(editor)?;
    draw(editor, ui, key, camera, |ui, canvas, picture| {
        for actor in &posed.actors {
            if let Some(label) = &actor.plate {
                let model = ActorModel::get(&content, actor.look.body);
                let head = model.hovers() + model.hitbox().height;
                plate::draw_label(ui, canvas.lifted(actor.at, head), label);
            }
        }
        shot(&content, picture, posed)
    })
}

/// Draws the stage for `key` with `scenario` playing out on it in a world of its own.
fn show_live(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    scenario: &Scenario,
) -> Option<DrawnStage> {
    let Some(((content, generation), now)) = loaded(editor).zip(editor.views.now) else {
        let (rect, painter) = room(ui);
        view_stage::placeholder(&painter, rect, "Loading the game…");
        return None;
    };
    let stages = &mut editor.views.stage;
    stages.shown.insert(key.to_owned());
    let live = match stages.live.remove(key) {
        Some(live) if live.plays(scenario, generation) => Ok(live),
        _ => LiveWorld::build(&content, scenario, (generation, now)),
    };
    let mut live = match live {
        Ok(live) => live,
        Err(problem) => {
            ui.label(theme::warn(problem));
            return None;
        }
    };
    live.step(now);
    let shown = live.shown();
    let refused = live.refused.clone();
    let framed = live.framed;
    stages.live.insert(key.to_owned(), live);
    let camera = OrbitCamera {
        target: framed.middle,
        lift: framed.lift,
        ..view_stage::framing(framed.reach.0)
    };
    ui.ctx().request_repaint();
    let statuses = shown.statuses.clone();
    let drawn = draw(editor, ui, key, camera, |ui, canvas, picture| {
        for actor in &shown.actors {
            if let Some(label) = &actor.plate {
                let model = ActorModel::get(&content, actor.now.appearance.body);
                let head = model.hovers() + actor.now.hitbox.0.height;
                plate::draw_label(ui, canvas.lifted(actor.now.position.pos, head), label);
            }
        }
        StageShot {
            live: Some(shown),
            ..shot(&content, picture, PosedScene::default())
        }
    });
    if let Some(drawn) = &drawn {
        status_icons(editor, ui, &content, drawn.canvas.screen, &statuses);
    }
    if let Some(refused) = refused {
        ui.label(theme::warn(refused));
    }
    drawn
}

/// The content the stage plays from, and which load of the game it is of.
fn loaded(editor: &Editor) -> Option<(Content, u64)> {
    let project = editor.project.as_ref()?;
    Some((project.staged()?, project.content_generation))
}

/// The room of a stage as wide as the window allows, dark until its picture is drawn.
fn room(ui: &mut Ui) -> (egui::Rect, egui::Painter) {
    let (rect, _) = ui.allocate_exact_size(size(ui), egui::Sense::hover());
    (rect, ui.painter_at(rect))
}

/// How large a stage is in `ui`.
pub(crate) fn size(ui: &Ui) -> EVec2 {
    let width = ui.available_width().min(SIZE[0]);
    EVec2::new(width, width * SIZE[1] / SIZE[0])
}

/// Draws the stage for `key` from `camera`, and asks for what `stand` puts on it.
fn draw(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    camera: OrbitCamera,
    stand: impl FnOnce(&mut Ui, &AreaCanvas, Arc<Picture>) -> StageShot,
) -> Option<DrawnStage> {
    let (content, generation) = loaded(editor)?;
    let (rect, painter) = room(ui);
    let Some(picture) = editor.views.stage.picture(&content, generation) else {
        view_stage::placeholder(&painter, rect, "The game has no terrain to stand on");
        return None;
    };
    let view_key = format!("stage/{key}");
    let canvas = AreaCanvas::new(rect, camera, picture.area.clone());
    let whole = view_stage::show_picture(editor, ui, &painter, rect, &view_key);
    let shot = ui
        .scope(|ui| {
            if !whole {
                ui.set_invisible();
            }
            stand(ui, &canvas, picture)
        })
        .inner;
    ui.ctx().request_repaint();
    let shot = StageShot { camera, ..shot };
    view_stage::request(editor, ui, &view_key, rect, shot);
    Some(DrawnStage { canvas })
}

/// The icons of `statuses` in a corner of the picture at `rect`, as whoever bears them has them on
/// their screen.
fn status_icons(
    editor: &mut Editor,
    ui: &mut Ui,
    content: &Content,
    rect: egui::Rect,
    statuses: &[StatusEffectId],
) {
    let ctx = ui.ctx().clone();
    let Editor { project, form, .. } = &mut *editor;
    let Some(project) = project.as_ref() else {
        return;
    };
    let mut images = ProjectImages {
        ctx: &ctx,
        files: &project.files,
        thumbnails: &mut form.thumbnails,
    };
    let mut at = rect.min + EVec2::splat(STATUS_INSET);
    for status in statuses {
        let def = status.get(content);
        let image = images.image(&def.icon).map(|image| image.texture);
        let icon = egui::Rect::from_min_size(at, EVec2::splat(STATUS_ICON));
        widget::draw_icon(ui, image, icon, def.category(content), false);
        at.x += STATUS_ICON + STATUS_INSET;
    }
}

const STATUS_ICON: f32 = 28.0;
const STATUS_INSET: f32 = 10.0;

/// `posed` round the middle of the stage `picture` is of, as the stage's camera sees it.
pub(crate) fn shot(content: &Content, picture: Arc<Picture>, posed: PosedScene) -> StageShot {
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
        camera: view_stage::framing(REACH.0),
        cast: actors
            .iter()
            .map(|actor| standing(content, heights, actor))
            .collect(),
        effect,
        prop: prop.map(|prop| Ghost {
            prop,
            place: WorldPlace::at(view_stage::center(), Meters(0.0)),
        }),
        lit: view_stage::StageLight::default(),
        live: None,
        picture,
    }
}

impl Stages {
    /// The ground every scene is played on, as the game draws it.
    pub(crate) fn picture(&mut self, content: &Content, generation: u64) -> Option<Arc<Picture>> {
        self.picture.of(content, generation, Pictured::Stage)
    }
}

/// Lets go of the live worlds of the stages no window showed since the last call.
pub fn sync(editor: &mut Editor) {
    let stages = &mut editor.views.stage;
    let shown = std::mem::take(&mut stages.shown);
    stages.live.retain(|key, _| shown.contains(key));
}

fn standing(content: &Content, heights: &Heightfield, actor: &PosedActor) -> StandingActor {
    let idle = view_stage::model_idle_clip(ActorModel::get(content, actor.look.body));
    let look = (&actor.look, &BTreeMap::new());
    let stands = view_stage::standing(content, look, Some(idle), None, Vec::new(), Vec::new());
    StandingActor {
        place: WorldPlace {
            at: actor.at,
            foot: heights.height_at(actor.at) + stands.place.foot,
            ..stands.place
        },
        ..stands
    }
}

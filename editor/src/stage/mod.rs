//! The stage scenes play on: the practice ground, drawn as the game draws an area, with the
//! actors of a scene standing on it and their plates over them. A scene is either posed by the
//! designer, or taken live from a server world running the game's own mechanics.

pub mod live;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use bevy::prelude::*;
use engine::core::content::{Content, ContentFile};
use engine::core::ground::HeightReads;
use engine::core::gui::ImageSource;
use engine::core::math::Pos;
use engine::core::render::WorldPlace;
use engine::core::script::OwnerRow;
use engine::core::units::{Meters, Seconds};
use engine::core::vfx::render::{SiteExtent, VfxPreview};
use engine::core::vfx::{VfxId, VfxParams};
use engine::systems::GameSettings;
use engine::systems::actor::plate::{self, PlateLabel};
use engine::systems::actor::{ActorModel, Appearance, BodyDef, BodyId, LookDef};
use engine::systems::area::prop::PropId;
use engine::systems::area::{Picture, Pictured};
use engine::systems::player::snapshot::{CharacterSnapshot, SavedLook};
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::skill::{SKILL_RUNNER, SkillDef, SkillId};
use engine::systems::status::{STATUS_EFFECT_RUNNER, StatusEffectDef, StatusEffectId, widget};
use ui::egui::{self, Ui, Vec2 as EVec2};

use self::live::{LiveShown, LiveWorld};
use crate::app::Editor;
use crate::names::title_of_file;
use crate::project::Project;
use crate::thumbs::ProjectImages;
use crate::views::area::camera::{AreaCanvas, OrbitCamera};
use crate::views::area::viewport::{EffectRound, Ghost, PlayedEffect, PlayedOn, StandingActor};
use crate::views::options;
use crate::views::stage::{self as view_stage, StagePicture, StageShot, StageStands, StageState};
use crate::views::steps::run::{RunOwner, RunSetup};

/// How far from its middle the stage takes in.
const REACH: Meters = Meters(6.0);

#[derive(Default)]
pub struct Stages {
    live: HashMap<String, LiveWorld>,
    shown: HashSet<String>,
    seen: HashMap<String, StageState>,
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

/// An effect played on the scene, held where `at` says of its run: over and over, or once where it is
/// one `round`.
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
    pub round: Option<EffectRound>,
}

/// A scene the game's mechanics play out in a live world.
#[derive(Clone, PartialEq)]
pub enum Scenario {
    /// `effect` put on someone, held a moment and taken off, over and over.
    Status {
        effect: StatusEffectId,
        setup: RunSetup,
    },
    /// `skill` aimed and used, over and over, on whom it is for.
    Skill { skill: SkillId, setup: RunSetup },
}

impl Scenario {
    fn setup(&self) -> &RunSetup {
        match self {
            Scenario::Status { setup, .. } | Scenario::Skill { setup, .. } => setup,
        }
    }

    /// The thing whose script it plays out.
    pub(crate) fn runs(&self) -> OwnerRow {
        let (kind, table, row) = match self {
            Scenario::Status { effect, .. } => {
                (STATUS_EFFECT_RUNNER, StatusEffectDef::TABLE, effect.raw())
            }
            Scenario::Skill { skill, .. } => (SKILL_RUNNER, SkillDef::TABLE, skill.raw()),
        };
        OwnerRow {
            kind,
            table,
            row,
            object: None,
        }
    }
}

/// Who a scene or a play is about.
#[derive(Clone, PartialEq, Default)]
pub enum PlayedAs {
    /// A new character of the game's first class.
    #[default]
    NewCharacter,
    /// The test character of a file.
    TestCharacter(String),
    /// A new character in the body of a file.
    Body(String),
}

impl PlayedAs {
    pub fn snapshot(&self, content: &Content) -> Result<CharacterSnapshot, String> {
        let anew = || {
            CharacterSnapshot::of_def(content, "Tester", &content.built::<GameSettings>().player)
        };
        match self {
            PlayedAs::NewCharacter => Ok(anew()),
            PlayedAs::TestCharacter(path) => content
                .by_path::<TestCharacterDef>(path)
                .map(|character| character.get(content).snapshot(content))
                .ok_or_else(|| format!("test character {} does not read", title_of_file(path))),
            PlayedAs::Body(path) => {
                let body = content
                    .by_path::<BodyDef>(path)
                    .ok_or_else(|| format!("body {} does not read", title_of_file(path)))?;
                let look = LookDef::of(body).resolve(content);
                Ok(CharacterSnapshot {
                    appearance: SavedLook::of(content, &look),
                    ..anew()
                })
            }
        }
    }
}

/// Where a stage was drawn, for a window to draw over it.
pub struct DrawnStage {
    pub canvas: AreaCanvas,
}

/// Draws the stage for `key` as wide as the window allows, playing `scene` of the thing at `of` on
/// it.
pub fn show(
    editor: &mut Editor,
    ui: &mut Ui,
    (key, of): (&str, &str),
    scene: Scene,
) -> Option<DrawnStage> {
    match scene {
        Scene::Posed(posed) => show_seen_from(editor, ui, key, posed, view_stage::framing(REACH.0)),
        Scene::Live(scenario) => show_live(editor, ui, (key, of), &scenario),
    }
}

/// Draws the stage for `key` with `posed` on it, seen from where `camera` stands until it is moved.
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
    (key, of): (&str, &str),
    scenario: &Scenario,
) -> Option<DrawnStage> {
    let Some(((content, generation), now)) = loaded(editor).zip(editor.views.now) else {
        let (rect, painter) = room(ui);
        view_stage::placeholder(&painter, rect, "Loading the game…");
        return None;
    };
    let paused = editor.views.toggles.is_paused(of);
    let clouds = editor.views.area.viewports.clouds();
    let stages = &mut editor.views.stage;
    stages.shown.insert(key.to_owned());
    let live = match stages.live.remove(key) {
        Some(live) if live.plays(scenario, generation) => Ok(live),
        _ => LiveWorld::build(&content, scenario, (generation, now)),
    };
    let played = live.and_then(|mut live| {
        if paused {
            live.hold(now);
        } else {
            live.play(&content, (now, clouds))?;
        }
        Ok(live)
    });
    let mut live = match played {
        Ok(live) => live,
        Err(why) => {
            let size = options::stage_size(ui);
            view_stage::impossible(ui, size, &why);
            return None;
        }
    };
    let shown = live.shown();
    let refused = live.refused.clone();
    let framed = live.framed;
    stages.live.insert(key.to_owned(), live);
    if let Some(why) = refused {
        let size = options::stage_size(ui);
        view_stage::impossible(ui, size, &why);
        ui.ctx().request_repaint();
        return None;
    }
    let camera = view_stage::framing_live(framed);
    ui.ctx().request_repaint();
    let statuses = shown.statuses.clone();
    let drawn = draw(editor, ui, key, camera, |ui, canvas, picture| {
        draw_plates(ui, canvas, &content, &shown);
        StageShot {
            live: Some(shown),
            ..shot(&content, picture, PosedScene::default())
        }
    });
    if let Some(drawn) = &drawn {
        status_icons(editor, ui, &content, drawn.canvas.screen, &statuses);
    }
    drawn
}

/// The scene the page of the thing `runs` plays out, where one goes on.
pub(crate) fn live_of(editor: &Editor, runs: OwnerRow) -> Option<&LiveWorld> {
    let mut live = editor.views.stage.live.values();
    live.find(|live| live.runs() == runs)
}

/// Draws what goes on in the play of `owner` over `size`, where it goes on: whether there is such a
/// play.
pub(crate) fn show_play(editor: &mut Editor, ui: &mut Ui, owner: &RunOwner, size: EVec2) -> bool {
    let Some(run) = editor.views.steps.run_of_mut(owner) else {
        return false;
    };
    let content = run.world().resource::<Content>().clone();
    let (area, hour, inside) = (run.area, run.hour, run.inside());
    let kept = run.stage.take();
    let framed = run.framed();
    let first = || framed.map(StageState::framing_live);
    let mut state = kept.or_else(first).unwrap_or_default();
    if let Some(framed) = framed {
        state.follow(framed, ui.input(|input| input.stable_dt));
    }
    let shown = run.shown();
    let view_key = play_key(owner);
    let on = Pictured::Area(area);
    let turntable = view_stage::turntable(editor, ui, &view_key, size, &mut state, on);
    if let Some(run) = editor.views.steps.run_of_mut(owner) {
        run.stage = Some(state);
        run.unseen = !turntable.as_ref().is_some_and(|drawn| drawn.whole);
    }
    ui.ctx().request_repaint();
    let Some(turntable) = turntable else {
        return true;
    };
    let mut over = turntable.over(ui);
    draw_plates(&mut over, &turntable.canvas, &content, &shown);
    let lit = view_stage::StageLight {
        hour: Some(hour),
        ..options::light(editor, turntable.canvas.area())
    };
    turntable.play(editor, ui, shown, (lit, inside));
    true
}

/// The view the play of `owner` is drawn in.
pub(crate) fn play_key(owner: &RunOwner) -> String {
    format!("play:{}", owner.file)
}

fn draw_plates(ui: &mut Ui, canvas: &AreaCanvas, content: &Content, shown: &LiveShown) {
    for actor in &shown.actors {
        if let Some(label) = &actor.plate {
            let model = ActorModel::get(content, actor.now.appearance.body);
            let head = model.hovers() + actor.now.hitbox.0.height;
            plate::draw_label(ui, canvas.lifted(actor.now.position.pos, head), label);
        }
    }
}

/// The content the stage plays from, and which load of the game it is of.
fn loaded(editor: &Editor) -> Option<(Content, u64)> {
    let project = editor.project.as_ref()?;
    Some((project.staged()?, project.content_generation))
}

/// The room of a stage as wide as the window allows, dark until its picture is drawn.
fn room(ui: &mut Ui) -> (egui::Rect, egui::Painter) {
    let (rect, _) = ui.allocate_exact_size(options::stage_size(ui), egui::Sense::hover());
    (rect, ui.painter_at(rect))
}

/// Draws the stage for `key` from `home` until its camera is moved, and asks for what `stand` puts
/// on it.
fn draw(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    home: OrbitCamera,
    stand: impl FnOnce(&mut Ui, &AreaCanvas, Arc<Picture>) -> StageShot,
) -> Option<DrawnStage> {
    let kept = editor.views.stage.seen.remove(key);
    let mut state = kept.unwrap_or_else(|| StageState::looking(home));
    state.seen_from(home);
    let view_key = format!("stage/{key}");
    let size = options::stage_size(ui);
    let on = Pictured::Stage;
    let turntable = view_stage::turntable(editor, ui, &view_key, size, &mut state, on);
    editor.views.stage.seen.insert(key.to_owned(), state);
    let turntable = turntable?;
    let canvas = turntable.canvas.clone();
    let lit = options::light(editor, canvas.area());
    let shot = StageShot {
        lit,
        ..stand(&mut turntable.over(ui), &canvas, turntable.picture.clone())
    };
    turntable.show(editor, ui, shot);
    ui.ctx().request_repaint();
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
    let heights = picture.area.heights.at_hand();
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
        round: posed.round,
    });
    StageShot {
        cast: actors
            .iter()
            .map(|actor| standing(content, heights, actor))
            .collect(),
        effect,
        prop: prop.map(|prop| Ghost {
            prop,
            place: WorldPlace::at(view_stage::center(), Meters(0.0)),
        }),
        ..StageShot::empty(view_stage::framing(REACH.0), picture)
    }
}

impl Stages {
    /// The ground every scene is played on, as the game draws it.
    pub(crate) fn picture(&mut self, project: &Project) -> StageStands {
        self.picture.of(project, Pictured::Stage)
    }
}

/// Lets go of the live worlds of the stages no window showed since the last call.
pub fn sync(editor: &mut Editor) {
    let stages = &mut editor.views.stage;
    let shown = std::mem::take(&mut stages.shown);
    stages.live.retain(|key, _| shown.contains(key));
}

fn standing(content: &Content, heights: HeightReads<'_>, actor: &PosedActor) -> StandingActor {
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

use bevy::prelude::*;
use bevy_egui::EguiPrimaryContextPass;
use ui::{dusk, egui, float};

use super::{ClientScreen, ScreenMessages};
use crate::core::assets;
use crate::core::content::Content;
use crate::core::gui::{self, Band};
use crate::core::render::transition::{ActiveTransition, ScreenTransitionPhase};
use crate::core::render::world::gpu::{arena, clipmap};
use crate::core::render::world::{self, material, paint, terrain};
use crate::core::work::{WorkKind, WorkStep, WorkUnderWay, Working};
use crate::systems::area::scenery;
use crate::systems::area::{self, AreaDef, AreaId};
use crate::systems::area_map;
use crate::systems::messages;

/// Says in the screen's corner, while a transition's cover stands over it, what the screen waits
/// on under the cover: the player sees the wait is work under way.
pub struct CoverStatusPlugin;

impl Plugin for CoverStatusPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CoverStatus>()
            .add_systems(First, forget_uncovered)
            .add_systems(
                Update,
                await_connection.run_if(in_state(ClientScreen::Connecting)),
            )
            .add_systems(EguiPrimaryContextPass, show_status.in_set(Band::System));
    }
}

/// Something a covered view of an area waits on before it is uncovered: the cover closing over
/// it, the area it is put down in, shown through a frame whose work is tallied, and any work
/// under way a view waits on.
#[derive(Clone, Copy)]
pub enum ViewWait {
    Cover,
    Area,
    Work(Working),
}

impl ViewWait {
    /// What the timeline calls it.
    pub fn name(self) -> &'static str {
        match self {
            ViewWait::Cover => "the cover",
            ViewWait::Area => "the area shown",
            ViewWait::Work(working) => working.kind.name,
        }
    }
}

/// What a covered view of `area` still waits on, the earliest first.
pub fn view_waits(world: &World, area: AreaId) -> Vec<ViewWait> {
    let covering = world.resource::<ActiveTransition>().phase() == ScreenTransitionPhase::Out;
    let shown = area::render::shown_and_tallied(world) == Some(area);
    let holding = world.resource::<WorkUnderWay>().0.clone();
    (covering.then_some(ViewWait::Cover))
        .into_iter()
        .chain((!shown).then_some(ViewWait::Area))
        .chain(
            holding
                .into_iter()
                .filter(|working| working.awaited)
                .map(ViewWait::Work),
        )
        .collect()
}

/// Says that the covered view of `area` waits on the first of `waits` under way behind the cover.
pub fn await_view(world: &mut World, area: AreaId, waits: &[ViewWait]) {
    if let Some(&wait) = waits.iter().find(|wait| !matches!(wait, ViewWait::Cover)) {
        world.resource_mut::<CoverStatus>().0 = Some(Awaited::View { area, wait });
    }
}

/// Says that the covered screen waits on the server's answer.
pub fn await_answer(world: &mut World) {
    world.resource_mut::<CoverStatus>().0 = Some(Awaited::Answer);
}

/// What the screen last said it waits on while the cover has stood over it. It goes on saying it
/// until it says something else, so a wait done before the next begins doesn't blink out.
#[derive(Resource, Default)]
struct CoverStatus(Option<Awaited>);

#[derive(Clone, Copy)]
enum Awaited {
    Connection,
    Answer,
    View { area: AreaId, wait: ViewWait },
}

impl Awaited {
    fn said(self, content: &Content) -> String {
        let words = &messages::of(content).screen;
        match self {
            Awaited::Connection => words.awaiting_connection().to_owned(),
            Awaited::Answer => words.awaiting_answer().to_owned(),
            Awaited::View { area, wait } => match wait {
                ViewWait::Cover | ViewWait::Area => entering(words, content, area),
                ViewWait::Work(working) => work_said(words, content, area, working),
            },
        }
    }
}

fn entering(words: &ScreenMessages, content: &Content, area: AreaId) -> String {
    let name = content
        .table::<AreaDef>()
        .get(area)
        .map_or("", |def| def.name.as_str());
    words.awaiting_area(name)
}

/// How a player is told of `working`: in words of its own for the work a view most often waits
/// on, and otherwise of the step it comes in, so work of a kind new to the engine is told too.
fn work_said(words: &ScreenMessages, content: &Content, area: AreaId, working: Working) -> String {
    let count = working.count;
    let among =
        |kinds: &[&'static WorkKind]| kinds.iter().any(|kind| std::ptr::eq(working.kind, *kind));
    if among(&[&area::render::READING_TOPS]) {
        entering(words, content, area)
    } else if among(&[&assets::MODELS, &world::PLACING_MODELS, &arena::PREPARING]) {
        words.awaiting_models(count)
    } else if among(&[
        &assets::TEXTURES,
        &world::MODEL_TEXTURES,
        &material::SCALING,
    ]) {
        words.awaiting_textures(count)
    } else if among(&[&world::COMPILING]) {
        words.awaiting_shaders(count)
    } else if among(&[
        &world::PAINTING,
        &terrain::SCALING,
        &terrain::STACKING,
        &paint::BAKING_PAINTS,
    ]) {
        words.awaiting_ground_pictures().to_owned()
    } else if among(&[&world::DRESSING]) {
        words.awaiting_skins(count)
    } else if among(&[
        &scenery::RAISING_GROUND,
        &scenery::READING_TILES,
        &scenery::LACKING_GROUND,
        &clipmap::READING_GROUND,
    ]) {
        words.awaiting_ground().to_owned()
    } else if among(&[
        &scenery::PLACING_PROPS,
        &scenery::PICKING,
        &scenery::STANDING_LOTS,
    ]) {
        words.awaiting_props().to_owned()
    } else if among(&[&scenery::SCATTERING]) {
        words.awaiting_copies().to_owned()
    } else if among(&[&scenery::FAR_FIELD]) {
        words.awaiting_far_field().to_owned()
    } else if among(&[&scenery::GROWING_CANOPY, &scenery::CANOPY]) {
        words.awaiting_canopy().to_owned()
    } else if among(&[&scenery::GROWING_GRASS, &scenery::SOWING_GRASS]) {
        words.awaiting_grass().to_owned()
    } else if among(&[
        &scenery::DRAWING_SCENERY,
        &scenery::PLANNING,
        &scenery::RESTANDING,
    ]) {
        words.awaiting_scenery().to_owned()
    } else if among(&[&area_map::DRAWING_MAP]) {
        words.awaiting_map().to_owned()
    } else if among(&[&world::LEFT_OUT]) {
        words.awaiting_materials().to_owned()
    } else {
        step_said(words, working.kind.step)
    }
}

fn step_said(words: &ScreenMessages, step: WorkStep) -> String {
    match step {
        WorkStep::Connecting => words.awaiting_connection(),
        WorkStep::Loading => words.awaiting_loading(),
        WorkStep::Preparing => words.awaiting_preparing(),
        WorkStep::Standing => words.awaiting_standing(),
        WorkStep::Drawing => words.awaiting_drawing(),
        WorkStep::Refining => words.awaiting_refining(),
    }
    .to_owned()
}

fn forget_uncovered(
    transition: Res<ActiveTransition>,
    screen: Res<State<ClientScreen>>,
    mut status: ResMut<CoverStatus>,
) {
    if screen.is_changed() || transition.phase() != ScreenTransitionPhase::Hold {
        status.0 = None;
    }
}

fn await_connection(mut status: ResMut<CoverStatus>) {
    status.0 = Some(Awaited::Connection);
}

fn show_status(world: &mut World) {
    let Some(gui) = gui::context(world) else {
        return;
    };
    let covered = world.resource::<ActiveTransition>().phase() == ScreenTransitionPhase::Hold;
    let Some(awaited) = world.resource::<CoverStatus>().0.filter(|_| covered) else {
        return;
    };
    let Some(content) = world.get_resource::<Content>() else {
        return;
    };
    let said = awaited.said(content);
    let corner = egui::Area::new(egui::Id::new("cover status"))
        .order(Band::System.order())
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::Vec2::splat(-MARGIN))
        .interactable(false);
    float::anchored(&gui, corner, |ui| dusk::busy(ui, &said));
}

/// How far the status stands off the screen's corner.
const MARGIN: f32 = 28.0;

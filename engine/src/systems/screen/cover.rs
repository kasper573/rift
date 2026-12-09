use bevy::prelude::*;
use bevy_egui::EguiPrimaryContextPass;
use strum::VariantArray;
use ui::{dusk, egui, float};

use super::{ClientScreen, ScreenMessages};
use crate::core::content::Content;
use crate::core::gui::{self, Band};
use crate::core::render::transition::{ActiveTransition, ScreenTransitionPhase};
use crate::core::render::world::on_its_way;
use crate::systems::area::{self, AreaDef, AreaId, scenery};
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

/// Something a covered view of an area waits on before it is uncovered, in the order such things
/// come: the area entered, what it draws with, then its scenery standing up and drawn. A kind of
/// prop whose impostor is still baking draws as its model meanwhile, so the bake is not waited on.
#[derive(VariantArray, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewWait {
    Cover,
    Area,
    Models,
    Textures,
    Pipelines,
    GroundPictures,
    Skins,
    Ground,
    Props,
    Copies,
    FarField,
    Canopy,
    Grass,
    Scenery,
    Map,
    LeftOut,
}

impl ViewWait {
    /// What the timeline calls it.
    pub fn name(self) -> &'static str {
        match self {
            ViewWait::Cover => "the cover",
            ViewWait::Area => "the area shown",
            ViewWait::Models => "models",
            ViewWait::Textures => "textures",
            ViewWait::Pipelines => "pipelines",
            ViewWait::GroundPictures => "ground pictures",
            ViewWait::Skins => "skins",
            ViewWait::Ground => "ground",
            ViewWait::Props => "props",
            ViewWait::Copies => "copies",
            ViewWait::FarField => "the far field",
            ViewWait::Canopy => "canopy",
            ViewWait::Grass => "grass",
            ViewWait::Scenery => "the scenery drawn",
            ViewWait::Map => "the map",
            ViewWait::LeftOut => "a draw left out",
        }
    }
}

/// A wait still pending, with how many of its things are left where they are counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingWait {
    pub wait: ViewWait,
    pub count: u32,
}

/// What a covered view of `area` still waits on, in [`ViewWait`]'s order.
pub fn view_waits(world: &mut World, area: AreaId) -> Vec<PendingWait> {
    let coming = on_its_way(world);
    let short = scenery::shortfalls(world);
    let pending = |wait: ViewWait| -> Option<u32> {
        match wait {
            ViewWait::Cover => (world.resource::<ActiveTransition>().phase()
                == ScreenTransitionPhase::Out)
                .then_some(0),
            ViewWait::Area => (area::render::shown(world) != Some(area)).then_some(0),
            ViewWait::Models => counted(coming.models),
            ViewWait::Textures => counted(coming.textures),
            ViewWait::Pipelines => counted(coming.compiling),
            ViewWait::GroundPictures => counted(coming.pictures),
            ViewWait::Skins => counted(coming.skins),
            ViewWait::Ground => short.ground.any().then_some(0),
            ViewWait::Props => short.props.any().then_some(0),
            ViewWait::Copies => short.copies.any().then_some(0),
            ViewWait::FarField => short.far.seen().then_some(0),
            ViewWait::Canopy => short.canopy.seen().then_some(0),
            ViewWait::Grass => short.grass.any().then_some(0),
            ViewWait::Scenery => scenery::view_standing(world).then_some(0),
            ViewWait::Map => (!area_map::ready_for(world, area)).then_some(0),
            ViewWait::LeftOut => coming.left_out.then_some(0),
        }
    };
    ViewWait::VARIANTS
        .iter()
        .filter_map(|&wait| pending(wait).map(|count| PendingWait { wait, count }))
        .collect()
}

/// Says that the covered view of `area` waits on the first of `waits` under way behind the cover.
pub fn await_view(world: &mut World, area: AreaId, waits: &[PendingWait]) {
    if let Some(&pending) = waits.iter().find(|pending| pending.wait != ViewWait::Cover) {
        world.resource_mut::<CoverStatus>().0 = Some(Awaited::View { area, pending });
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Awaited {
    Connection,
    Answer,
    View { area: AreaId, pending: PendingWait },
}

impl Awaited {
    fn said(self, content: &Content) -> String {
        let words = &messages::of(content).screen;
        match self {
            Awaited::Connection => words.awaiting_connection().to_owned(),
            Awaited::Answer => words.awaiting_answer().to_owned(),
            Awaited::View { area, pending } => view_said(words, content, area, pending),
        }
    }
}

fn view_said(
    words: &ScreenMessages,
    content: &Content,
    area: AreaId,
    pending: PendingWait,
) -> String {
    let count = pending.count;
    match pending.wait {
        ViewWait::Cover | ViewWait::Area => {
            let name = content
                .table::<AreaDef>()
                .get(area)
                .map_or("", |def| def.name.as_str());
            words.awaiting_area(name)
        }
        ViewWait::Models => words.awaiting_models(count),
        ViewWait::Textures => words.awaiting_textures(count),
        ViewWait::Pipelines => words.awaiting_shaders(count),
        ViewWait::GroundPictures => words.awaiting_ground_pictures().to_owned(),
        ViewWait::Skins => words.awaiting_skins(count),
        ViewWait::Ground => words.awaiting_ground().to_owned(),
        ViewWait::Props => words.awaiting_props().to_owned(),
        ViewWait::Copies => words.awaiting_copies().to_owned(),
        ViewWait::FarField => words.awaiting_far_field().to_owned(),
        ViewWait::Canopy => words.awaiting_canopy().to_owned(),
        ViewWait::Grass => words.awaiting_grass().to_owned(),
        ViewWait::Scenery => words.awaiting_scenery().to_owned(),
        ViewWait::Map => words.awaiting_map().to_owned(),
        ViewWait::LeftOut => words.awaiting_materials().to_owned(),
    }
}

fn counted(count: u32) -> Option<u32> {
    (count > 0).then_some(count)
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

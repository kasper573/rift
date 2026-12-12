mod attack;
mod default;
mod gather;
mod interact;
mod interface;
mod locked;
mod pickup;
mod walk;

use crate::core::math::PosSchema;
use bevy::ecs::entity::MapEntities;
use bevy::prelude::*;
use bevy::window::{
    CursorIcon, CursorOptions, CustomCursor, CustomCursorImage, PrimaryWindow, SystemCursorIcon,
};
use bevy_egui::EguiPrimaryContextPass;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ui::egui;
use ui::float;

use super::map::{self, InputAction};
use super::marks::HoverMark;
use crate::core::content::{Content, Fixture};
use crate::core::gui::{self, Band};
use crate::core::math::Pos;
use crate::core::render::transition::WorldViewSystems;
use crate::core::render::world::decal::GroundDecal;
use crate::core::render::{self, Pointed, PointerReach};
use crate::core::units::{Meters, Storey};
use crate::systems::GameSettings;
use crate::systems::interface::{CursorDef, CursorId, CursorShape};
use crate::systems::movement::Position;
use crate::systems::player::session::{self, MyCharacter};
use crate::systems::screen::ClientScreen;
use crate::systems::skill::aim::AimClaimant;

#[derive(Serialize, Deserialize, JsonSchema, MapEntities, Clone, Copy, PartialEq, Debug)]
pub enum ClickClaim {
    Interface,
    Locked,
    Attack(
        #[entities]
        #[schemars(with = "u64")]
        Entity,
    ),
    Aim(
        #[entities]
        #[schemars(with = "u64")]
        Entity,
    ),
    AimAt(#[schemars(with = "PosSchema")] Pos<Meters>),
    Pickup(
        #[entities]
        #[schemars(with = "u64")]
        Entity,
    ),
    Gather(
        #[entities]
        #[schemars(with = "u64")]
        Entity,
    ),
    Interact(
        #[entities]
        #[schemars(with = "u64")]
        Entity,
    ),
    /// A walk to a spot of a storey.
    Walk {
        #[schemars(with = "PosSchema")]
        at: Pos<Meters>,
        storey: Storey,
    },
    Nothing,
}

pub fn claim(world: &mut World) -> ClickClaim {
    let pointed = render::pointed(world);
    claim_at(world, pointed.as_ref())
}

pub fn claim_at(world: &mut World, pointed: Option<&Pointed>) -> ClickClaim {
    CLAIMANTS
        .iter()
        .find_map(|claimant| claimant.claim(world, pointed))
        .unwrap_or(ClickClaim::Nothing)
}

/// How the pointer looks: one of the game's own cursors, or the system's.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cursor {
    Shaped(CursorId),
    System(SystemCursorIcon),
}

impl Cursor {
    /// One of the cursors every game provides.
    pub fn fixed(world: &World, shape: CursorShape) -> Cursor {
        Cursor::Shaped(shape.id(world.resource::<Content>()))
    }
}

/// The game's cursor the pointer shows in the area, none while it shows the system's own.
pub fn game_cursor(world: &World) -> Option<CursorId> {
    match world.resource::<ChosenCursor>().0 {
        Some(Cursor::Shaped(cursor)) => Some(cursor),
        Some(Cursor::System(_)) | None => None,
    }
}

/// A claimant takes a click by claiming it from where the pointer points into the world, which is
/// `None` while the pointer is off the world or over the interface.
pub trait Claimant: Send + Sync {
    fn claim(&self, world: &mut World, pointed: Option<&Pointed>) -> Option<ClickClaim>;
    fn drive(&self, world: &mut World, claim: Option<ClickClaim>, start: bool);
    fn cursor(&self, world: &mut World, claim: ClickClaim) -> Option<Cursor>;
    /// The mark laid on the ground under what the claimant would take.
    fn mark(&self, _world: &mut World, _claim: ClickClaim) -> Option<GroundDecal> {
        None
    }
}

// The first claimant to claim a click takes it.
static CLAIMANTS: &[&dyn Claimant] = &[
    &interface::InterfaceClaimant,
    &locked::LockedClaimant,
    &AimClaimant,
    &pickup::PickupClaimant::AskedPlate,
    &attack::AttackClaimant,
    &pickup::PickupClaimant::Item,
    &gather::GatherClaimant,
    &interact::InteractClaimant,
    &walk::WalkClaimant,
    &default::DefaultClaimant,
];

pub fn plugin(app: &mut App) {
    app.init_resource::<Latched>()
        .init_resource::<LockSeen>()
        .init_resource::<ChosenCursor>()
        .init_resource::<ShownCursor>()
        .add_systems(PreUpdate, reach_pointer.run_if(resource_exists::<Content>))
        .add_systems(
            Update,
            load_cursors.run_if(resource_exists_and_changed::<Content>),
        )
        .add_systems(
            Update,
            (
                update
                    .in_set(WorldViewSystems)
                    .run_if(in_state(ClientScreen::Area)),
                show_cursor.after(update),
            ),
        )
        .add_systems(EguiPrimaryContextPass, draw_cursor.in_set(Band::Cursor));
}

/// Tells the pointer how far from the player's character pointing at the ground can do
/// anything: as far as the character sees, which is all it may aim at or reach for, or as far as
/// a walk may be headed, the farther of the two. With no character in the world, pointing
/// reaches no ground.
pub fn reach_pointer(
    mut commands: Commands,
    me: Res<MyCharacter>,
    standing: Query<&Position>,
    content: Res<Content>,
    told: Option<Res<PointerReach>>,
) {
    let settings = content.built::<GameSettings>();
    let reach = (me.0)
        .and_then(|me| standing.get(me).ok())
        .map(|at| PointerReach {
            round: at.pos,
            reach: Meters(settings.sight.0.max(settings.walk_destination_radius.0)),
        });
    match reach {
        Some(reach) if told.as_deref() != Some(&reach) => commands.insert_resource(reach),
        None if told.is_some() => commands.remove_resource::<PointerReach>(),
        _ => {}
    }
}

#[derive(Resource, Default)]
struct Latched(Option<GestureIndex>);

#[derive(Resource, Default)]
struct LockSeen(bool);

#[derive(Clone, Copy)]
struct GestureIndex(usize);

#[derive(Resource, Default)]
/// The cursor the area's claimants chose for this frame, `None` where no claimant runs.
struct ChosenCursor(Option<Cursor>);

/// The system draws its cursor as the pointer moves, but a frame reaches the screen a few frames
/// after it reads the pointer, so whatever the interface drags would trail a system cursor. While
/// something is dragged, the cursor is drawn in the frame instead, with what it drags.
#[derive(Resource, Default, PartialEq, Clone)]
struct ShownCursor {
    icon: Option<CursorIcon>,
    in_frame: Option<CursorId>,
}

// Held for the whole session: a cursor loaded by path on each switch is unloaded as soon as the
// shape changes, and the next switch back finds it missing again.
#[derive(Resource)]
struct CursorImages(Vec<(CursorId, Handle<Image>)>);

fn load_cursors(
    content: Res<Content>,
    work: Res<crate::core::work::Work>,
    assets: Res<AssetServer>,
    mut commands: Commands,
) {
    let picture = &crate::core::assets::INTERFACE_PICTURES;
    let images = content
        .ids::<CursorDef>()
        .map(|cursor| {
            let path = cursor.get(&content).image.path();
            (cursor, work.load(&assets, picture, path))
        })
        .collect();
    commands.insert_resource(CursorImages(images));
}

fn update(world: &mut World) {
    forget_clicks_across_lock(world);

    let pointed = render::pointed(world);
    let claims: Vec<Option<ClickClaim>> = CLAIMANTS
        .iter()
        .map(|claimant| claimant.claim(world, pointed.as_ref()))
        .collect();
    let mut active = world.resource::<Latched>().0;
    let pressed = map::pressed(world, InputAction::Interact);
    let just = map::just_pressed(world, InputAction::Interact);
    // A click pressed and released between two frames arrives as `just` without `pressed`.
    if just {
        active = claims.iter().position(Option::is_some).map(GestureIndex);
    } else if !pressed {
        active = None;
    }
    if let Some(GestureIndex(index)) = active {
        CLAIMANTS[index].drive(world, claims[index], just);
    }
    world.resource_mut::<Latched>().0 = active.filter(|_| pressed);

    let mut cursor = None;
    let mut mark = None;
    let mut first_claimant = true;
    for (claimant, claim) in CLAIMANTS.iter().zip(&claims) {
        let Some(claim) = *claim else {
            continue;
        };
        if first_claimant {
            mark = claimant.mark(world, claim);
            first_claimant = false;
        }
        cursor = claimant.cursor(world, claim);
        if cursor.is_some() {
            break;
        }
    }
    world.resource_mut::<HoverMark>().0 = mark;
    world.resource_mut::<ChosenCursor>().0 = cursor;
}

fn forget_clicks_across_lock(world: &mut World) {
    let locked = session::is_locked(world);
    if std::mem::replace(&mut world.resource_mut::<LockSeen>().0, locked) != locked {
        world.resource_mut::<ButtonInput<MouseButton>>().reset_all();
        world.resource_mut::<Latched>().0 = None;
    }
}

fn show_cursor(world: &mut World) {
    let in_area = *world.resource::<State<ClientScreen>>().get() == ClientScreen::Area;
    let chosen = in_area
        .then(|| world.resource::<ChosenCursor>().0)
        .flatten();
    say_pointer_body(world, chosen);
    let shown = match chosen {
        None => ShownCursor {
            icon: Some(CursorIcon::System(SystemCursorIcon::Default)),
            in_frame: None,
        },
        Some(Cursor::Shaped(cursor)) if gui::dragging(world) => ShownCursor {
            icon: None,
            in_frame: Some(cursor),
        },
        Some(Cursor::Shaped(cursor)) => {
            let icon = content_cursor(world, cursor);
            if let CursorIcon::Custom(CustomCursor::Image(image)) = &icon
                && !world.resource::<Assets<Image>>().contains(&image.handle)
            {
                return;
            }
            ShownCursor {
                icon: Some(icon),
                in_frame: None,
            }
        }
        Some(Cursor::System(icon)) => ShownCursor {
            icon: Some(CursorIcon::System(icon)),
            in_frame: None,
        },
    };
    if *world.resource::<ShownCursor>() == shown {
        return;
    }
    world.insert_resource(shown.clone());
    let Ok(window) = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
    else {
        return;
    };
    let mut window = world.entity_mut(window);
    if let Some(icon) = shown.icon {
        window.insert(icon);
    }
    if let Some(mut options) = window.get_mut::<CursorOptions>() {
        options.visible = shown.in_frame.is_none();
    }
}

fn say_pointer_body(world: &mut World, chosen: Option<Cursor>) {
    let Some(gui) = gui::context(world) else {
        return;
    };
    let body = match chosen {
        Some(Cursor::Shaped(cursor)) => {
            let content = world.resource::<Content>().clone();
            let cursor = cursor.get(&content);
            let hotspot = egui::vec2(f32::from(cursor.hotspot.x), f32::from(cursor.hotspot.y));
            gui::image(world, &cursor.image)
                .map(|image| egui::Rect::from_min_size(egui::Pos2::ZERO - hotspot, image.size))
        }
        Some(Cursor::System(_)) | None => None,
    };
    float::set_pointer_body(&gui, body);
}

fn draw_cursor(world: &mut World) {
    let Some(shown) = world.resource::<ShownCursor>().in_frame else {
        return;
    };
    let Some(gui) = gui::context(world) else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let cursor = shown.get(&content);
    let hotspot = egui::vec2(f32::from(cursor.hotspot.x), f32::from(cursor.hotspot.y));
    let Some(image) = gui::image(world, &cursor.image) else {
        return;
    };
    float::at_pointer(
        &gui,
        egui::Id::new("drawn cursor"),
        Band::Cursor.order(),
        -hotspot,
        |ui| ui.add(image.widget(image.size)),
    );
}

fn content_cursor(world: &World, shown: CursorId) -> CursorIcon {
    let cursor = shown.get(world.resource::<Content>());
    let handle = world
        .get_resource::<CursorImages>()
        .and_then(|images| images.0.iter().find(|(known, _)| *known == shown))
        .map(|(_, handle)| handle.clone())
        .unwrap_or_default();
    CursorIcon::Custom(CustomCursor::Image(CustomCursorImage {
        handle,
        texture_atlas: None,
        flip_x: false,
        flip_y: false,
        rect: None,
        hotspot: (cursor.hotspot.x, cursor.hotspot.y),
    }))
}

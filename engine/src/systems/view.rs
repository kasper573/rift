use bevy::prelude::*;
use bevy_egui::EguiPrimaryContextPass;
use ui::egui;

use crate::core::audio::playback::{Hush, Listener};
use crate::core::content::Content;
use crate::core::gui::{self, Band};
use crate::core::interpolate::{Jumps, RenderValueSystems};
use crate::core::math::Pos;
use crate::core::render::RenderOrigin;
use crate::core::render::world::gpu::clearing::{BodySpan, FollowedBody};
use crate::core::render::{
    CameraPreferences, CameraRig, CameraRigSystems, GroundHeights, ShownStoreys,
};
use crate::core::units::{MeterPos, Meters, Seconds};
use crate::systems::actor::{self, Aloft, Hitbox};
use crate::systems::area::{self, AreaId, AreaTag};
use crate::systems::movement::displace::Displacement;
use crate::systems::movement::{Position, RenderPosition};
use crate::systems::player::session::MyCharacter;
use crate::systems::screen::ClientScreen;

/// Time the follow camera takes to close half the gap to the player. Smaller is snappier, larger
/// floatier; this is what makes the camera glide after the actor rather than rigidly lock to it.
const CAMERA_HALF_LIFE: Seconds = Seconds(0.09);
/// How high above the player's feet the camera looks: about the chest of a standing character.
const FOCUS_HEIGHT: Meters = Meters(1.0);
/// How long the view takes to clear after a cut that stands in for a sweep.
const FADE: Seconds = Seconds(0.3);
/// The shortest cut a fade covers: one shorter moves the view too little to need hiding.
const FADE_FROM: Meters = Meters(1.0);

pub struct CameraFollowPlugin;

impl Plugin for CameraFollowPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::core::render::RenderOrigin>()
            .init_resource::<ShownStoreys>()
            .init_resource::<Hush>()
            .init_resource::<FollowedBody>();
        app.init_resource::<FollowCenter>()
            .init_resource::<ViewFade>()
            .add_systems(
                Update,
                track_player
                    .after(RenderValueSystems)
                    .in_set(CameraRigSystems)
                    .run_if(in_state(ClientScreen::Area))
                    .run_if(resource_exists::<CameraRig>),
            )
            .add_systems(
                EguiPrimaryContextPass,
                clear_view
                    .in_set(Band::World)
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(OnExit(ClientScreen::Area), show_every_storey);
    }
}

fn show_every_storey(
    mut shown: ResMut<ShownStoreys>,
    mut hush: ResMut<Hush>,
    mut followed: ResMut<FollowedBody>,
) {
    *shown = ShownStoreys::default();
    *hush = Hush::default();
    *followed = FollowedBody::default();
}

/// Where the camera looks, eased toward the player each frame: the point on the ground and how
/// high the player's feet stand there, eased together, so a player put somewhere higher or lower,
/// as onto a boat, is followed there as smoothly as along the ground.
#[derive(Resource, Default)]
struct FollowCenter(Option<Follow>);

#[derive(Clone, Copy)]
struct Follow {
    followed: Followed,
    at: Pos<Meters>,
    feet: Meters,
    /// The count of times the player was put close by, as it stood when last looked at.
    hops: Jumps,
    /// Whether a leap was taking the player when last looked at, for a player who likes less
    /// motion.
    leaping: bool,
}

/// Who the camera follows, where: the camera glides after them only while this stays the same, and
/// cuts to them when it changes, as they jump, cross into another area, or someone else is followed.
#[derive(Clone, Copy, PartialEq)]
struct Followed {
    entity: Entity,
    area: AreaId,
    jumps: Jumps,
}

/// How much longer the view stays covered after a cut, for a player who likes less motion.
#[derive(Resource, Default)]
struct ViewFade(Seconds);

fn track_player(world: &mut World) {
    let Some(seen) = world.resource::<MyCharacter>().0 else {
        return;
    };
    let Ok(character) = world.get_entity(seen) else {
        return;
    };
    let (Some(render), Some(server), Some(tag)) = (
        character.get::<RenderPosition>(),
        character.get::<Position>(),
        character.get::<AreaTag>(),
    ) else {
        return;
    };
    let (shown, storey, hops) = (render.0, render.1, server.hops);
    let capsule = character.get::<Hitbox>().map(|hitbox| hitbox.0);
    let inside = area::of(world, seen).and_then(|area| area.seen_inside(render.stands()));
    let followed = Followed {
        entity: seen,
        area: tag.area,
        jumps: server.jumps,
    };
    let still = world.resource::<CameraPreferences>().steady;
    let leap = character
        .get::<Displacement>()
        .filter(|taken| still && taken.height.0 > 0.0);
    let (at, feet) = match (leap, character.get::<Aloft>()) {
        (Some(leap), _) => (leap.landing().pos, Meters(leap.to.y)),
        (None, Some(aloft)) => (shown, aloft.0),
        (None, None) => {
            let ground = world.get_resource::<GroundHeights>();
            (
                shown,
                ground.map_or(Meters(0.0), |ground| ground.height_on(shown, storey)),
            )
        }
    };
    let leaping = leap.is_some();
    let caught = 1.0 - 0.5_f32.powf(world.resource::<Time>().delta_secs() / CAMERA_HALF_LIFE.0);
    let mut cut = None;
    let (at, feet) = match world.resource::<FollowCenter>().0 {
        Some(was) if was.followed == followed => {
            let put = was.hops != hops || (leaping && !was.leaping);
            if still && put {
                cut = Some(was.at.distance(at));
                (at, feet)
            } else {
                (
                    was.at.lerp(at, f64::from(caught)),
                    Meters(was.feet.0 + (feet.0 - was.feet.0) * f64::from(caught)),
                )
            }
        }
        _ => (at, feet),
    };
    if cut.is_some_and(|across| across.0 >= FADE_FROM.0) {
        world.resource_mut::<ViewFade>().0 = FADE;
    }
    world
        .resource_mut::<ShownStoreys>()
        .set_if_neq(ShownStoreys { inside });
    let hush = area::of(world, seen).map_or_else(Hush::default, |area| {
        area.hush(world.resource::<Content>(), inside)
    });
    world.resource_mut::<Hush>().set_if_neq(hush);
    world.resource_mut::<Listener>().0 = Some(shown);
    world.resource_mut::<FollowCenter>().0 = Some(Follow {
        followed,
        at,
        feet,
        hops,
        leaping,
    });
    let origin = *world.resource::<RenderOrigin>();
    let drawn = origin.world_point(shown, actor::foot_height(world, seen, shown));
    let body = capsule.map(|capsule| BodySpan {
        foot: drawn,
        top: drawn + Vec3::Y * capsule.height.0 as f32,
        girth: capsule.radius.0 as f32,
    });
    world
        .resource_mut::<FollowedBody>()
        .set_if_neq(FollowedBody(body));
    world
        .resource_mut::<CameraRig>()
        .look_at(&origin, at, feet + FOCUS_HEIGHT);
}

/// Covers the world for as long as a cut is still clearing, darkest at the cut.
fn clear_view(world: &mut World) {
    let dt = Seconds(world.resource::<Time>().delta_secs());
    let mut fade = world.resource_mut::<ViewFade>();
    if fade.0.0 <= 0.0 {
        return;
    }
    let covered = (fade.0.0 / FADE.0).clamp(0.0, 1.0);
    fade.0 = Seconds((fade.0.0 - dt.0).max(0.0));
    let Some(gui) = gui::context(world) else {
        return;
    };
    gui::world_area(world, "view fade")
        .fixed_pos(egui::Pos2::ZERO)
        .show(&gui, |ui| {
            let cover = egui::Color32::from_black_alpha((covered * 255.0) as u8);
            ui.painter().rect_filled(gui.content_rect(), 0.0, cover);
        });
}

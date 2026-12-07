use std::time::{Duration, Instant};

use ui::egui;
use ui::float;

use bevy::diagnostic::FrameCount;
use bevy::prelude::*;
use bevy_egui::EguiPrimaryContextPass;
use ui::dusk;
use ui::face::TextRole;
use ui::ink::Ground;

use super::ClientScreen;
use crate::core::audio::playback::Listener;
use crate::core::audio::soundscape::{Soundscape, SoundscapeZone};
use crate::core::content::Content;
use crate::core::gui::{self, Band};
use crate::core::interpolate::{Jumps, RenderValueSystems};
use crate::core::math::Pos;
use crate::core::render::camera::CameraRigSystems;
use crate::core::render::transition::{
    self, ActiveTransition, ScreenTransitionPhase, WorldViewSystems,
};
use crate::core::render::world::on_its_way;
use crate::core::text::{self, LineText, TextLook};
use crate::core::time;
use crate::core::timeline;
use crate::core::units::{Meters, Radians, Seconds};
use crate::systems::actor::Actor;
use crate::systems::area::ground_sound::{self, GroundHeard};
use crate::systems::area::rain::{self, FallHeard};
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::sky::SkyNow;
use crate::systems::area::{self, AreaId, AreaTag, scenery};
use crate::systems::area_map;
use crate::systems::identity::GlobalId;
use crate::systems::input::map::InputAction;
use crate::systems::input::scope;
use crate::systems::messages;
use crate::systems::movement::{Position, RenderPosition};
use crate::systems::player::session::{self, MyCharacter};
use crate::systems::player::{ARRIVAL_PATIENCE, AreaDrawn};

pub struct AreaScreenPlugin;

impl Plugin for AreaScreenPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AreaCrossing>()
            .add_systems(
                Update,
                (
                    carry_view_across
                        .after(RenderValueSystems)
                        .before(CameraRigSystems),
                    play_area_soundscape.in_set(WorldViewSystems),
                )
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(
                EguiPrimaryContextPass,
                death_notice
                    .in_set(Band::Notices)
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(OnEnter(ClientScreen::Area), restart_patience)
            .add_systems(OnExit(ClientScreen::Area), (silence_soundscape, leave_area));
    }
}

#[derive(Resource, Default, Clone, Copy)]
struct AreaCrossing {
    last_seen: Option<Pose>,
    held: Option<Held>,
    /// The frame the view came to show whole the place it was last put down in: uncovered, with
    /// nothing it waits on left. None from when it is held until then.
    shown_whole: Option<u32>,
}

#[derive(Clone, Copy)]
struct Pose {
    character: GlobalId,
    at: Pos<Meters>,
    heading: Radians,
    area: AreaId,
    jumps: Jumps,
}

#[derive(Clone, Copy)]
struct Held {
    since: Seconds,
    pose: Pose,
    /// The first frame that draws a newly shown area is a long one. The view is revealed only
    /// after it, so that frame passes under the full cover.
    rendered: bool,
    /// How long each of [`WAITS`] has kept the view covered, as of `waited_until`.
    waited: [Seconds; WAITS.len()],
    waited_until: Seconds,
}

/// What a held view waits on before it is uncovered: the cover drawn over it, the area shown,
/// each part of its scenery standing and drawn (of the far field what the view shows: the rest
/// of it stands up behind the view), each thing the world draws with made, and the area's map.
/// A kind of prop whose impostor is still baking draws as its model meanwhile, so the bake is
/// not waited on.
const WAITS: [&str; 16] = [
    "the cover",
    "the area shown",
    "ground",
    "props",
    "copies",
    "the far field",
    "canopy",
    "grass",
    "the scenery drawn",
    "ground pictures",
    "skins",
    "pipelines",
    "a draw left out",
    "models",
    "textures",
    "the map",
];

/// The frame the view came to show whole the place it was last put down in, uncovered with
/// nothing it waits on left: none while it has yet to.
pub fn shown_whole(world: &World) -> Option<u32> {
    world.get_resource::<AreaCrossing>()?.shown_whole
}

/// The view is revealed when no crossing is held under the veil and no transition plays over it.
pub fn settled(world: &World) -> bool {
    world.resource::<AreaCrossing>().held.is_none()
        && world.resource::<ActiveTransition>().phase() == ScreenTransitionPhase::Idle
}

pub fn carry_view_across(world: &mut World) {
    let now = time::uptime(world);
    let frame = world.resource::<FrameCount>().0;
    let AreaCrossing {
        last_seen,
        held,
        mut shown_whole,
    } = *world.resource::<AreaCrossing>();
    let (last_seen, held) = match session::me(world) {
        Some(character) => match (pose_of(world, character), held, last_seen) {
            (None, _, _) => (last_seen, held),
            (Some(pose), None, Some(seen)) if seen.left_for(&pose) => {
                transition::freeze(world, seen.at, seen.heading);
                (Some(pose), Some(Held::new(now, seen)))
            }
            (Some(pose), None, Some(seen)) if seen.character == pose.character => {
                // A view uncovered when its patience ran out shows the place whole later.
                if shown_whole.is_none() && !waits(world, pose.area).contains(&true) {
                    shown_whole = Some(frame);
                }
                (Some(pose), None)
            }
            (Some(pose), None, seen) => {
                match seen {
                    Some(seen) => transition::freeze(world, seen.at, seen.heading),
                    None => transition::cover_unseen(world, pose.at),
                }
                (Some(pose), Some(Held::new(now, pose)))
            }
            (Some(pose), Some(held), _) => {
                let waits = waits(world, pose.area);
                let held = held.waited(waits, now);
                let drawable = !waits.contains(&true);
                if now - held.since > ARRIVAL_PATIENCE || (drawable && held.rendered) {
                    held.tell(now);
                    reveal(world, pose);
                    shown_whole = drawable.then_some(frame);
                    (Some(pose), None)
                } else {
                    (
                        Some(pose),
                        Some(Held {
                            rendered: drawable,
                            ..held
                        }),
                    )
                }
            }
        },
        None => match (held, last_seen) {
            (Some(held), _) if now - held.since > ARRIVAL_PATIENCE => {
                transition::reveal(world, held.pose.at);
                (None, None)
            }
            (None, Some(pose)) if session::my_id(world).is_some() => {
                transition::freeze(world, pose.at, pose.heading);
                (None, Some(Held::new(now, pose)))
            }
            _ => (None, held),
        },
    };
    *world.resource_mut::<AreaCrossing>() = AreaCrossing {
        last_seen,
        held,
        shown_whole: shown_whole.filter(|_| held.is_none()),
    };
}

fn reveal(world: &mut World, pose: Pose) {
    transition::reveal(world, pose.at);
    world.write_message(AreaDrawn);
}

fn restart_patience(world: &mut World) {
    let now = time::uptime(world);
    if let Some(held) = world.resource_mut::<AreaCrossing>().held.as_mut() {
        held.since = now;
    }
}

impl Pose {
    /// Whether the character went from here to `next` other than on foot: into another area, or
    /// by a jump within its own. The new surroundings then stand nowhere on the view, and are
    /// first shown from under a transition.
    fn left_for(&self, next: &Pose) -> bool {
        self.area != next.area || (self.character == next.character && self.jumps != next.jumps)
    }
}

impl Held {
    fn new(since: Seconds, pose: Pose) -> Held {
        Held {
            since,
            pose,
            rendered: false,
            waited: [Seconds(0.0); WAITS.len()],
            waited_until: since,
        }
    }

    /// Counts the time since it was last told against each of `waits` the view still waits on.
    fn waited(mut self, waits: [bool; WAITS.len()], now: Seconds) -> Held {
        let passed = now - self.waited_until;
        for (waited, _) in self
            .waited
            .iter_mut()
            .zip(waits)
            .filter(|(_, waits)| *waits)
        {
            *waited += passed;
        }
        self.waited_until = now;
        self
    }

    /// Notes on the timeline how long the view was held, and how long for each thing it waited on.
    fn tell(&self, now: Seconds) {
        let held = Duration::from_secs_f64(f64::from((now - self.since).0).max(0.0));
        let Some(began) = Instant::now().checked_sub(held) else {
            return;
        };
        timeline::note("arrival: view held".to_owned(), began, held);
        for (name, waited) in WAITS.iter().zip(self.waited) {
            if waited.0 > 0.0 {
                let waited = Duration::from_secs_f64(f64::from(waited.0));
                timeline::note(format!("arrival: waited on {name}"), began, waited);
            }
        }
    }
}

/// Which of [`WAITS`] the view of `area` still waits on.
fn waits(world: &mut World, area: AreaId) -> [bool; WAITS.len()] {
    let coming = on_its_way(world);
    let short = scenery::shortfalls(world);
    [
        world.resource::<ActiveTransition>().phase() == ScreenTransitionPhase::Out,
        area::render::shown(world) != Some(area),
        short.ground.any(),
        short.props.any(),
        short.copies.any(),
        short.far.seen(),
        short.canopy.seen(),
        short.grass.any(),
        scenery::view_standing(world),
        coming.pictures > 0,
        coming.skins > 0,
        coming.compiling > 0,
        coming.left_out,
        coming.models > 0,
        coming.textures > 0,
        !area_map::ready_for(world, area),
    ]
}

fn pose_of(world: &World, character: Entity) -> Option<Pose> {
    let entity = world.get_entity(character).ok()?;
    Some(Pose {
        character: *entity.get::<GlobalId>()?,
        at: entity.get::<RenderPosition>()?.0,
        heading: entity.get::<Actor>()?.facing,
        area: entity.get::<AreaTag>()?.area,
        jumps: entity.get::<Position>()?.jumps,
    })
}

/// Leaving the area scene keeps the last view under the veil, so a lost connection or a content
/// deploy shows the loading and reconnect cards over a frozen world and reveals the next one from
/// where the character lands.
fn leave_area(world: &mut World) {
    let now = time::uptime(world);
    let AreaCrossing {
        last_seen, held, ..
    } = *world.resource::<AreaCrossing>();
    let held = match (last_seen, held) {
        (Some(pose), None) => {
            transition::freeze(world, pose.at, pose.heading);
            Some(Held::new(now, pose))
        }
        (Some(_), Some(held)) => Some(held),
        (None, _) => {
            transition::abort(world);
            None
        }
    };
    *world.resource_mut::<AreaCrossing>() = AreaCrossing {
        last_seen: None,
        held,
        shown_whole: None,
    };
}

/// Sounds the area the player's character stands in: its soundscape's zones, its rain and its
/// snow as hard as the listener hears them fall, and the ground round the listener.
fn play_area_soundscape(
    viewpoint: Res<MyCharacter>,
    areas: Query<&AreaTag>,
    content: Res<Content>,
    (heard, listener): (Option<Res<FallHeard>>, Res<Listener>),
    sky: Option<Res<SkyNow>>,
    mut ground: Local<Option<GroundHeardAt>>,
    mut soundscape: ResMut<Soundscape>,
) {
    let Some(area_id) = viewpoint
        .0
        .and_then(|seen| areas.get(seen).ok())
        .map(|tag| tag.area)
    else {
        return;
    };
    let area = area::load(&content, area_id);
    let share = |when: Option<&SkyCondition>| sky.as_ref().map_or(1.0, |now| now.share(when));
    let mut zones: Vec<SoundscapeZone> = area
        .soundscapes
        .iter()
        .map(|soundscape| soundscape.zone(share))
        .collect();
    zones.extend(rain::fall_zones(
        area,
        heard.map_or(FallHeard::default(), |heard| *heard),
    ));
    if let Some(at) = listener.0 {
        let cell = (at.x.floor(), at.y.floor());
        let held = ground
            .as_ref()
            .is_some_and(|held| held.area == area_id && held.cell == cell);
        if !held {
            *ground = Some(GroundHeardAt {
                area: area_id,
                cell,
                heard: ground_sound::ground_heard(area, &content, at),
            });
        }
    }
    if let Some(held) = ground.as_ref().filter(|held| held.area == area_id) {
        zones.extend(ground_sound::ground_zones(area, &content, &held.heard));
    }
    if soundscape.0 != zones {
        soundscape.0 = zones;
    }
}

/// The ground heard round the listener, worked out again as the listener steps into another of
/// the ground's metre cells.
struct GroundHeardAt {
    area: AreaId,
    cell: (f64, f64),
    heard: GroundHeard,
}

fn silence_soundscape(mut soundscape: ResMut<Soundscape>) {
    soundscape.0.clear();
}

fn death_notice(world: &mut World) {
    let Some(gui) = gui::context(world) else {
        return;
    };
    if !session::is_dead(world) {
        return;
    }
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).screen;
    let line = if scope::reads(world, InputAction::Respawn) {
        words.died_keyed(InputAction::Respawn)
    } else {
        LineText::plain(words.died())
    }
    .styled(&content);
    let area = egui::Area::new(egui::Id::new("death"))
        .order(Band::Notices.order())
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .interactable(false);
    float::anchored(&gui, area, |ui| {
        dusk::frame().show(ui, |ui| {
            let look = TextLook::new(TextRole::Body.size(), dusk::TEXT).on(Ground::Dusk);
            text::show(ui, world, &line, look, None);
        });
    });
}

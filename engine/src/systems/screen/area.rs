use std::sync::Arc;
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
use super::cover::{self, ViewWait};
use crate::core::audio::playback::Listener;
use crate::core::audio::soundscape::Soundscape;
use crate::core::content::Content;
use crate::core::gui::{self, Band};
use crate::core::interpolate::{Jumps, RenderValueSystems};
use crate::core::math::Pos;
use crate::core::render::camera::CameraRigSystems;
use crate::core::render::transition::{
    self, ActiveTransition, ScreenTransitionPhase, WorldViewSystems,
};
use crate::core::text::{self, LineText, TextLook};
use crate::core::time;
use crate::core::timeline;
use crate::core::units::{Meters, Radians, Seconds};
use crate::systems::actor::Actor;
use crate::systems::area::rain::{self, FallHeard};
use crate::systems::area::render::SoundingObject;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::sky::SkyNow;
use crate::systems::area::soundscape::{HEARD_ALIKE, HeardAround, prop_zone};
use crate::systems::area::{self, Area, AreaId, AreaTag};
use crate::systems::identity::GlobalId;
use crate::systems::input::map::InputAction;
use crate::systems::input::scope;
use crate::systems::messages;
use crate::systems::movement::{Position, RenderPosition};
use crate::systems::player::AreaDrawn;
use crate::systems::player::session::{self, MyCharacter};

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
            .add_systems(OnExit(ClientScreen::Area), (silence_soundscape, leave_area));
    }
}

#[derive(Resource, Default, Clone)]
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

#[derive(Clone)]
struct Held {
    since: Seconds,
    /// The first frame that draws a newly shown area is a long one. The view is revealed only
    /// after it, so that frame passes under the full cover.
    rendered: bool,
    /// How long each thing it waited on, by its name, has kept the view covered, as of
    /// `waited_until`, the first waited on first.
    waited: Vec<(&'static str, Seconds)>,
    waited_until: Seconds,
}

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
    } = world.resource::<AreaCrossing>().clone();
    let (last_seen, held) = match session::me(world) {
        Some(character) => match (pose_of(world, character), held, last_seen) {
            (None, held, _) => (last_seen, held),
            (Some(pose), None, Some(seen)) if seen.left_for(&pose) => {
                transition::freeze(world, seen.at, seen.heading);
                (Some(pose), Some(Held::new(now)))
            }
            (Some(pose), None, Some(seen)) if seen.character == pose.character => {
                (Some(pose), None)
            }
            (Some(pose), None, seen) => {
                match seen {
                    Some(seen) => transition::freeze(world, seen.at, seen.heading),
                    None => transition::cover_unseen(world, pose.at),
                }
                (Some(pose), Some(Held::new(now)))
            }
            (Some(pose), Some(held), _) => {
                let waits = cover::view_waits(world, pose.area);
                cover::await_view(world, pose.area, &waits);
                let held = held.waited(&waits, now);
                let drawable = waits.is_empty();
                if drawable && held.rendered {
                    held.tell(now);
                    reveal(world, pose);
                    shown_whole = Some(frame);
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
            (None, Some(pose)) if session::my_id(world).is_some() => {
                transition::freeze(world, pose.at, pose.heading);
                (None, Some(Held::new(now)))
            }
            (held, _) => (None, held),
        },
    };
    let settled = held.is_none();
    *world.resource_mut::<AreaCrossing>() = AreaCrossing {
        last_seen,
        held,
        shown_whole: shown_whole.filter(|_| settled),
    };
}

fn reveal(world: &mut World, pose: Pose) {
    transition::reveal(world, pose.at);
    world.write_message(AreaDrawn);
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
    fn new(since: Seconds) -> Held {
        Held {
            since,
            rendered: false,
            waited: Vec::new(),
            waited_until: since,
        }
    }

    /// Counts the time since it was last told against each of `waits` the view still waits on.
    fn waited(mut self, waits: &[ViewWait], now: Seconds) -> Held {
        let passed = now - self.waited_until;
        for wait in waits {
            let name = wait.name();
            match self.waited.iter_mut().find(|(waited, _)| *waited == name) {
                Some((_, waited)) => *waited += passed,
                None => self.waited.push((name, passed)),
            }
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
        for &(name, waited) in &self.waited {
            if waited.0 > 0.0 {
                let waited = Duration::from_secs_f64(f64::from(waited.0));
                timeline::note(format!("arrival: waited on {name}"), began, waited);
            }
        }
    }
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
    } = world.resource::<AreaCrossing>().clone();
    let held = match (last_seen, held) {
        (Some(pose), None) => {
            transition::freeze(world, pose.at, pose.heading);
            Some(Held::new(now))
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

/// Sounds the area the player's character stands in: what its regions, its props, its liquids
/// and its ground sound like round the listener, and its rain and its snow as hard as the
/// listener hears them fall.
fn play_area_soundscape(
    viewpoint: Res<MyCharacter>,
    areas: Query<&AreaTag>,
    content: Res<Content>,
    (heard, listener): (Option<Res<FallHeard>>, Res<Listener>),
    (sky, sounding): (Option<Res<SkyNow>>, Query<&SoundingObject>),
    mut around: Local<Option<HeardAt>>,
    mut soundscape: ResMut<Soundscape>,
) {
    let Some(area_id) = viewpoint
        .0
        .and_then(|seen| areas.get(seen).ok())
        .map(|tag| tag.area)
    else {
        return;
    };
    let area = area::shared(&content, area_id);
    let share = |when: Option<&SkyCondition>| sky.as_ref().map_or(1.0, |now| now.share(when));
    if let Some(at) = listener.0 {
        let cell = |at: f64| (at / HEARD_ALIKE.0).floor();
        let cell = (cell(at.x), cell(at.y));
        let held = around
            .as_ref()
            .is_some_and(|held| held.known && Arc::ptr_eq(&held.area, area) && held.cell == cell);
        if !held {
            let heard = HeardAround::of(area, &content, at);
            *around = Some(HeardAt {
                area: area.clone(),
                cell,
                heard,
                known: !area.missed_any(),
            });
        }
    }
    let nothing = HeardAround::default();
    let heard_around = (around.as_ref())
        .filter(|held| Arc::ptr_eq(&held.area, area))
        .map_or(&nothing, |held| &held.heard);
    let mut zones = area::soundscape::zones(area, &content, heard_around, share);
    let objects = sounding.iter();
    zones.extend(objects.filter_map(|object| prop_zone(&content, &object.0, share)));
    zones.extend(rain::fall_zones(
        area,
        heard.map_or(FallHeard::default(), |heard| *heard),
    ));
    if soundscape.0 != zones {
        soundscape.0 = zones;
    }
}

/// What is heard round the listener, worked out again as the listener steps into another cell of
/// the ground, and until all the ground asked about is known.
struct HeardAt {
    area: Arc<Area>,
    cell: (f64, f64),
    known: bool,
    heard: HeardAround,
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

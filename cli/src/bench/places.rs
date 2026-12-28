//! Places of a game the benches play at when the game names none itself: where its warps lead,
//! and open ground a walk away.

use engine::core::content::Content;
use engine::core::ground::TILE_SIDE;
use engine::core::math::{Pos, Rect};
use engine::core::render::transition::ScreenTransitionPhase;
use engine::core::script::{OwnerRow, Scripts};
use engine::core::units::{HourOfDay, MeterPos, Meters};
use engine::core::work::{NoFrames, wait_for};
use engine::systems::actor::BodyId;
use engine::systems::area;
use engine::systems::area::sky::{Sky, SkyNow};
use engine::systems::area::{LaidModule, Place};
use engine::systems::interact::Interactive;
use engine::systems::mount::{self, Travels};
use engine::systems::movement::WalkLimits;
use engine::systems::probe::ProbeSnapshot;
use engine::systems::sleep;
use engine::systems::staging::Staging;

use super::playtest::Playtest;

/// Where the player stands once the client shows it in the world.
pub fn settled_in_world(me: &mut Playtest) -> Place {
    let seen = me.wait_until("the player in the world", |snapshot| {
        snapshot.sight.me.is_some() && snapshot.transition == ScreenTransitionPhase::Idle
    });
    Place::ground(
        seen.sight.area.expect("the player is in an area"),
        seen.sight.me.expect("the player").at,
    )
}

/// Where the first warp out of `home` into another area leads.
pub fn away_from(content: &Content, home: Place) -> Option<Place> {
    warps_from(content, home.area).find(|to| to.area != home.area)
}

/// How far from a staged place the player may stand and still count as put there: the server puts
/// them beside it when someone else rests there.
pub const PUT_DOWN_WITHIN: Meters = Meters(10.0);

/// Whether the player stands at `place` and the view has come to show it whole since they were
/// put there: a place far off in the area they were already in is put down under a cover just as
/// one in another area is, and until the view shows it, what the view stands is the place left.
pub fn arrived(snapshot: &ProbeSnapshot, place: Place) -> bool {
    snapshot.sight.area == Some(place.area)
        && snapshot
            .sight
            .me
            .as_ref()
            .is_some_and(|me| me.at.distance(place.at) <= PUT_DOWN_WITHIN)
        && snapshot.transition == ScreenTransitionPhase::Idle
        && snapshot.shown_whole.is_some()
}

pub fn staged(me: &Playtest, staging: Staging) {
    me.stage(&staging)
        .unwrap_or_else(|problem| panic!("the server didn't stage {staging:?}: {problem}"));
}

/// Where the warps out of `from` lead.
pub fn warps_from(content: &Content, from: area::AreaId) -> impl Iterator<Item = Place> + '_ {
    let warps = area::warps(content, from).into_iter();
    warps.map(|(_, warp)| warp.to)
}

/// The legs of a walk from `from` to `to` along a short walk there, each no longer than the
/// ground the server keeps awake past a player, nor than the game lets a walk be headed: a long
/// walk is asked for a leg at a time, as a player clicks ahead. Just `to` where no walk leads
/// there.
pub fn legs(content: &Content, from: Place, to: Pos<Meters>) -> Vec<Pos<Meters>> {
    let limits = WalkLimits::of(content);
    let leg = Meters(
        sleep::awake_reach(content)
            .0
            .min(limits.destination_radius.0),
    );
    let waits = NoFrames::default();
    let ground = area::load(content, from.area).whole(waits.off()).walk();
    let Some(corners) = ground.route_within(from.at, to, around(from.at, to)) else {
        return vec![to];
    };
    let mut legs = Vec::new();
    let mut last = from.at;
    let mut since_leg = 0.0;
    for corner in corners {
        let mut at = last;
        while at != corner {
            let left = at.distance(corner).0;
            let room = leg.0 - since_leg;
            if left <= room {
                since_leg += left;
                at = corner;
            } else {
                at = at.toward(corner, Meters(room));
                legs.push(ground.nearest(at).unwrap_or(at));
                since_leg = 0.0;
            }
        }
        last = corner;
    }
    if legs.last() != Some(&to) {
        legs.push(to);
    }
    legs
}

/// Open ground a few steps from the first warp out of `area`, where a walk into it starts.
pub fn beside_warp(content: &Content, area: area::AreaId) -> Option<Place> {
    let (_, warp) = area::warps(content, area).into_iter().next()?;
    let middle = warp.shape.center();
    let waits = NoFrames::default();
    let ground = area::load(content, area).whole(waits.off()).walk();
    let at = (0..8).find_map(|step| {
        let angle = step as f64 * std::f64::consts::FRAC_PI_4;
        let beside = Pos::new(
            middle.x + angle.cos() * WARP_REACH,
            middle.y + angle.sin() * WARP_REACH,
        );
        ground.walkable(beside).then_some(beside)
    })?;
    Some(Place::ground(area, at))
}

/// How far from a warp a walk into it starts.
const WARP_REACH: f64 = 12.0;

/// The ground a walk between `from` and `to` is looked for on: as far round them as a tile is
/// wide.
fn around(from: Pos<Meters>, to: Pos<Meters>) -> Rect<Meters> {
    Rect::from_points([from, to]).inflate(TILE_SIDE.0, TILE_SIDE.0)
}

/// Open ground a walk from `from` reaches, as far off as the first of `distances` that has some,
/// in the first of eight directions round from east that does.
pub fn walkable_toward(
    content: &Content,
    from: Place,
    distances: &[Meters],
) -> Option<Pos<Meters>> {
    let waits = NoFrames::default();
    let ground = area::load(content, from.area).whole(waits.off()).walk();
    let start = ground.nearest(from.at)?;
    distances.iter().find_map(|distance| {
        (0..8).find_map(|step| {
            let angle = step as f64 * std::f64::consts::FRAC_PI_4;
            let to = Pos::new(
                start.x + angle.cos() * distance.0,
                start.y + angle.sin() * distance.0,
            );
            (ground.walkable(to) && ground.connects_within(start, to, around(start, to)))
                .then_some(to)
        })
    })
}

/// The highest of the places `area` authors that a player stands on, where the view takes in the
/// most land: of the spots its modules are placed at, the highest whose nearest walkable ground
/// lies close by, each spot's height read no finer than that.
pub fn lookout(content: &Content, area: area::AreaId) -> Option<Place> {
    let loaded = area::load(content, area);
    let waits = NoFrames::default();
    let walk = loaded.whole(waits.off()).walk();
    let spots = authored_spots(content, area).into_iter();
    let mut candidates: Vec<(Meters, Pos<Meters>)> = wait_for(|off| {
        let heights = loaded.heights.whole(off);
        let lies = |at| (heights.height_at_spacing(at, LOOKOUT_REACH), at);
        spots.map(lies).collect()
    });
    candidates.sort_by(|a, b| b.0.0.total_cmp(&a.0.0));
    candidates
        .into_iter()
        .take(LOOKOUT_TRIES)
        .find_map(|(_, at)| {
            let ground = walk.nearest(at)?;
            (ground.distance(at) <= LOOKOUT_REACH).then_some(Place::ground(area, ground))
        })
}

/// Walkable ground at places `area` authors, spread as far apart as they lie: from the first
/// spot, each next the spot farthest from those already taken, so a journey through them crosses
/// everything the area places, however far apart.
pub fn journey(content: &Content, area: area::AreaId) -> Vec<Place> {
    let loaded = area::load(content, area);
    let waits = NoFrames::default();
    let walk = loaded.whole(waits.off()).walk();
    let spots = authored_spots(content, area);
    let mut taken: Vec<Pos<Meters>> = spots.first().into_iter().copied().collect();
    while taken.len() < JOURNEY_PLACES.min(spots.len()) {
        let next = spots
            .iter()
            .copied()
            .max_by(|a, b| {
                let nearest = |at: Pos<Meters>| {
                    taken
                        .iter()
                        .map(|&was| at.distance(was).0)
                        .fold(f64::INFINITY, f64::min)
                };
                nearest(*a).total_cmp(&nearest(*b))
            })
            .expect("a spot left");
        taken.push(next);
    }
    taken
        .into_iter()
        .filter_map(|at| {
            let ground = walk.nearest(at)?;
            Some(Place::ground(area, ground))
        })
        .collect()
}

/// How many places a journey passes through.
const JOURNEY_PLACES: usize = 16;

/// A walk from `from` past the lights that shine in its area at `hour`: from each of the places
/// they stand at that a short walk reaches on to the nearest left, as far round as [`LIT_PLACES`]
/// of them.
pub fn past_the_lights(content: &Content, from: Place, hour: HourOfDay) -> Vec<Pos<Meters>> {
    let waits = NoFrames::default();
    let ground = area::load(content, from.area).whole(waits.off()).walk();
    let mut lit = lit_places(content, from.area, hour);
    let mut walk = Vec::new();
    let mut at = from.at;
    while walk.len() < LIT_PLACES && !lit.is_empty() {
        lit.sort_by(|a, b| at.distance(*b).0.total_cmp(&at.distance(*a).0));
        let Some(next) = lit.pop() else {
            break;
        };
        if ground.connects_within(at, next, around(at, next)) {
            walk.push(next);
            at = next;
        }
    }
    walk
}

/// How many lit places a walk by night goes past.
const LIT_PLACES: usize = 8;

/// The place nearest `to` a light of its area shines at, at `hour`.
pub fn nearest_light(content: &Content, to: Place, hour: HourOfDay) -> Option<Place> {
    lit_places(content, to.area, hour)
        .into_iter()
        .min_by(|a, b| to.at.distance(*a).0.total_cmp(&to.at.distance(*b).0))
        .map(|at| Place::ground(to.area, at))
}

/// The walkable ground by each light that shines in `area` at `hour`.
fn lit_places(content: &Content, area: area::AreaId, hour: HourOfDay) -> Vec<Pos<Meters>> {
    let waits = NoFrames::default();
    let ground = area::load(content, area).whole(waits.off()).walk();
    let sky = Sky {
        hour: Some(hour),
        ..Sky::default()
    };
    let now = SkyNow::under(content, sky);
    area::modules(content, area)
        .filter_map(|module| match module {
            LaidModule::Prop(prop) => {
                let light = prop.prop.get(content).light.as_ref()?;
                Some((prop.at, light.when.as_ref()))
            }
            LaidModule::Light(light) => Some((light.at, light.when.as_ref())),
            _ => None,
        })
        .filter(|(_, when)| now.share(*when) > 0.0)
        .filter_map(|(at, _)| ground.nearest(at))
        .collect()
}

/// Where the modules `area` authors stand on its ground: each placed thing's spot, a shape's middle.
fn authored_spots(content: &Content, area: area::AreaId) -> Vec<Pos<Meters>> {
    area::modules(content, area)
        .filter_map(|module| match module {
            LaidModule::Object(object) => Some(object.shape.center()),
            LaidModule::Prop(prop) => Some(prop.at),
            LaidModule::Light(light) => Some(light.at),
            LaidModule::Resident(resident) => Some(resident.at),
            LaidModule::Spawner(_) => module.anchor(),
            _ => None,
        })
        .collect()
}

/// Walkable ground where `area` has those who talk with a player live, and where it has everything
/// else that lives in it, in the order its scene lists them.
pub fn homes(content: &Content, area: area::AreaId) -> (Vec<Place>, Vec<Place>) {
    let waits = NoFrames::default();
    let ground = area::load(content, area).whole(waits.off()).walk();
    let scripts = content.built::<Scripts>();
    let talks = |npc| Interactive::of(content, scripts.of(OwnerRow::of_row(npc))).is_some();
    let (mut people, mut wild) = (Vec::new(), Vec::new());
    for module in area::modules(content, area) {
        let (at, homes) = match module {
            LaidModule::Resident(resident) if talks(resident.npc) => {
                (Some(resident.at), &mut people)
            }
            LaidModule::Resident(resident) => (Some(resident.at), &mut wild),
            LaidModule::Population(_) => (module.anchor(), &mut wild),
            LaidModule::Spawner(_) => (module.anchor(), &mut wild),
            _ => continue,
        };
        homes.extend(
            at.and_then(|at| ground.nearest(at))
                .map(|at| Place::ground(area, at)),
        );
    }
    (people, wild)
}

/// The first of the game's mounts that travels as `kind` does.
pub fn mount_travelling(content: &Content, kind: fn(&Travels) -> bool) -> Option<BodyId> {
    mount::mounts(content)
        .find(|(_, mount)| kind(&mount.travels))
        .map(|(id, _)| id)
}

/// How far from a spot its area authors a lookout may stand, and how many of the highest spots are
/// tried before giving up.
const LOOKOUT_REACH: Meters = Meters(100.0);
const LOOKOUT_TRIES: usize = 64;

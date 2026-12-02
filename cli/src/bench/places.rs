//! Places of a game the benches play at when the game names none itself: where its warps lead,
//! and open ground a walk away.

use engine::core::content::Content;
use engine::core::ground::{TILE_SIDE, TileKey};
use engine::core::math::{Pos, Rect};
use engine::core::render::transition::ScreenTransitionPhase;
use engine::core::script::OwnerRow;
use engine::core::script::Scripts;
use engine::core::units::{MeterPos, Meters};
use engine::systems::area;
use engine::systems::area::Place;
use engine::systems::area::Warps;
use engine::systems::mount::{MountDef, MountId, Travels};
use engine::systems::probe::ProbeSnapshot;
use engine::systems::sleep;
use engine::systems::staging::Staging;

use super::playtest::Playtest;

/// Where the player stands once the client shows it in the world.
pub fn settled_in_world(me: &mut Playtest) -> Place {
    let seen = me.wait_until("the player in the world", |snapshot| {
        snapshot.sight.me.is_some() && snapshot.transition == ScreenTransitionPhase::Idle
    });
    Place {
        area: seen.sight.area.expect("the player is in an area"),
        at: seen.sight.me.expect("the player").at,
    }
}

/// Where the first warp out of `home` into another area leads.
pub fn away_from(content: &Content, home: Place) -> Option<Place> {
    warps_from(content, home.area).find(|to| to.area != home.area)
}

pub fn arrived(snapshot: &ProbeSnapshot, place: Place) -> bool {
    snapshot.sight.area == Some(place.area)
        && snapshot.sight.me.is_some()
        && snapshot.transition == ScreenTransitionPhase::Idle
}

pub fn staged(me: &Playtest, staging: Staging) {
    me.stage(&staging)
        .unwrap_or_else(|problem| panic!("the server didn't stage {staging:?}: {problem}"));
}

/// Where the warps out of `from` lead.
pub fn warps_from(content: &Content, from: area::AreaId) -> impl Iterator<Item = Place> + '_ {
    let scripts = content.built::<Scripts>();
    area::warp_objects(content, from)
        .into_iter()
        .flat_map(move |(index, _)| scripts.may_do(OwnerRow::of_object(from, index)).reaches)
        .filter_map(|reach| reach.downcast_ref::<Warps>().map(|warps| warps.0))
}

/// The legs of a walk from `from` to `to` along the shortest walk there, each no longer than the
/// ground the server holds past a player, since a walk is routed only over held ground: a long
/// walk is asked for a leg at a time, as a player clicks ahead. Just `to` where no walk leads
/// there.
pub fn legs(content: &Content, from: Place, to: Pos<Meters>) -> Vec<Pos<Meters>> {
    let leg = sleep::awake_reach(content);
    let area = area::load(content, from.area);
    let around = Rect::from_points([from.at, to]).inflate(TILE_SIDE.0, TILE_SIDE.0);
    let _held = area.hold(area.ground_size().tiles_within(around));
    let mesh = area.mesh();
    let Some(corners) = mesh.route(from.at, to) else {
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
                legs.push(mesh.nearest(at).unwrap_or(at));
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
    let (_, warp) = area::warp_objects(content, area).into_iter().next()?;
    let middle = warp.shape.center();
    let loaded = area::load(content, area);
    let _held = loaded.hold(loaded.tiles_around(middle, Meters(WARP_REACH)));
    let mesh = loaded.mesh();
    let at = (0..8).find_map(|step| {
        let angle = step as f64 * std::f64::consts::FRAC_PI_4;
        let beside = Pos::new(
            middle.x + angle.cos() * WARP_REACH,
            middle.y + angle.sin() * WARP_REACH,
        );
        mesh.walkable(beside).then_some(beside)
    })?;
    Some(Place { area, at })
}

/// How far from a warp a walk into it starts.
const WARP_REACH: f64 = 12.0;

/// Open ground a walk from `from` reaches, as far off as the first of `distances` that has some,
/// in the first of eight directions round from east that does.
pub fn walkable_toward(
    content: &Content,
    from: Place,
    distances: &[Meters],
) -> Option<Pos<Meters>> {
    let area = area::load(content, from.area);
    let farthest = distances
        .iter()
        .map(|distance| distance.0)
        .fold(0.0, f64::max);
    let _held = area.hold(area.tiles_around(from.at, Meters(farthest)));
    let mesh = area.mesh();
    let start = mesh.nearest(from.at)?;
    distances.iter().find_map(|distance| {
        (0..8).find_map(|step| {
            let angle = step as f64 * std::f64::consts::FRAC_PI_4;
            let to = Pos::new(
                start.x + angle.cos() * distance.0,
                start.y + angle.sin() * distance.0,
            );
            (mesh.walkable(to) && mesh.connects(start, to)).then_some(to)
        })
    })
}

/// The highest ground of `area` a player stands on, where the view takes in the most land: of
/// the highest samples of the coarsest level of its heights, the first whose peak, found down
/// through every finer level, has walkable ground close by.
pub fn lookout(content: &Content, area: area::AreaId) -> Option<Place> {
    let loaded = area::load(content, area);
    let bounds = loaded.ground_size().bounds();
    let top = loaded.heights.top();
    let spacing = TileKey::spacing(top).0;
    let count = |side: f64| (side / spacing).ceil() as u32 + 1;
    let (columns, rows) = (count(bounds.size.width), count(bounds.size.height));
    let heights = loaded.heights.block_at(top, (0, 0), columns, rows);
    let mut candidates: Vec<(Meters, (i64, i64))> = heights
        .iter()
        .enumerate()
        .map(|(index, height)| {
            let (column, row) = (index as u32 % columns, index as u32 / columns);
            (height.meters(), (i64::from(column), i64::from(row)))
        })
        .collect();
    candidates.sort_by(|a, b| b.0.0.total_cmp(&a.0.0));
    candidates
        .into_iter()
        .take(LOOKOUT_TRIES)
        .find_map(|(_, sample)| {
            let peak = peak_below(loaded, top, sample);
            let at = Pos::new(peak.x.min(bounds.max_x()), peak.y.min(bounds.max_y()));
            let _held = loaded.hold(loaded.tiles_around(at, LOOKOUT_REACH));
            let ground = loaded.mesh().nearest(at)?;
            (ground.distance(at) <= LOOKOUT_REACH).then_some(Place { area, at: ground })
        })
}

/// Walkable ground spread over `area`: the nearest to each point of a four by four lattice
/// laid over it, row by row, so a journey through them crosses the whole area.
pub fn journey(content: &Content, area: area::AreaId) -> Vec<Place> {
    let loaded = area::load(content, area);
    let bounds = loaded.ground_size().bounds();
    let lattice = [1.0 / 8.0, 3.0 / 8.0, 5.0 / 8.0, 7.0 / 8.0];
    lattice
        .iter()
        .flat_map(|&down| lattice.iter().map(move |&across| (across, down)))
        .filter_map(|(across, down)| {
            let at = Pos::new(
                bounds.origin.x + bounds.size.width * across,
                bounds.origin.y + bounds.size.height * down,
            );
            let _held = loaded.hold(loaded.tiles_around(at, TILE_SIDE));
            let ground = loaded.mesh().nearest(at)?;
            Some(Place { area, at: ground })
        })
        .collect()
}

/// The first of the game's mounts that travels as `kind` does.
pub fn mount_travelling(content: &Content, kind: fn(&Travels) -> bool) -> Option<MountId> {
    content
        .table::<MountDef>()
        .iter()
        .find(|(_, mount)| kind(&mount.travels))
        .map(|(id, _)| id)
}

/// How far from its peak a lookout may stand, and how many of the highest samples of the coarsest
/// level are tried before giving up.
const LOOKOUT_REACH: Meters = Meters(100.0);
const LOOKOUT_TRIES: usize = 64;

/// The highest point of the finest level near `sample` of `level`: on each finer level in turn,
/// the highest of the samples around the one beneath the last found.
fn peak_below(loaded: &area::Area, level: u8, sample: (i64, i64)) -> Pos<Meters> {
    let (mut column, mut row) = sample;
    for finer in (0..level).rev() {
        let (center_column, center_row) = (column * 2, row * 2);
        let first = (center_column - PEAK_WINDOW, center_row - PEAK_WINDOW);
        let side = (PEAK_WINDOW * 2 + 1) as u32;
        let heights = loaded.heights.block_at(finer, first, side, side);
        let highest = (0..heights.len())
            .max_by(|&a, &b| heights[a].meters().0.total_cmp(&heights[b].meters().0))
            .unwrap_or(0) as i64;
        column = (first.0 + highest % i64::from(side)).max(0);
        row = (first.1 + highest / i64::from(side)).max(0);
    }
    let spacing = TileKey::spacing(0).0;
    Pos::new(column as f64 * spacing, row as f64 * spacing)
}

/// How many samples to each side of the one beneath a peak a finer level looks for it among.
const PEAK_WINDOW: i64 = 2;

//! The ground of an area as it is played, tile by tile.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::num::NonZeroU32;
use std::path::Path;

use bevy_ecs::world::World;
use engine::core::content::Content;
use engine::core::ground::SAMPLES_PER_METER;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::MeterSize;
use engine::core::units::{GROUND_ORIGIN, Meters, Storey, StoreyPos};
use engine::core::work::{OffFrame, wait_for};
use engine::systems::area::scenery::expand::SceneryChunk;
use engine::systems::area::sky::SkyOver;
use engine::systems::area::storey::ReachEnd;
use engine::systems::area::{Area, AreaBuilding, AreaClimb, AreaReads, AreaWalk, PropId};
use engine::systems::mount;
use engine::systems::movement::field::WalkChunkAt;
use rayon::prelude::*;
use serde::Serialize;

use super::exact::Exact;
use super::hash;
use crate::dump::canonical;

/// A stretch of ground [`TILE`] wide, by how many of them lie west and north of it.
#[derive(Serialize)]
struct Tile {
    column: u32,
    row: u32,
    lies: Lies,
    grows: Vec<Grown>,
    walks: Vec<Walk>,
}

/// How the ground lies once everything is laid on it, read at every spot of the tile that lies in
/// the area. What reads alike all over it, as dry ground does, is left out.
#[derive(Serialize)]
struct Lies {
    /// The ground alone, and as read from afar.
    #[serde(skip_serializing_if = "Option::is_none")]
    heights: Option<Range>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from_afar: Option<Range>,
    /// What a body stands on, a deck or a frozen liquid ahead of the ground.
    #[serde(skip_serializing_if = "Option::is_none")]
    stood_on: Option<Range>,
    paint: Shares,
    paint_from_afar: Shares,
    #[serde(skip_serializing_if = "Shares::is_none")]
    liquid: Shares,
    #[serde(skip_serializing_if = "Option::is_none")]
    depth: Option<Range>,
    /// How fast whoever stands in the liquid is carried, east and south.
    #[serde(skip_serializing_if = "Option::is_none")]
    carried: Option<[Range; 2]>,
    /// The share of their pace whoever walks here keeps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pace: Option<Range>,
    footsteps: Shares,
    #[serde(skip_serializing_if = "Option::is_none")]
    rain: Option<Range>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warmth: Option<Range>,
    #[serde(skip_serializing_if = "Shares::is_none")]
    safe: Shares,
    #[serde(skip_serializing_if = "Option::is_none")]
    too_steep: Option<Range>,
    /// How high what is built over the ground ends.
    #[serde(skip_serializing_if = "Option::is_none")]
    built_over: Option<Range>,
    /// The ground props take up, by the prop.
    #[serde(skip_serializing_if = "Shares::is_none")]
    footprints: Shares,
    /// Of the lines between neighbouring spots, those something built stands in.
    #[serde(skip_serializing_if = "Shares::is_none")]
    sight_shut: Shares,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    storeys: Vec<StoreyLies>,
}

/// What a storey over the ground is to a body on it.
#[derive(Serialize)]
struct StoreyLies {
    storey: Storey,
    heights: Option<Range>,
    footsteps: Shares,
}

/// Numbers read one after another: how low and how high they go, and a hash of them all.
#[derive(Serialize)]
struct Range {
    low: Exact,
    high: Exact,
    hash: String,
}

impl Range {
    /// None where nothing was read.
    fn of<T>(read: impl IntoIterator<Item = T>) -> Option<Range>
    where
        f64: From<T>,
    {
        let mut bytes = Vec::new();
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for number in read.into_iter().map(f64::from) {
            (low, high) = (low.min(number), high.max(number));
            bytes.extend(number.to_le_bytes());
        }
        (!bytes.is_empty()).then(|| Range {
            low: low.into(),
            high: high.into(),
            hash: hash(&bytes),
        })
    }

    /// The numbers read where there are any, each with which spot it was read at.
    fn where_any<T>(read: impl IntoIterator<Item = Option<T>>) -> Option<Range>
    where
        f64: From<T>,
    {
        let mut spots = Vec::new();
        let read = read.into_iter().enumerate().filter_map(|(spot, read)| {
            spots.extend((spot as u32).to_le_bytes());
            read
        });
        let read: Vec<T> = read.collect();
        let mut range = Range::of(read)?;
        range.hash = hash(&[range.hash.as_bytes(), &spots].concat());
        Some(range)
    }
}

/// What was read one after another, by name: how often each, and a hash of them all.
#[derive(Serialize)]
struct Shares {
    #[serde(flatten)]
    counts: BTreeMap<String, usize>,
    hash: String,
}

impl Shares {
    fn of<'a>(read: impl IntoIterator<Item = Option<&'a str>>) -> Shares {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut bytes = Vec::new();
        for name in read {
            if let Some(name) = name {
                bytes.extend(name.as_bytes());
                match counts.get_mut(name) {
                    Some(count) => *count += 1,
                    None => {
                        counts.insert(name.to_owned(), 1);
                    }
                }
            }
            bytes.push(b'\n');
        }
        Shares {
            counts,
            hash: hash(&bytes),
        }
    }

    fn is_none(&self) -> bool {
        self.counts.is_empty()
    }
}

#[derive(Serialize)]
struct Grown {
    prop: String,
    count: usize,
    /// A hash of where each stands, how it is turned and how big it is.
    stand: String,
}

/// Which spots of a tile bodies who go about one way stand on.
#[derive(Serialize)]
struct Walk {
    goes: Goes,
    spots: usize,
    hash: String,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Goes {
    Afoot,
    /// Afoot, kept out of safe ground.
    Wild,
    Flying,
    WildFlying,
    Upstairs(Storey),
    /// Afloat, drawing this much.
    Afloat(Meters),
}

/// How wide a tile is: a whole number of the chunks bodies walk in, so none lies on two tiles.
pub(super) const TILE: Meters = Meters(WalkChunkAt::SIDE.0 * 2.0);

/// How many tiles are held at once at least, as far as whole rows go: enough to keep every core
/// at work.
const BAND: usize = 4096;

/// How many tiles the ground of an area is wide and deep.
#[derive(Clone, Copy)]
pub(super) struct Tiles {
    columns: u32,
    rows: u32,
}

/// The columns taken of each row that has any.
pub(super) type TilesByRow = BTreeMap<u32, BTreeSet<u32>>;

impl Tiles {
    pub(super) fn of(area: &Area) -> Tiles {
        let across = |side: f64| (side / TILE.0).ceil().max(1.0) as u32;
        Tiles {
            columns: across(area.size.width),
            rows: across(area.size.height),
        }
    }

    /// Takes among `taken` every tile reaching into `ground`.
    pub(super) fn take(self, taken: &mut TilesByRow, ground: Rect<Meters>) {
        let (low, high) = (self.under(ground.min()), self.under(ground.max()));
        for row in low.1..=high.1 {
            taken.entry(row).or_default().extend(low.0..=high.0);
        }
    }

    /// The column and row of the tile `at` lies on, the nearest one's past the ground's edges.
    fn under(self, at: Pos<Meters>) -> (u32, u32) {
        let along = |at: f64, tiles: u32| ((at / TILE.0).floor().max(0.0) as u32).min(tiles - 1);
        let from = at - GROUND_ORIGIN;
        (along(from.x, self.columns), along(from.y, self.rows))
    }

    /// The tiles that hold any of `stood` and a lattice of `side` spread over them all, or every
    /// one where they are no more than such a lattice has.
    pub(super) fn taken(self, side: NonZeroU32, stood: &[Pos<Meters>]) -> TilesByRow {
        let side = side.get();
        let few = self.count() <= u64::from(side) * u64::from(side);
        let spread = |tiles: u32| {
            let step = if few { 1 } else { tiles.div_ceil(side) };
            (0..tiles).step_by(step as usize)
        };
        let mut taken: TilesByRow = spread(self.rows)
            .map(|row| (row, spread(self.columns).collect()))
            .collect();
        for &at in stood {
            let (column, row) = self.under(at);
            taken.entry(row).or_default().insert(column);
        }
        taken
    }

    pub(super) fn all_in(self, taken: &TilesByRow) -> bool {
        taken.values().map(|row| row.len() as u64).sum::<u64>() == self.count()
    }

    fn count(self) -> u64 {
        u64::from(self.columns) * u64::from(self.rows)
    }
}

/// Writes the tiles `taken` into `folder`, a file a row, letting go of each band of them before
/// the next: a fine lattice takes more tiles than memory holds.
pub(super) fn write_tiles(
    content: &Content,
    area: &Area,
    taken: TilesByRow,
    folder: &Path,
) -> io::Result<()> {
    let draughts = mount::draughts(content);
    let mut rows = taken.into_iter().peekable();
    while rows.peek().is_some() {
        let mut band: Vec<(u32, u32)> = Vec::new();
        while band.len() < BAND
            && let Some((row, columns)) = rows.next()
        {
            band.extend(columns.into_iter().map(|column| (row, column)));
        }
        let tiles: Vec<Tile> = band
            .into_par_iter()
            .map(|(row, column)| Tile::of(content, area, (row, column), &draughts))
            .collect();
        for row in tiles.chunk_by(|a, b| a.row == b.row) {
            let file = folder.join(format!("{}.json", row[0].row));
            canonical::write(&file, &row)?;
        }
    }
    Ok(())
}

impl Tile {
    fn of(content: &Content, area: &Area, (row, column): (u32, u32), draughts: &[Meters]) -> Tile {
        let corner = Offset::new(f64::from(column), f64::from(row)) * TILE.0;
        let rect = Rect::new(GROUND_ORIGIN + corner, Size::new(TILE.0, TILE.0));
        Tile {
            column,
            row,
            lies: wait_for(|off| Lies::of(content, area.whole(off), rect)),
            grows: wait_for(|off| grown_on(content, (area, off), rect)),
            walks: wait_for(|off| walks_on(area.whole(off), rect, draughts)),
        }
    }
}

/// How far apart what is seen from afar is read.
const AFAR: Meters = Meters(8.0);

/// How far apart the ends of the lines of sight tried are, and how high over what is stood on.
const SEEN_ALONG: Meters = Meters(4.0);
const SEEN_OVER: Meters = Meters(1.5);

impl Lies {
    fn of(content: &Content, on: AreaReads, rect: Rect<Meters>) -> Lies {
        let area = on.area();
        let finest = Meters(1.0 / f64::from(SAMPLES_PER_METER));
        let samples = spots(area, rect, finest);
        let steps = spots(area, rect, Meters(1.0));
        let afar = spots(area, rect, AFAR);
        let lying: Vec<_> = samples.iter().map(|&at| on.lying_at(at)).collect();
        let carried: Vec<_> = steps.iter().map(|&at| on.carries_at(content, at)).collect();
        let carried = Range::where_any(carried.iter().map(|by| by.map(|by| by.x)))
            .zip(Range::where_any(carried.iter().map(|by| by.map(|by| by.y))));
        let steep = steps.iter().map(|&at| on.too_steep_at(at));
        Lies {
            heights: Range::of(samples.iter().map(|&at| on.heights.height_at(at).0)),
            from_afar: Range::of((afar.iter()).map(|&at| on.heights.height_at_spacing(at, AFAR).0)),
            stood_on: Range::of(samples.iter().map(|&at| on.stood_at(at).0)),
            paint: painted(content, on, rect, 0),
            paint_from_afar: painted(content, on, rect, AFAR_LEVEL),
            liquid: Shares::of(
                (lying.iter()).map(|lying| lying.map(|lying| lying.liquid.path(content))),
            ),
            depth: Range::where_any(lying.iter().map(|lying| lying.map(|lying| lying.depth.0))),
            carried: carried.map(|(east, south)| [east, south]),
            pace: Range::of(steps.iter().map(|&at| on.pace_at(content, at))),
            footsteps: footsteps(content, on, &steps, Storey::GROUND),
            rain: Range::of(steps.iter().map(|&at| on.rain_share(at))),
            warmth: Range::where_any(
                (steps.iter()).map(|&at| on.warmth_at(at, finest).map(|warmth| warmth.0)),
            ),
            safe: Shares::of(steps.iter().map(|&at| area.safe(at).then_some("safe"))),
            too_steep: Range::where_any(steep.map(|slope| slope.map(|slope| slope.0))),
            built_over: Range::where_any(
                (steps.iter()).map(|&at| area.built_over(at).map(|top| top.0)),
            ),
            footprints: footprints(content, area, rect),
            sight_shut: sight_shut(on, rect),
            storeys: (1..raised(area, rect))
                .map(Storey)
                .map(|storey| StoreyLies {
                    storey,
                    heights: Range::of(steps.iter().map(|&at| on.height_at(at, storey).0)),
                    footsteps: footsteps(content, on, &steps, storey),
                })
                .collect(),
        }
    }
}

/// The spots of `rect` that lie in `area`, the middles of squares `apart` wide, row by row.
fn spots(area: &Area, rect: Rect<Meters>, apart: Meters) -> Vec<Pos<Meters>> {
    let ground = area.size.bounds();
    let across = |side: f64| (side / apart.0).round() as u32;
    let (columns, rows) = (across(rect.width()), across(rect.height()));
    (0..rows)
        .flat_map(|row| (0..columns).map(move |column| (column, row)))
        .map(|(column, row)| {
            rect.min() + Offset::new(f64::from(column) + 0.5, f64::from(row) + 0.5) * apart.0
        })
        .filter(|&at| ground.contains(at))
        .collect()
}

/// The level of the paint that is read from afar: each pixel of it as wide as [`AFAR`].
const AFAR_LEVEL: u8 = (AFAR.0 as u32 * SAMPLES_PER_METER).ilog2() as u8;

fn painted(content: &Content, on: AreaReads, rect: Rect<Meters>, level: u8) -> Shares {
    let area = on.area();
    let level = level.min(area.paint.top());
    let (column, row) = area.paint.pixel_at(rect.min());
    let first = (i64::from(column >> level), i64::from(row >> level));
    let pixels = |side: f64| ((side as u32 * SAMPLES_PER_METER) >> level).max(1);
    let ground = area.size.bounds();
    let within = |from: f64, side: f64, end: f64| side.min((end - from).ceil());
    let columns = pixels(within(rect.min_x(), rect.width(), ground.max_x()));
    let rows = pixels(within(rect.min_y(), rect.height(), ground.max_y()));
    let laid = on.laid().block_at(level, first, columns, rows);
    Shares::of(laid.into_iter().map(|terrain| {
        let terrain = area.terrains.get(usize::from(terrain))?;
        Some(terrain.path(content))
    }))
}

fn footsteps(content: &Content, on: AreaReads, at: &[Pos<Meters>], storey: Storey) -> Shares {
    Shares::of(at.iter().map(|&at| {
        let sound = on.footstep_at(StoreyPos::new(at, storey))?;
        Some(sound.path(content))
    }))
}

fn footprints(content: &Content, area: &Area, rect: Rect<Meters>) -> Shares {
    let mut taken: Vec<(&str, String)> = area
        .footprints_within(rect)
        .filter(|taken| Rect::from_points(taken.outline.iter().copied()).intersects(&rect))
        .map(|taken| {
            (
                taken.placed.prop.path(content),
                format!("{:?}", taken.outline),
            )
        })
        .collect();
    taken.sort();
    let mut shares = Shares::of(taken.iter().map(|(prop, _)| Some(*prop)));
    let outlines: String = taken.iter().map(|(_, outline)| outline.as_str()).collect();
    shares.hash = hash(outlines.as_bytes());
    shares
}

fn sight_shut(on: AreaReads, rect: Rect<Meters>) -> Shares {
    let area = on.area();
    let sky = World::new();
    let ends = spots(area, rect, SEEN_ALONG);
    let end = |at: Pos<Meters>, storey: Storey| ReachEnd {
        at: StoreyPos::new(at, storey),
        over: SEEN_OVER,
    };
    let shut = (0..raised(area, rect)).map(Storey).flat_map(|storey| {
        let (ends, sky) = (&ends, &sky);
        ends.iter().flat_map(move |&from| {
            let beside = [(SEEN_ALONG.0, 0.0), (0.0, SEEN_ALONG.0)];
            beside.map(|(east, south)| {
                let to = from + Offset::new(east, south);
                let sees = on.sees(end(from, storey), end(to, storey), SkyOver::of(sky));
                (!sees).then_some("shut")
            })
        })
    });
    Shares::of(shut)
}

/// How many storeys what is built over `rect` has, the ground's among them.
fn raised(area: &Area, rect: Rect<Meters>) -> u8 {
    let buildings = (area.parts.near::<AreaBuilding>(rect).into_iter())
        .filter(|(_, building)| building.bounds.intersects(&rect))
        .map(|(_, building)| building.storeys.len() as u8);
    let climbs = (area.parts.near::<AreaClimb>(rect).into_iter())
        .filter(|(_, climb)| climb.bounds.intersects(&rect))
        .map(|(_, climb)| climb.line.foot.storey.0.max(climb.line.top.storey.0) + 1);
    let floors = area.stood_on().floors_within(rect);
    let floors = floors.map(|floor| floor.storey.0 + 1);
    buildings.chain(climbs).chain(floors).max().unwrap_or(1)
}

/// What the ground of `area` grows on `rect`, by the path of each prop.
fn grown_on(content: &Content, (area, off): (&Area, &OffFrame), rect: Rect<Meters>) -> Vec<Grown> {
    let mut stands: BTreeMap<&str, Vec<Vec<u8>>> = BTreeMap::new();
    let path = |prop: PropId| prop.path(content);
    for chunk in SceneryChunk::within(area.size.bounds(), rect).iter() {
        for grown in &area.grown_in(chunk, off).props {
            let placed = &grown.placed;
            if !rect.contains(placed.at) {
                continue;
            }
            let mut bytes = Vec::new();
            for number in [placed.at.x, placed.at.y, placed.rise.0, grown.share] {
                bytes.extend(number.to_le_bytes());
            }
            for number in [placed.yaw.0, placed.scale] {
                bytes.extend(number.to_le_bytes());
            }
            stands.entry(path(placed.prop)).or_default().push(bytes);
        }
    }
    stands
        .into_iter()
        .map(|(prop, mut grown)| {
            grown.sort();
            Grown {
                prop: prop.to_owned(),
                count: grown.len(),
                stand: hash(&grown.concat()),
            }
        })
        .collect()
}

/// Where bodies stand on `rect`, for each way they go about: those who keep out of safe ground
/// only where they stand elsewhere than everyone else for it.
fn walks_on(on: AreaReads, rect: Rect<Meters>, draughts: &[Meters]) -> Vec<Walk> {
    let area = on.area();
    let mut walks = vec![Walk::of(Goes::Afoot, on.walk_for(false, false), rect)];
    walks.push(Walk::of(Goes::Flying, on.walk_for(false, true), rect));
    let mut safe = area.safe_grounds(rect);
    if safe.any(|safe| safe.bounds.intersects(&rect)) {
        walks.push(Walk::of(Goes::Wild, on.walk_for(true, false), rect));
        walks.push(Walk::of(Goes::WildFlying, on.walk_for(true, true), rect));
    }
    for storey in (1..raised(area, rect)).map(Storey) {
        walks.push(Walk::of(
            Goes::Upstairs(storey),
            on.walk_on(storey, false),
            rect,
        ));
    }
    walks.extend(draughts.iter().filter_map(|&draught| {
        let walk = Walk::of(Goes::Afloat(draught), on.afloat(draught), rect);
        (walk.spots > 0).then_some(walk)
    }));
    walks
}

impl Walk {
    fn of(goes: Goes, walk: AreaWalk, rect: Rect<Meters>) -> Walk {
        // From the middle of the first chunk to the middle of the last: the far edges lie on the
        // next tile's ground.
        let within = rect.inflate(-WalkChunkAt::SIDE.0 / 2.0, -WalkChunkAt::SIDE.0 / 2.0);
        let points: Vec<u8> = WalkChunkAt::within(within)
            .flat_map(|at| walk.clear_points(at))
            .map(u8::from)
            .collect();
        Walk {
            goes,
            spots: points.iter().filter(|&&clear| clear != 0).count(),
            hash: hash(&points),
        }
    }
}

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, RwLock};

use arc_swap::{ArcSwap, Guard};
use rayon::prelude::*;

use super::prop::PropPlacement;
use super::terrain::{TerrainId, Walk};
use super::{Area, Obstacle};
use crate::core::audio::playback::SfxId;
use crate::core::content::Content;
use crate::core::geometry::corners;
use crate::core::ground::{GroundHeight, TILE_SIDE, TileAt, TileHold, UnreadTile, WaterLevel};
use crate::core::math::{Pos, Rect, Size};
use crate::core::par;
use crate::core::units::{CellPos, GridSize, GroundCell, MeterSize, Meters};
use crate::systems::movement::{NavMesh, SEAM_SNAP, TileLayer};
use crate::systems::spawner::SpawnSurface;

/// What a terrain is underfoot: whether actors walk on it, and what a step on it sounds like.
#[derive(Clone, Debug)]
pub struct Underfoot {
    pub walkable: bool,
    pub footstep: SfxId,
}

/// Where an area walks and flies, for everyone and for the wild, and where it floats whatever
/// draws as much water as one of the game's `draughts`, over the tiles of ground held: each tile
/// triangulated as it is first held, and the meshes joined anew over the held tiles whenever the
/// tiles held change. A tile is held for as long as a [`GroundHold`] wants it, so a
/// process holds the ground near its characters or in its view alone, however wide the area and
/// however far they have been. A mesh is read without a lock or a count, so every core reads it at
/// once, and swapped whole when it is laid anew.
pub struct Meshes {
    bounds: Rect<Meters>,
    held: RwLock<Held>,
    patches: RwLock<BTreeMap<TileAt, Patches>>,
    /// The water each floating mesh is laid over, at the shallowest: one mesh a draught, after
    /// the four everyone and the wild walk and fly.
    draughts: Vec<Meters>,
    /// The patches of each tile too shallow for a draught, by the tile and the draught's place.
    shallows: RwLock<BTreeMap<(TileAt, usize), Patches>>,
    meshes: Vec<ArcSwap<NavMesh>>,
    /// The tiles the meshes cover, swapped in after them: a tile is held only once a mesh over it
    /// can be read, though a hold takes it while its mesh is still being laid.
    covered: ArcSwap<BTreeSet<TileAt>>,
    /// Which change of the tiles held the meshes were last joined over. One join runs at a time,
    /// so whoever asks for one while another is under way waits for meshes that cover its tiles.
    joined: Mutex<u64>,
}

/// The patches of a tile that something keeps a mesh off.
type Patches = Arc<[Rect<Meters>]>;

/// A mesh as it is read: the one laid when the read began, kept whole until the read ends.
pub type HeldMesh = Guard<Arc<NavMesh>>;

/// Ground of an area held for as long as this lives: the area's meshes cover its tiles until it is
/// dropped or moved onto others, and a tile no hold wants any longer is let go.
pub struct GroundHold {
    meshes: Arc<Meshes>,
    tiles: BTreeSet<TileAt>,
}

impl GroundHold {
    pub fn tiles(&self) -> &BTreeSet<TileAt> {
        &self.tiles
    }

    /// Whether the ground held is `area`'s.
    pub fn holds_on(&self, area: &Area) -> bool {
        Arc::ptr_eq(&self.meshes, &area.meshes)
    }
}

impl Drop for GroundHold {
    fn drop(&mut self) {
        if release(&self.meshes, &std::mem::take(&mut self.tiles)) {
            join(&self.meshes);
        }
    }
}

impl Meshes {
    /// The meshes over no ground yet, within `bounds`, with one to float on for each of
    /// `draughts`.
    pub(super) fn empty(bounds: Rect<Meters>, draughts: Vec<Meters>) -> Arc<Meshes> {
        Arc::new(Meshes {
            bounds,
            held: RwLock::new(Held::default()),
            patches: RwLock::new(BTreeMap::new()),
            meshes: (0..KINDS + draughts.len())
                .map(|_| ArcSwap::from_pointee(NavMesh::join(bounds, std::iter::empty())))
                .collect(),
            covered: ArcSwap::from_pointee(BTreeSet::new()),
            draughts,
            shallows: RwLock::new(BTreeMap::new()),
            joined: Mutex::new(0),
        })
    }
}

/// The tiles held, each with its layers and how many holds want it, and how many times they have
/// changed, so meshes joined over tiles that changed meanwhile are joined anew.
#[derive(Default)]
struct Held {
    tiles: BTreeMap<TileAt, HeldTile>,
    changes: u64,
}

struct HeldTile {
    layers: Arc<[TileLayer]>,
    holds: usize,
    /// The tile's ground, kept in memory while the tile is held, so whatever stands on it reads
    /// its ground exactly.
    _ground: Option<GroundPins>,
}

/// One tile of an area's ground kept in memory: its heights, paint, water and water map.
struct GroundPins {
    _heights: TileHold<GroundHeight>,
    _paint: TileHold<u8>,
    _water: TileHold<WaterLevel>,
    _water_map: TileHold<u8>,
}

impl GroundPins {
    fn of(area: &Area, at: TileAt) -> Option<GroundPins> {
        let pinned = (|| {
            Ok::<_, UnreadTile>(GroundPins {
                _heights: area.heights.hold([at.key()])?,
                _paint: area.paint.hold([at.key()])?,
                _water: area.water.hold([at.key()])?,
                _water_map: area.water_map.hold([at.key()])?,
            })
        })();
        match pinned {
            Ok(pins) => Some(pins),
            Err(UnreadTile { key, problem }) => {
                bevy::log::warn!("ground tile {} doesn't load: {problem}", key.name());
                None
            }
        }
    }
}

/// The meshes every area has: the ground and the air, each for everyone and for the wild.
const KINDS: usize = 4;

/// The tiles of `area` held: those its meshes cover.
pub(super) fn held(area: &Area) -> BTreeSet<TileAt> {
    area.meshes.covered.load().as_ref().clone()
}

/// Whether every one of `tiles` of `area` is held.
pub(super) fn holds(area: &Area, tiles: impl IntoIterator<Item = TileAt>) -> bool {
    let covered = area.meshes.covered.load();
    tiles.into_iter().all(|at| covered.contains(&at))
}

/// Holds `tiles` of `area` for as long as the hold lives, letting go of those `previous` held
/// that it no longer wants: loads the ground of tiles not held yet, triangulates each on a core of
/// its own and joins the meshes anew once.
pub(super) fn hold(
    area: &Area,
    previous: Option<GroundHold>,
    tiles: impl IntoIterator<Item = TileAt>,
) -> GroundHold {
    let wanted: BTreeSet<TileAt> = tiles.into_iter().collect();
    let missing: Vec<TileAt> = {
        let held = area.meshes.held.read().expect("the held lock");
        wanted
            .iter()
            .filter(|at| !held.tiles.contains_key(at))
            .copied()
            .collect()
    };
    let laid: BTreeMap<TileAt, (Arc<[TileLayer]>, Option<GroundPins>)> = par::beside(|| {
        missing
            .into_par_iter()
            .map(|at| (at, (triangulate(area, at), GroundPins::of(area, at))))
            .collect()
    });
    let mut laid = laid;
    let mut changed = false;
    {
        let mut held = area.meshes.held.write().expect("the held lock");
        for at in &wanted {
            match held.tiles.get_mut(at) {
                Some(tile) => tile.holds += 1,
                None => {
                    let (layers, ground) = laid
                        .remove(at)
                        .unwrap_or_else(|| (triangulate(area, *at), GroundPins::of(area, *at)));
                    held.tiles.insert(
                        *at,
                        HeldTile {
                            layers,
                            holds: 1,
                            _ground: ground,
                        },
                    );
                    changed = true;
                }
            }
        }
        held.changes += u64::from(changed);
    }
    match previous {
        Some(mut previous) if Arc::ptr_eq(&previous.meshes, &area.meshes) => {
            release(&area.meshes, &std::mem::take(&mut previous.tiles));
        }
        other => drop(other),
    }
    join(&area.meshes);
    GroundHold {
        meshes: area.meshes.clone(),
        tiles: wanted,
    }
}

/// The mesh `area`'s actors move on, over the tiles held. The ground blocks where it is painted
/// mostly with a terrain that blocks, where it is steeper than the area's `max_slope`, and under
/// every prop's footprint, an object's look standing as a prop does; a safe zone keeps the wild
/// out of it. The air knows only the bounds
/// and, for the wild, the safe zones.
pub(super) fn mesh(area: &Area, wild: bool, flies: bool) -> HeldMesh {
    area.meshes.meshes[kind(wild, flies)].load()
}

/// The least water there is: any at all. What an area spawns on water lies wherever it stands.
pub(super) const ANY_WATER: Meters = Meters(0.0);

/// The draughts `area_modules` and the game's mounts have an area lay a mesh of water for, the
/// shallowest first: every mount's, and any water at all where something is spawned on it.
pub(super) fn draughts(content: &Content, area_modules: &[super::Flattened]) -> Vec<Meters> {
    let mut draughts = crate::systems::mount::draughts(content);
    let spawns_afloat = area_modules.iter().any(|placed| {
        matches!(
            &placed.module,
            super::AreaModule::Spawner(spawner) if spawner.on == SpawnSurface::Water
        )
    });
    if spawns_afloat && !draughts.contains(&ANY_WATER) {
        draughts.insert(0, ANY_WATER);
    }
    draughts
}

/// The mesh what draws `draught` of water floats on in `area`, over the tiles held: wherever
/// water stands, at least that deep, whatever lies under it, less every prop's footprint. None
/// for a draught the area lays no mesh for.
pub(super) fn water(area: &Area, draught: Meters) -> Option<HeldMesh> {
    let meshes = &area.meshes;
    let place = meshes.draughts.iter().position(|held| *held == draught)?;
    Some(meshes.meshes[KINDS + place].load())
}

/// An area's ground looked over a tile at a time, for a check of any of it, however wide: each
/// question triangulates only the tiles it looks at, a few kept at hand for the next. The area's
/// held ground is left as it is.
pub struct Survey<'a> {
    area: &'a Area,
    at_hand: Mutex<VecDeque<(TileAt, Arc<SurveyedTile>)>>,
}

/// What a check asks a [`Survey`] of the ground.
#[derive(Clone, Copy, Debug)]
pub enum SurveyQuestion {
    /// Whether everyone walks at the point.
    Walkable(Pos<Meters>),
    /// Whether some ground within the bounds is walked: by the wild, or by everyone.
    Covers { bounds: Rect<Meters>, wild: bool },
    /// Whether water stands somewhere within the bounds, clear of every prop. Asked only of an
    /// area that spawns on water.
    Wet(Rect<Meters>),
}

impl SurveyQuestion {
    fn bounds(&self) -> Rect<Meters> {
        match *self {
            SurveyQuestion::Walkable(at) => Rect::new(at, Size::zero()),
            SurveyQuestion::Covers { bounds, .. } | SurveyQuestion::Wet(bounds) => bounds,
        }
    }
}

impl<'a> Survey<'a> {
    pub(super) fn of(area: &'a Area) -> Survey<'a> {
        Survey {
            area,
            at_hand: Mutex::new(VecDeque::new()),
        }
    }

    /// Whether everyone walks at `at`.
    pub fn walkable(&self, at: Pos<Meters>) -> bool {
        self.tile(self.area.ground_size().tile_at(at))
            .walks
            .walkable(at)
    }

    /// A point on each piece of the ground everyone walks within `bounds`.
    pub fn ground_within(&self, bounds: Rect<Meters>) -> Vec<Pos<Meters>> {
        self.area
            .ground_size()
            .tiles_within(bounds)
            .flat_map(|at| self.tile(at).walks.ground_within(bounds))
            .collect()
    }

    /// The answers to `questions`, in their order: each tile they ask about is laid once, on a
    /// core of its own, however many ask about it.
    pub fn answer(&self, questions: &[SurveyQuestion]) -> Vec<bool> {
        let size = self.area.ground_size();
        let mut asked: BTreeMap<TileAt, Vec<usize>> = BTreeMap::new();
        for (index, question) in questions.iter().enumerate() {
            for at in size.tiles_within(question.bounds()) {
                asked.entry(at).or_default().push(index);
            }
        }
        let answered: Vec<Vec<(usize, bool)>> = asked
            .into_iter()
            .collect::<Vec<_>>()
            .into_par_iter()
            .map(|(at, asking)| {
                let wild = asking.iter().any(|index| {
                    matches!(questions[*index], SurveyQuestion::Covers { wild: true, .. })
                });
                let wet = asking
                    .iter()
                    .any(|index| matches!(questions[*index], SurveyQuestion::Wet(_)));
                let tile = SurveyedTile::of(self.area, at, wild, wet);
                asking
                    .iter()
                    .map(|index| (*index, tile.answer(&questions[*index])))
                    .collect()
            })
            .collect();
        let mut answers = vec![false; questions.len()];
        for (index, yes) in answered.into_iter().flatten() {
            answers[index] |= yes;
        }
        answers
    }

    /// The nearest point everyone walks to `at` that `fits`, searched along rings `step` apart
    /// over the ground a tile around `at`.
    pub fn nearest_where(
        &self,
        at: Pos<Meters>,
        step: Meters,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        self.around(at).nearest_where(at, step, fits)
    }

    /// The nearest point everyone walks to `at`, over the ground a tile around it.
    pub fn nearest(&self, at: Pos<Meters>) -> Option<Pos<Meters>> {
        self.around(at).nearest(at)
    }

    /// The islands of the ground everyone walks on `tiles`, those meeting across a seam one, how
    /// far each reaches over `walked`, the island at each of `points` and the ground and islands
    /// within each of `ranges`: each tile triangulated once, on a core of its own, and let go once
    /// answered.
    pub fn islands(
        &self,
        tiles: Vec<TileAt>,
        walked: Rect<Meters>,
        points: &[Pos<Meters>],
        ranges: &[Rect<Meters>],
    ) -> SurveyIslands {
        let size = self.area.ground_size();
        let answered: Vec<IslandTile> = tiles
            .into_par_iter()
            .map(|at| {
                let tile = SurveyedTile::of(self.area, at, false, false);
                let rect = tile.layer.rect();
                let mut extents: HashMap<u32, Rect<Meters>> = HashMap::new();
                for (corner, island) in tile.walks.corners_by_island() {
                    if walked.contains(corner) {
                        let point = Rect::new(corner, Size::zero());
                        extents
                            .entry(island.index() as u32)
                            .and_modify(|extent| *extent = extent.union(&point))
                            .or_insert(point);
                    }
                }
                let island = |point: Pos<Meters>| {
                    tile.walks.island(point).map(|island| island.index() as u32)
                };
                IslandTile {
                    at,
                    rims: Rims::of(&tile.walks, rect),
                    extents,
                    points: points
                        .iter()
                        .enumerate()
                        .filter(|(_, point)| size.tile_at(**point) == at)
                        .filter_map(|(index, point)| Some((index, island(*point)?)))
                        .collect(),
                    ranges: ranges
                        .iter()
                        .enumerate()
                        .filter(|(_, range)| range.intersects(&rect) || rect.contains(range.origin))
                        .flat_map(|(index, range)| {
                            tile.walks
                                .ground_within(*range)
                                .into_iter()
                                .filter_map(move |point| Some((index, point, island(point)?)))
                        })
                        .collect(),
                }
            })
            .collect();
        SurveyIslands::joining(answered, points.len(), ranges.len())
    }

    /// The ground everyone walks a tile around `at`, joined as one mesh.
    pub(super) fn around(&self, at: Pos<Meters>) -> NavMesh {
        let bounds = Rect::new(at, Size::zero()).inflate(TILE_SIDE.0, TILE_SIDE.0);
        self.mesh_of(self.area.ground_size().tiles_within(bounds))
    }

    /// The ground everyone walks on `tiles`, joined as one mesh.
    pub fn mesh_of(&self, tiles: impl IntoIterator<Item = TileAt>) -> NavMesh {
        let tiles: Vec<TileAt> = tiles.into_iter().collect();
        let tiles: Vec<Arc<SurveyedTile>> = tiles.into_par_iter().map(|at| self.tile(at)).collect();
        NavMesh::join(
            self.area.size.bounds(),
            tiles.iter().map(|tile| &tile.layer),
        )
    }

    /// The tile at `at` as the survey looks at it: from those at hand, else triangulated anew.
    fn tile(&self, at: TileAt) -> Arc<SurveyedTile> {
        if let Some((_, tile)) = self
            .at_hand
            .lock()
            .expect("the survey's tiles")
            .iter()
            .find(|(held, _)| *held == at)
        {
            return tile.clone();
        }
        let tile = Arc::new(SurveyedTile::of(self.area, at, false, false));
        let mut at_hand = self.at_hand.lock().expect("the survey's tiles");
        if at_hand.len() == AT_HAND {
            at_hand.pop_front();
        }
        at_hand.push_back((at, tile.clone()));
        tile
    }
}

/// The islands of a stretch of an area's tiles, as islands of the stretch: those meeting across a
/// seam are one, as they are where the tiles' meshes are joined. With them, how far each reaches,
/// and the answers to what a check asked of them.
pub struct SurveyIslands {
    /// Each tile's first island among all the tiles', and how many it has.
    first: BTreeMap<TileAt, (u32, u32)>,
    island: Vec<u32>,
    extents: HashMap<u32, Rect<Meters>>,
    points: Vec<Option<u32>>,
    ranges: Vec<Vec<u32>>,
    /// The first ground found within each range, row by row of tiles, and its island.
    first_ground: Vec<Option<(Pos<Meters>, u32)>>,
}

impl SurveyIslands {
    fn joining(tiles: Vec<IslandTile>, points: usize, ranges: usize) -> SurveyIslands {
        let mut first = BTreeMap::new();
        let mut count = 0;
        for tile in &tiles {
            first.insert(tile.at, (count, tile.rims.islands));
            count += tile.rims.islands;
        }
        let mut parent: Vec<u32> = (0..count).collect();
        let by_tile: BTreeMap<TileAt, &IslandTile> =
            tiles.iter().map(|tile| (tile.at, tile)).collect();
        for (at, tile) in &by_tile {
            let east = TileAt {
                column: at.column + 1,
                row: at.row,
            };
            let south = TileAt {
                column: at.column,
                row: at.row + 1,
            };
            if let Some(next) = by_tile.get(&east) {
                for (a, b) in meeting(&tile.rims.east, &next.rims.west) {
                    unite(&mut parent, first[at].0 + a, first[&east].0 + b);
                }
            }
            if let Some(next) = by_tile.get(&south) {
                for (a, b) in meeting(&tile.rims.south, &next.rims.north) {
                    unite(&mut parent, first[at].0 + a, first[&south].0 + b);
                }
            }
        }
        let island: Vec<u32> = (0..count).map(|index| root(&mut parent, index)).collect();
        let global = |at: TileAt, local: u32| island[(first[&at].0 + local) as usize];
        let mut extents: HashMap<u32, Rect<Meters>> = HashMap::new();
        let (mut found_at, mut found_within) = (vec![None; points], vec![Vec::new(); ranges]);
        let mut first_ground = vec![None; ranges];
        let mut in_rows: Vec<&IslandTile> = tiles.iter().collect();
        in_rows.sort_by_key(|tile| (tile.at.row, tile.at.column));
        for tile in in_rows {
            for (&local, extent) in &tile.extents {
                extents
                    .entry(global(tile.at, local))
                    .and_modify(|whole| *whole = whole.union(extent))
                    .or_insert(*extent);
            }
            for &(index, local) in &tile.points {
                found_at[index] = Some(global(tile.at, local));
            }
            for &(index, point, local) in &tile.ranges {
                let island = global(tile.at, local);
                found_within[index].push(island);
                first_ground[index].get_or_insert((point, island));
            }
        }
        for islands in &mut found_within {
            islands.sort_unstable();
            islands.dedup();
        }
        SurveyIslands {
            first,
            island,
            extents,
            points: found_at,
            ranges: found_within,
            first_ground,
        }
    }

    /// The first ground found within the `index`th range asked of it, and its island.
    pub fn first_within(&self, index: usize) -> Option<(Pos<Meters>, u32)> {
        self.first_ground[index]
    }

    /// The island at the `index`th point asked of it.
    pub fn at_point(&self, index: usize) -> Option<u32> {
        self.points[index]
    }

    /// The islands within the `index`th range asked of it.
    pub fn within_range(&self, index: usize) -> &[u32] {
        &self.ranges[index]
    }

    /// Whether `island` reaches past the edge of `window` onto the ground it was asked over.
    pub fn reaches_past(&self, island: u32, window: Rect<Meters>) -> bool {
        let inside = window.inflate(-SEAM_SNAP, -SEAM_SNAP);
        self.extents.get(&island).is_some_and(|extent| {
            extent.min_x() < inside.min_x()
                || extent.max_x() > inside.max_x()
                || extent.min_y() < inside.min_y()
                || extent.max_y() > inside.max_y()
        })
    }

    /// The island of the stretch at `at`, as `survey` reads the tile there.
    pub fn island_at(&self, survey: &Survey, at: Pos<Meters>) -> Option<u32> {
        let tile_at = survey.area.ground_size().tile_at(at);
        let (first, count) = *self.first.get(&tile_at)?;
        let local = survey.tile(tile_at).walks.island(at)?.index() as u32;
        (local < count).then(|| self.island[(first + local) as usize])
    }
}

/// A tile's part of [`SurveyIslands`]: its rims, how far each of its own islands reaches, and its
/// own islands at the points and within the ranges asked, by their index.
struct IslandTile {
    at: TileAt,
    rims: Rims,
    extents: HashMap<u32, Rect<Meters>>,
    points: Vec<(usize, u32)>,
    ranges: Vec<(usize, Pos<Meters>, u32)>,
}

/// The corners of a tile's mesh lying on each edge of its ground, each with the island it is a
/// corner of, by how far along the edge it lies.
struct Rims {
    islands: u32,
    north: Vec<(f64, u32)>,
    south: Vec<(f64, u32)>,
    west: Vec<(f64, u32)>,
    east: Vec<(f64, u32)>,
}

impl Rims {
    fn of(mesh: &NavMesh, rect: Rect<Meters>) -> Rims {
        let mut rims = Rims {
            islands: mesh.island_count() as u32,
            north: Vec::new(),
            south: Vec::new(),
            west: Vec::new(),
            east: Vec::new(),
        };
        if rect.is_empty() {
            return rims;
        }
        let on = |a: f64, b: f64| (a - b).abs() <= SEAM_SNAP;
        for (corner, island) in mesh.corners_by_island() {
            let island = island.index() as u32;
            if on(corner.y, rect.min_y()) {
                rims.north.push((corner.x, island));
            }
            if on(corner.y, rect.max_y()) {
                rims.south.push((corner.x, island));
            }
            if on(corner.x, rect.min_x()) {
                rims.west.push((corner.y, island));
            }
            if on(corner.x, rect.max_x()) {
                rims.east.push((corner.y, island));
            }
        }
        for rim in [
            &mut rims.north,
            &mut rims.south,
            &mut rims.west,
            &mut rims.east,
        ] {
            rim.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        rims
    }
}

/// The islands on either side of a seam that meet there: those with a corner where the other
/// side has one.
fn meeting<'a>(
    one: &'a [(f64, u32)],
    other: &'a [(f64, u32)],
) -> impl Iterator<Item = (u32, u32)> + 'a {
    one.iter().flat_map(move |(along, island)| {
        let from = other.partition_point(|(at, _)| *at < along - SEAM_SNAP);
        other[from..]
            .iter()
            .take_while(move |(at, _)| *at <= along + SEAM_SNAP)
            .map(move |(_, other)| (*island, *other))
    })
}

fn root(parent: &mut [u32], mut index: u32) -> u32 {
    while parent[index as usize] != index {
        parent[index as usize] = parent[parent[index as usize] as usize];
        index = parent[index as usize];
    }
    index
}

fn unite(parent: &mut [u32], a: u32, b: u32) {
    let (a, b) = (root(parent, a), root(parent, b));
    if a != b {
        parent[a as usize] = b;
    }
}

/// How many tiles a survey keeps at hand: enough for the questions about one place and its
/// surroundings to find them there.
const AT_HAND: usize = 32;

/// A tile as a survey looks at it: the layer and the ground everyone walks on it, and the wild's
/// and the water standing on it where a question asks of them.
struct SurveyedTile {
    layer: TileLayer,
    walks: NavMesh,
    wild: Option<NavMesh>,
    wet: Option<NavMesh>,
}

impl SurveyedTile {
    /// The tile at `at`, with the wild's ground where `wild` and its water where `wet`.
    fn of(area: &Area, at: TileAt, wild: bool, wet: bool) -> SurveyedTile {
        let TileGround {
            tile,
            ground,
            zones,
        } = TileGround::of(area, at);
        let bounds = area.size.bounds();
        let radius = area.bodies.radius;
        let (layer, wild) = if wild {
            let [walks, wild] =
                NavMesh::triangulate_sharing(tile, bounds, radius, &ground, [&[], &zones[..]]);
            (walks, Some(NavMesh::join(bounds, [&wild])))
        } else {
            (NavMesh::triangulate(tile, bounds, &ground, radius), None)
        };
        let wet = wet.then(|| {
            let any = area
                .meshes
                .draughts
                .iter()
                .position(|draught| *draught == ANY_WATER)
                .expect("an area that spawns on water lays its water");
            let water = NavMesh::triangulate(tile, bounds, &unfloatable(area, at, any), radius);
            NavMesh::join(bounds, [&water])
        });
        SurveyedTile {
            walks: NavMesh::join(bounds, [&layer]),
            wild,
            wet,
            layer,
        }
    }

    /// What the tile answers to `question`.
    fn answer(&self, question: &SurveyQuestion) -> bool {
        match *question {
            SurveyQuestion::Walkable(point) => self.walks.walkable(point),
            SurveyQuestion::Covers { bounds, wild } => {
                if wild {
                    self.wild
                        .as_ref()
                        .expect("the wild's ground, laid for the questions that ask of it")
                        .covers(bounds)
                } else {
                    self.walks.covers(bounds)
                }
            }
            SurveyQuestion::Wet(bounds) => self
                .wet
                .as_ref()
                .expect("the water, laid for the questions that ask of it")
                .covers(bounds),
        }
    }
}

/// Lets go of a hold on each of `tiles`, and of the tiles no hold wants any longer: whether any
/// was let go.
fn release(meshes: &Meshes, tiles: &BTreeSet<TileAt>) -> bool {
    if tiles.is_empty() {
        return false;
    }
    let mut held = meshes.held.write().expect("the held lock");
    let mut released = false;
    for at in tiles {
        if let Some(tile) = held.tiles.get_mut(at) {
            tile.holds -= 1;
            if tile.holds == 0 {
                held.tiles.remove(at);
                released = true;
            }
        }
    }
    held.changes += u64::from(released);
    if released {
        let near_held = |at: &TileAt| {
            (at.column.saturating_sub(1)..=at.column + 1).any(|column| {
                (at.row.saturating_sub(1)..=at.row + 1)
                    .any(|row| held.tiles.contains_key(&TileAt { column, row }))
            })
        };
        meshes
            .patches
            .write()
            .expect("the patches lock")
            .retain(|at, _| near_held(at));
        meshes
            .shallows
            .write()
            .expect("the shallows lock")
            .retain(|(at, _), _| near_held(at));
    }
    released
}

/// Joins the meshes anew over the tiles held unless they cover them already, and again if the
/// tiles change meanwhile. Whoever holds a tile another hold is still laying the meshes over
/// waits here until they cover it.
fn join(meshes: &Meshes) {
    let mut joined = meshes.joined.lock().expect("the join lock");
    loop {
        let started = std::time::Instant::now();
        let (changes, covered, tiles): (u64, BTreeSet<TileAt>, Vec<Arc<[TileLayer]>>) = {
            let held = meshes.held.read().expect("the held lock");
            (
                held.changes,
                held.tiles.keys().copied().collect(),
                held.tiles
                    .values()
                    .map(|tile| tile.layers.clone())
                    .collect(),
            )
        };
        if *joined == changes {
            return;
        }
        let laid: Vec<Arc<NavMesh>> = par::beside(|| {
            (0..meshes.meshes.len())
                .into_par_iter()
                .map(|kind| {
                    Arc::new(NavMesh::join(
                        meshes.bounds,
                        tiles.iter().map(|tile| &tile[kind]),
                    ))
                })
                .collect()
        });
        for (kind, mesh) in laid.into_iter().enumerate() {
            meshes.meshes[kind].store(mesh);
        }
        meshes.covered.store(Arc::new(covered));
        *joined = changes;
        bevy::log::debug!(
            "meshes over {} ground tiles in {:?}",
            tiles.len(),
            started.elapsed()
        );
    }
}

/// What each of `terrains` is underfoot, by its index in the area.
pub(super) fn underfoot(content: &Content, terrains: &[TerrainId]) -> Vec<Underfoot> {
    terrains
        .iter()
        .map(|terrain| {
            let def = terrain.get(content);
            Underfoot {
                walkable: def.walk == Walk::Walkable,
                footstep: def.surface.get(content).footstep,
            }
        })
        .collect()
}

/// Every part of every prop's footprint, where one blocks the ground.
pub(super) fn footprints<'a>(
    content: &Content,
    props: impl Iterator<Item = &'a PropPlacement>,
) -> Vec<Obstacle> {
    props
        .flat_map(|placed| {
            let def = placed.prop.get(content);
            def.footprint
                .outlines(placed.at, placed.yaw, placed.scale)
                .into_iter()
                .map(|outline| Obstacle {
                    outline,
                    placed: placed.clone(),
                })
        })
        .collect()
}

/// Which of the four meshes: the ground's for everyone, the wild's, the air's, the wild air's.
fn kind(wild: bool, flies: bool) -> usize {
    usize::from(wild) | usize::from(flies) << 1
}

/// The layers of the tile at `at`: the four everyone has, then one to float on a draught.
fn triangulate(area: &Area, at: TileAt) -> Arc<[TileLayer]> {
    let TileGround {
        tile,
        ground,
        zones,
    } = TileGround::of(area, at);
    let bounds = area.size.bounds();
    let radius = area.bodies.radius;
    let [walks, wild] =
        NavMesh::triangulate_sharing(tile, bounds, radius, &ground, [&[], &zones[..]]);
    let mut layers = vec![
        walks,
        wild,
        NavMesh::triangulate(tile, bounds, &[], radius),
        NavMesh::triangulate(tile, bounds, &zones, radius),
    ];
    layers.extend((0..area.meshes.draughts.len()).map(|draught| {
        NavMesh::triangulate(tile, bounds, &unfloatable(area, at, draught), radius)
    }));
    layers.into()
}

/// The outlines nothing drawing the draught at `draught` floats within on the tile at `at`: the
/// footprints of the props standing there, and the water too shallow for it.
fn unfloatable(area: &Area, at: TileAt, draught: usize) -> Vec<Vec<Pos<Meters>>> {
    let size = area.heights.size();
    let tile = at.rect(size);
    let reach = tile.inflate(area.bodies.radius.0, area.bodies.radius.0);
    let mut outlines = taken_within(area, reach);
    outlines.extend(
        size.tiles_within(tile.inflate(TILE_SIDE.0, TILE_SIDE.0))
            .flat_map(|near| shallow(area, near, draught).to_vec())
            .filter(|patch| patch.intersects(&reach))
            .map(|patch| corners(patch).to_vec()),
    );
    outlines
}

/// The outlines of the ground the props standing within `reach` take up: those placed and
/// scattered, and those the terrains' stands grow there.
fn taken_within(area: &Area, reach: Rect<Meters>) -> Vec<Vec<Pos<Meters>>> {
    let mut taken: Vec<Vec<Pos<Meters>>> = area
        .footprint_index
        .within(reach)
        .map(|footprint| area.footprints[footprint].outline.clone())
        .collect();
    taken.extend(area.stands.outlines_within(
        &area.paint,
        &area.scatter_clearing,
        area.size.bounds(),
        reach,
    ));
    taken
}

/// The patches of tile `at` whose water stands shallower than the draught at `draught`, computed
/// once, as the tiles meeting at a seam each triangulate the patches reaching across it.
fn shallow(area: &Area, at: TileAt, draught: usize) -> Arc<[Rect<Meters>]> {
    let key = (at, draught);
    if let Some(patches) = area
        .meshes
        .shallows
        .read()
        .expect("the shallows lock")
        .get(&key)
    {
        return patches.clone();
    }
    if let Err(problem) = area.heights.load(at) {
        bevy::log::warn!("ground tile {} doesn't load: {problem}", at.key().name());
    }
    if let Err(problem) = area.water.load(at) {
        bevy::log::warn!("water tile {} doesn't load: {problem}", at.key().name());
    }
    let grid = area.size.grid();
    let side = TILE_SIDE.0 as u32;
    let origin = CellPos::new((at.column * side) as i32, (at.row * side) as i32);
    let dims = GridSize::new(
        side.min(grid.width.saturating_sub(at.column * side)),
        side.min(grid.height.saturating_sub(at.row * side)),
    );
    let deep = area.meshes.draughts[draught];
    let cells: Vec<bool> = (0..dims.height)
        .flat_map(|y| (0..dims.width).map(move |x| (x, y)))
        .map(|(x, y)| {
            let cell = origin + CellPos::new(x as i32, y as i32).to_vector();
            let depth = area.water.depth_at(&area.heights, cell.bounds().center());
            depth <= Meters(0.0) || depth < deep
        })
        .collect();
    let patches: Arc<[Rect<Meters>]> = patches(origin, dims, &cells).into();
    area.meshes
        .shallows
        .write()
        .expect("the shallows lock")
        .entry(key)
        .or_insert(patches)
        .clone()
}

/// The ground of a tile as it is triangulated: its rect, the outlines no one walks within, and the
/// safe zones the wild keeps out of besides.
struct TileGround {
    tile: Rect<Meters>,
    ground: Vec<Vec<Pos<Meters>>>,
    zones: Vec<Vec<Pos<Meters>>>,
}

impl TileGround {
    fn of(area: &Area, at: TileAt) -> TileGround {
        let size = area.heights.size();
        let tile = at.rect(size);
        let reach = tile.inflate(area.bodies.radius.0, area.bodies.radius.0);
        let mut ground = taken_within(area, reach);
        ground.extend(
            size.tiles_within(tile.inflate(TILE_SIDE.0, TILE_SIDE.0))
                .flat_map(|near| blocked(area, near).to_vec())
                .filter(|patch| patch.intersects(&reach))
                .map(|patch| corners(patch).to_vec()),
        );
        let zones = area
            .safe_zones
            .iter()
            .map(|zone| corners(*zone).to_vec())
            .collect();
        TileGround {
            tile,
            ground,
            zones,
        }
    }
}

/// The patches of ground blocked on tile `at`, computed once: terrain that doesn't walk, ground
/// steeper than the area allows, and ground under water too deep to wade. A cell's steepness and
/// its water read the samples on its far edges, which on the tile's last row and column lie on the
/// next tiles, so those are loaded first: a patch must come out the same whenever it is asked
/// for, as the tiles meeting at a seam each triangulate the patches reaching across it.
fn blocked(area: &Area, at: TileAt) -> Arc<[Rect<Meters>]> {
    if let Some(patches) = area
        .meshes
        .patches
        .read()
        .expect("the patches lock")
        .get(&at)
    {
        return patches.clone();
    }
    let size = area.heights.size();
    let tile = at.rect(size);
    for near in size.tiles_within(Rect::new(tile.origin, tile.size + Size::new(1.0, 1.0))) {
        if let Err(problem) = area.heights.load(near) {
            bevy::log::warn!("ground tile {} doesn't load: {problem}", near.key().name());
        }
        if let Err(problem) = area.water.load(near) {
            bevy::log::warn!("water tile {} doesn't load: {problem}", near.key().name());
        }
    }
    if let Err(problem) = area.paint.load(at) {
        bevy::log::warn!("paint tile {} doesn't load: {problem}", at.key().name());
    }
    let grid = area.size.grid();
    let side = TILE_SIDE.0 as u32;
    let origin = CellPos::new((at.column * side) as i32, (at.row * side) as i32);
    let dims = GridSize::new(
        side.min(grid.width.saturating_sub(at.column * side)),
        side.min(grid.height.saturating_sub(at.row * side)),
    );
    let too_deep = |index: usize| {
        area.too_deep.is_some_and(|too_deep| {
            let (x, y) = (index as u32 % dims.width, index as u32 / dims.width);
            let cell = origin + CellPos::new(x as i32, y as i32).to_vector();
            area.water.depth_at(&area.heights, cell.bounds().center()) > too_deep
        })
    };
    let cells: Vec<bool> = area
        .paint
        .dominant_in(origin, dims)
        .into_iter()
        .zip(area.heights.steepest_in(origin, dims))
        .enumerate()
        .map(|(index, (terrain, slope))| {
            !area.underfoot_of(terrain).walkable || slope > area.max_slope || too_deep(index)
        })
        .collect();
    let patches: Arc<[Rect<Meters>]> = patches(origin, dims, &cells).into();
    area.meshes
        .patches
        .write()
        .expect("the patches lock")
        .entry(at)
        .or_insert(patches)
        .clone()
}

/// The blocked cells of a tile of `size` cells from `origin` as rectangles: each row's runs, and
/// runs alike on consecutive rows joined.
fn patches(origin: CellPos, size: GridSize, blocked: &[bool]) -> Vec<Rect<Meters>> {
    let (width, height) = (size.width as usize, size.height as usize);
    let mut patches: Vec<Rect<Meters>> = Vec::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            if !blocked[y * width + x] {
                x += 1;
                continue;
            }
            let start = x;
            while x < width && blocked[y * width + x] {
                x += 1;
            }
            let run = (origin + CellPos::new(start as i32, y as i32).to_vector())
                .bounds()
                .union(&(origin + CellPos::new(x as i32 - 1, y as i32).to_vector()).bounds());
            match patches.iter_mut().find(|patch| {
                patch.min_x() == run.min_x()
                    && patch.max_x() == run.max_x()
                    && patch.max_y() == run.min_y()
            }) {
                Some(above) => *above = above.union(&run),
                None => patches.push(run),
            }
        }
    }
    patches
}

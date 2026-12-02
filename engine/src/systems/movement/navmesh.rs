use crate::core::geometry::corners;
use crate::core::math::{Offset, Pos, Rect, Rng, Size};
use crate::core::spatial::SpatialIndex;
use crate::core::units::{MeterPos, Meters};
use bevy::math::DVec2;
use geo::{LineString, TriangulateEarcut};
use glam::Vec2;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay::{Overlay, ShapeType};
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::i_float::int::point::IntPoint;
use i_overlay::i_shape::int::shape::{IntContour, IntShape};
use polyanya::{Coords, Layer, Mesh, Polygon, Triangulation, Vertex};

/// Where an area walks: its bounds less everything that blocks, each grown by the walker's radius,
/// cut into convex polygons a straight line crosses freely and strung together where they share an
/// edge. A point is walkable when a polygon holds it; two points connect when their polygons do.
/// The mesh is laid in pieces, one to each stretch of tiles that meet, each in a frame of its own
/// near its ground, so a polygon far out in an area is as exact as one near its corner.
pub struct NavMesh {
    bounds: Rect<Meters>,
    pieces: Vec<Piece>,
}

/// One tile of ground triangulated on its own, in a frame at its corner, to join with its
/// neighbours into a mesh.
pub struct TileLayer {
    rect: Rect<Meters>,
    origin: DVec2,
    layer: Layer,
}

/// The tiles of a mesh that meet one another, joined: its polygons in a frame at `origin`, and the
/// same corners in the area's.
struct Piece {
    origin: DVec2,
    /// The ground its tiles cover.
    reach: Rect<Meters>,
    mesh: Mesh,
    /// Every polygon's corners one after another, each going round counter-clockwise: polygon `i`
    /// holds those from `starts[i]` up to `starts[i + 1]`.
    corners: Vec<Pos<Meters>>,
    starts: Vec<u32>,
    /// Each polygon's island, numbered among the whole mesh's.
    islands: Vec<Island>,
    /// The polygons by the ground they cover, so a clip or a search passes over only those near it.
    index: SpatialIndex,
    by_area: ByArea,
}

/// The polygons, each with the ground of every one up to it, so a draw by area halves its way to
/// a polygon rather than weighing them all.
struct ByArea {
    reach: Vec<f64>,
}

impl ByArea {
    fn of<'a>(count: usize, outline: impl Fn(usize) -> &'a [Pos<Meters>]) -> ByArea {
        let mut total = 0.0;
        let reach: Vec<f64> = (0..count)
            .map(|polygon| {
                total += area(outline(polygon));
                total
            })
            .collect();
        ByArea { reach }
    }

    fn total(&self) -> f64 {
        self.reach.last().copied().unwrap_or(0.0)
    }
}

/// A stretch of ground connected within itself and cut off from the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Island(usize);

impl Island {
    /// The island's number among its mesh's, counted from 0.
    pub fn index(self) -> usize {
        self.0
    }
}

impl TileLayer {
    /// The ground the layer covers: its tile, within the area's walkable bounds.
    pub fn rect(&self) -> Rect<Meters> {
        self.rect
    }
}

impl NavMesh {
    /// The ground of `tile`, within `bounds` shrunk by `radius`, less every obstacle reaching into
    /// it grown by `radius`, triangulated on its own: a point on the layer is a place a body of
    /// that radius fits, kept off an obstacle by at most a tenth of the radius more.
    pub fn triangulate(
        tile: Rect<Meters>,
        bounds: Rect<Meters>,
        obstacles: &[Vec<Pos<Meters>>],
        radius: Meters,
    ) -> TileLayer {
        let [layer] = NavMesh::triangulate_sharing(tile, bounds, radius, obstacles, [&[]]);
        layer
    }

    /// Layers of `tile` as [`NavMesh::triangulate`] lays them, each less the `shared` obstacles
    /// and its own besides: the shared ones are cut out once for them all.
    pub fn triangulate_sharing<const LAYERS: usize>(
        tile: Rect<Meters>,
        bounds: Rect<Meters>,
        radius: Meters,
        shared: &[Vec<Pos<Meters>>],
        own: [&[Vec<Pos<Meters>>]; LAYERS],
    ) -> [TileLayer; LAYERS] {
        let ground = bounds.inflate(-radius.0, -radius.0);
        let Some(rect) = tile.intersection(&ground).filter(|rect| !rect.is_empty()) else {
            return std::array::from_fn(|_| TileLayer {
                rect: Rect::zero(),
                origin: DVec2::ZERO,
                layer: Layer::default(),
            });
        };
        let frame = Frame {
            origin: vec2(rect.origin),
            clip: corners(rect.inflate(FRAME_MARGIN.0, FRAME_MARGIN.0)).to_vec(),
        };
        let grid = Grid::of(tile.size);
        let open = grid.less(
            vec![vec![
                grid.contour(&frame.local(corners(rect).map(vec2).to_vec())),
            ]],
            frame.within(reaching(shared, rect, radius)),
        );
        own.map(|obstacles| {
            let mut obstacles = frame.within(reaching(obstacles, rect, radius)).peekable();
            let layer = match obstacles.peek() {
                Some(_) => grid.triangulated(&grid.less(open.clone(), obstacles)),
                None => grid.triangulated(&open),
            };
            TileLayer {
                rect,
                origin: frame.origin,
                layer,
            }
        })
    }

    /// The mesh the tiles make, joined along the seams where they meet: a polygon's neighbours
    /// across a seam are the other tile's, and a seam no tile lies beyond is the mesh's edge.
    pub fn join<'a>(
        bounds: Rect<Meters>,
        tiles: impl IntoIterator<Item = &'a TileLayer>,
    ) -> NavMesh {
        let tiles: Vec<&TileLayer> = tiles
            .into_iter()
            .filter(|tile| !tile.rect.is_empty())
            .collect();
        let mut pieces = Vec::new();
        let mut first_island = 0;
        for stretch in stretches(&tiles) {
            let piece = Piece::join(&stretch, first_island);
            first_island += piece.island_count();
            pieces.push(piece);
        }
        NavMesh { bounds, pieces }
    }

    pub fn bounds(&self) -> Rect<Meters> {
        self.bounds
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.iter().all(|piece| piece.polygon_count() == 0)
    }

    /// The convex polygons the mesh is made of, each going round counter-clockwise.
    pub fn polygons(&self) -> impl Iterator<Item = &[Pos<Meters>]> {
        self.pieces
            .iter()
            .flat_map(|piece| (0..piece.polygon_count()).map(|polygon| piece.outline(polygon)))
    }

    pub fn walkable(&self, at: Pos<Meters>) -> bool {
        self.locate(at).is_some()
    }

    pub fn island(&self, at: Pos<Meters>) -> Option<Island> {
        self.locate(at)
            .map(|(piece, polygon)| self.pieces[piece].islands[polygon])
    }

    /// Whether a walk leads from `from` to `to`.
    pub fn connects(&self, from: Pos<Meters>, to: Pos<Meters>) -> bool {
        matches!((self.island(from), self.island(to)), (Some(a), Some(b)) if a == b)
    }

    /// Whether some of the mesh lies within `bounds`.
    pub fn covers(&self, bounds: Rect<Meters>) -> bool {
        self.pieces_near(bounds)
            .any(|piece| piece.pieces_within(bounds).next().is_some())
    }

    /// A point on each piece of the mesh within `bounds`, one per polygon the bounds cut.
    pub fn ground_within(&self, bounds: Rect<Meters>) -> Vec<Pos<Meters>> {
        self.pieces_near(bounds)
            .flat_map(|piece| piece.pieces_within(bounds))
            .map(|piece| centroid(&piece))
            .collect()
    }

    /// The corners of the shortest walk from `from` to `to`, `to` last, or none when no walk leads
    /// there. Each corner is a point to walk straight to from the one before.
    pub fn route(&self, from: Pos<Meters>, to: Pos<Meters>) -> Option<Vec<Pos<Meters>>> {
        let (piece, start) = self.place(from)?;
        let piece = &self.pieces[piece];
        let end = piece.place(to)?;
        let mut path = piece.mesh.path(start, end)?.path;
        path.pop();
        let mut corners: Vec<Pos<Meters>> = path.into_iter().map(|at| piece.pos(at)).collect();
        corners.push(to);
        Some(corners)
    }

    /// The point on the mesh nearest `at`: `at` itself when the mesh holds it.
    pub fn nearest(&self, at: Pos<Meters>) -> Option<Pos<Meters>> {
        if self.walkable(at) {
            return Some(at);
        }
        self.pieces
            .iter()
            .filter_map(|piece| piece.nearest(at))
            .min_by(|a, b| a.distance(at).0.total_cmp(&b.distance(at).0))
    }

    /// The nearest point on the mesh that `fits`, searched along rings `step` apart around `at`, so
    /// a body of radius `step / 2` finds a place that fits between those already taken.
    pub fn nearest_where(
        &self,
        at: Pos<Meters>,
        step: Meters,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        if let Some(nearest) = self.nearest(at)
            && fits(nearest)
        {
            return Some(nearest);
        }
        let reach = self
            .pieces
            .iter()
            .flat_map(|piece| corners(piece.reach))
            .map(|corner| corner.distance(at).0)
            .fold(0.0, f64::max);
        let mut ring = 1;
        loop {
            let radius = step.0 * ring as f64;
            if radius > reach {
                return None;
            }
            let count = ((std::f64::consts::TAU * radius / step.0).ceil() as usize).max(8);
            let found = (0..count)
                .map(|index| {
                    let angle = std::f64::consts::TAU * index as f64 / count as f64;
                    at + Offset::new(angle.cos() * radius, angle.sin() * radius)
                })
                .find(|&point| self.walkable(point) && fits(point));
            if found.is_some() {
                return found;
            }
            ring += 1;
        }
    }

    /// A point anywhere on the mesh that `fits`, each spot as likely as any other of the same size.
    pub fn random_point(
        &self,
        rng: &mut Rng,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        let mut total = 0.0;
        let reach: Vec<f64> = self
            .pieces
            .iter()
            .map(|piece| {
                total += piece.by_area.total();
                total
            })
            .collect();
        if total <= AREA_EPSILON {
            return None;
        }
        for _ in 0..DRAWS {
            let target = f64::from(rng.rand_float()) * total;
            let piece = reach
                .partition_point(|&reach| reach < target)
                .min(reach.len() - 1);
            if let Some(point) = self.pieces[piece].draw_by_area(rng)
                && fits(point)
            {
                return Some(point);
            }
        }
        None
    }

    /// A point within `bounds` that `fits`, each spot as likely as any other of the same size:
    /// drawn over the bounds and kept where the mesh walks, which costs next to nothing where the
    /// mesh covers much of them, else drawn over the mesh's ground cut to them.
    pub fn random_point_within(
        &self,
        rng: &mut Rng,
        bounds: Rect<Meters>,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        (0..DRAWS)
            .map(|_| {
                bounds.origin
                    + Offset::new(
                        f64::from(rng.rand_float()) * bounds.width(),
                        f64::from(rng.rand_float()) * bounds.height(),
                    )
            })
            .find(|&at| self.walkable(at) && fits(at))
            .or_else(|| Self::draw_on(rng, self.clipped(&corners(bounds), |_| true), fits))
    }

    /// The ground within `radius` of `center` an actor at `from` can reach, as triangles to draw
    /// a spot from.
    pub fn reachable_near(
        &self,
        from: Pos<Meters>,
        center: Pos<Meters>,
        radius: Meters,
    ) -> Vec<[Pos<Meters>; 3]> {
        let Some(island) = self.island(from) else {
            return Vec::new();
        };
        self.clipped(&circle_outline(center, radius), |reached| reached == island)
    }

    /// The ground within `bounds` an actor at `from` can reach, as triangles to draw a spot from.
    pub fn reachable_within(
        &self,
        from: Pos<Meters>,
        bounds: Rect<Meters>,
    ) -> Vec<[Pos<Meters>; 3]> {
        let Some(island) = self.island(from) else {
            return Vec::new();
        };
        self.clipped(&corners(bounds), |reached| reached == island)
    }

    /// A spot that `fits` on `ground`, each as likely as any other of the same size; none when the
    /// draws keep missing or there is no ground to draw from.
    pub fn draw_on(
        rng: &mut Rng,
        ground: impl IntoIterator<Item = [Pos<Meters>; 3]>,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        let mut total = 0.0;
        let weighted: Vec<([Pos<Meters>; 3], f64)> = ground
            .into_iter()
            .map(|corners| (corners, area(&corners)))
            .filter(|(_, area)| *area > AREA_EPSILON)
            .map(|(corners, area)| {
                total += area;
                (corners, total)
            })
            .collect();
        if weighted.is_empty() {
            return None;
        }
        for _ in 0..DRAWS {
            let target = f64::from(rng.rand_float()) * total;
            let index = weighted
                .partition_point(|(_, cumulative)| *cumulative < target)
                .min(weighted.len() - 1);
            let point = point_in(rng, weighted[index].0);
            if fits(point) {
                return Some(point);
            }
        }
        None
    }

    /// How many islands the mesh holds.
    pub fn island_count(&self) -> usize {
        self.pieces.iter().map(Piece::island_count).sum()
    }

    /// Every corner of every polygon, with the island the polygon lies on.
    pub fn corners_by_island(&self) -> impl Iterator<Item = (Pos<Meters>, Island)> + '_ {
        self.pieces.iter().flat_map(|piece| {
            (0..piece.polygon_count()).flat_map(move |polygon| {
                piece
                    .outline(polygon)
                    .iter()
                    .map(move |corner| (*corner, piece.islands[polygon]))
            })
        })
    }

    /// The piece and polygon holding `at`, or the nearest within the fuzz.
    fn locate(&self, at: Pos<Meters>) -> Option<(usize, usize)> {
        self.place(at)
            .map(|(piece, coords)| (piece, (coords.polygon() & POLYGON_BITS) as usize))
    }

    /// `at` placed on the piece of the mesh that holds it.
    fn place(&self, at: Pos<Meters>) -> Option<(usize, Coords)> {
        if !self.bounds.contains(at) {
            return None;
        }
        self.pieces
            .iter()
            .enumerate()
            .filter(|(_, piece)| piece.near(at))
            .find_map(|(index, piece)| piece.place(at).map(|coords| (index, coords)))
    }

    fn pieces_near(&self, bounds: Rect<Meters>) -> impl Iterator<Item = &Piece> {
        self.pieces
            .iter()
            .filter(move |piece| piece.reach.intersects(&bounds))
    }

    /// The polygons on the islands `kept`, cut down to the convex `clip`, as triangles.
    fn clipped(
        &self,
        clip: &[Pos<Meters>],
        kept: impl Fn(Island) -> bool,
    ) -> Vec<[Pos<Meters>; 3]> {
        let reach = Rect::from_points(clip.iter().copied());
        self.pieces_near(reach)
            .flat_map(|piece| {
                piece
                    .polygons_within(reach)
                    .filter(|&polygon| kept(piece.islands[polygon]))
                    .flat_map(|polygon| {
                        let piece = clip_polygon(piece.outline(polygon), clip);
                        fan(&piece).collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

impl Piece {
    /// The `tiles`, which meet one another, joined in a frame at the first one's corner, their
    /// islands numbered from `first_island`.
    fn join(tiles: &[&TileLayer], first_island: usize) -> Piece {
        let origin = tiles.first().map_or(DVec2::ZERO, |tile| tile.origin);
        let seams = |along: fn(&Rect<Meters>) -> [f64; 2], at: f64| {
            let mut seams: Vec<f64> = tiles
                .iter()
                .flat_map(|tile| along(&tile.rect))
                .map(|seam| f64::from((seam - at) as f32))
                .collect();
            seams.sort_by(f64::total_cmp);
            seams.dedup();
            seams
        };
        let seams_x = seams(|rect| [rect.min_x(), rect.max_x()], origin.x);
        let seams_y = seams(|rect| [rect.min_y(), rect.max_y()], origin.y);
        let mut mesh = Mesh {
            layers: vec![joined(
                tiles.iter().map(|tile| (&tile.layer, tile.origin - origin)),
                &seams_x,
                &seams_y,
            )],
            ..Default::default()
        };
        mesh.reorder_neighbors_ccw_and_fix_corners();
        mesh.update_is_one_way();
        mesh.merge_polygons();
        fit(&mut mesh.layers[0]);
        mesh.search_delta = LOCATE_FUZZ / (LOCATE_RINGS - 1) as f32;
        mesh.search_steps = LOCATE_RINGS;
        mesh.bake();
        let layer = &mesh.layers[0];
        let mut corners: Vec<Pos<Meters>> = Vec::new();
        let mut starts: Vec<u32> = Vec::with_capacity(layer.polygons.len() + 1);
        let at = |coords: Vec2| {
            Pos::new(
                origin.x + f64::from(coords.x),
                origin.y + f64::from(coords.y),
            )
        };
        for polygon in &layer.polygons {
            starts.push(corners.len() as u32);
            corners.extend(
                polygon
                    .vertices
                    .iter()
                    .map(|&vertex| at(layer.vertices[vertex as usize].coords)),
            );
        }
        starts.push(corners.len() as u32);
        let islands: Vec<Island> = islands(layer)
            .into_iter()
            .map(|island| Island(first_island + island.0))
            .collect();
        let outline =
            |polygon: usize| &corners[starts[polygon] as usize..starts[polygon + 1] as usize];
        let count = starts.len() - 1;
        let mut index = SpatialIndex::new(POLYGON_CELL);
        index.refile((0..count).map(|polygon| Rect::from_points(outline(polygon))));
        let by_area = ByArea::of(count, outline);
        let reach = tiles
            .iter()
            .map(|tile| tile.rect)
            .reduce(|reach, rect| reach.union(&rect))
            .unwrap_or_else(Rect::zero);
        Piece {
            origin,
            reach,
            mesh,
            corners,
            starts,
            islands,
            index,
            by_area,
        }
    }

    fn island_count(&self) -> usize {
        let mut islands: Vec<usize> = self.islands.iter().map(|island| island.0).collect();
        islands.sort_unstable();
        islands.dedup();
        islands.len()
    }

    /// Whether `at` lies within the piece's ground, or the fuzz past it.
    fn near(&self, at: Pos<Meters>) -> bool {
        let fuzz = f64::from(LOCATE_FUZZ);
        self.reach.inflate(fuzz, fuzz).contains(at)
    }

    /// `at` placed on the piece with the polygon that holds it, which a route is given outright:
    /// left to find the polygon itself, the search misses a point lying on a polygon's corner, and
    /// a walk to a corner the mesh holds would never be found.
    fn place(&self, at: Pos<Meters>) -> Option<Coords> {
        if !self.near(at) {
            return None;
        }
        let at = Vec2::new((at.x - self.origin.x) as f32, (at.y - self.origin.y) as f32);
        self.mesh
            .get_point_layer(at)
            .first()
            .copied()
            .or_else(|| self.mesh.get_closest_point(at))
    }

    fn pos(&self, at: Vec2) -> Pos<Meters> {
        Pos::new(
            self.origin.x + f64::from(at.x),
            self.origin.y + f64::from(at.y),
        )
    }

    /// The point on the piece nearest `at`, searched out from it in squares doubling until one
    /// holds the whole piece.
    fn nearest(&self, at: Pos<Meters>) -> Option<Pos<Meters>> {
        let mut within = POLYGON_CELL;
        loop {
            let reach = Rect::from_points([
                at - Offset::new(within.0, within.0),
                at + Offset::new(within.0, within.0),
            ]);
            let found = self
                .polygons_within(reach)
                .flat_map(|polygon| edges(self.outline(polygon)))
                .map(|(a, b)| closest_on_segment(a, b, at))
                .min_by(|a, b| a.distance(at).0.total_cmp(&b.distance(at).0));
            match found {
                Some(point) if point.distance(at) <= within => return Some(point),
                _ if reach.contains_rect(&self.reach) => return found,
                _ => within = Meters(within.0 * 2.0),
            }
        }
    }

    /// Each polygon's part within `bounds`, of those the bounds cut.
    fn pieces_within(&self, bounds: Rect<Meters>) -> impl Iterator<Item = Vec<Pos<Meters>>> + '_ {
        let clip = corners(bounds);
        self.polygons_within(bounds).filter_map(move |polygon| {
            let piece = clip_polygon(self.outline(polygon), &clip);
            (area(&piece) > AREA_EPSILON).then_some(piece)
        })
    }

    /// The polygons that may reach into `reach`, each once.
    fn polygons_within(&self, reach: Rect<Meters>) -> impl Iterator<Item = usize> + '_ {
        self.index.within(reach)
    }

    fn polygon_count(&self) -> usize {
        self.starts.len().saturating_sub(1)
    }

    fn outline(&self, polygon: usize) -> &[Pos<Meters>] {
        &self.corners[self.starts[polygon] as usize..self.starts[polygon + 1] as usize]
    }

    /// A point on the piece, each spot as likely as any other of the same size.
    fn draw_by_area(&self, rng: &mut Rng) -> Option<Pos<Meters>> {
        let reach = &self.by_area.reach;
        let target = f64::from(rng.rand_float()) * self.by_area.total();
        let polygon = reach
            .partition_point(|&reach| reach < target)
            .min(reach.len().checked_sub(1)?);
        point_in_outline(rng, self.outline(polygon))
    }
}

/// The tiles in stretches that meet one another, each in the order the tiles came.
fn stretches<'a>(tiles: &[&'a TileLayer]) -> Vec<Vec<&'a TileLayer>> {
    let mut parent: Vec<usize> = (0..tiles.len()).collect();
    fn root(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    let mut by_place: Vec<usize> = (0..tiles.len()).collect();
    by_place.sort_by(|&a, &b| tiles[a].rect.min_x().total_cmp(&tiles[b].rect.min_x()));
    for (at, &a) in by_place.iter().enumerate() {
        let touching = tiles[a].rect.inflate(SEAM_SNAP, SEAM_SNAP);
        for &b in &by_place[at + 1..] {
            if tiles[b].rect.min_x() > touching.max_x() {
                break;
            }
            if touching.intersects(&tiles[b].rect) {
                let (a, b) = (root(&mut parent, a), root(&mut parent, b));
                if a != b {
                    parent[b] = a;
                }
            }
        }
    }
    let mut stretches: Vec<Vec<&TileLayer>> = Vec::new();
    let mut numbered: Vec<Option<usize>> = vec![None; tiles.len()];
    for (index, tile) in tiles.iter().enumerate() {
        let root = root(&mut parent, index);
        let stretch = *numbered[root].get_or_insert_with(|| {
            stretches.push(Vec::new());
            stretches.len() - 1
        });
        stretches[stretch].push(tile);
    }
    stretches
}

/// A tile's frame: its corner, and the ground round it that an obstacle is cut to before it is
/// put in the frame, so whatever reaches in from afar lands on the frame's grid.
struct Frame {
    origin: DVec2,
    clip: Vec<Pos<Meters>>,
}

impl Frame {
    fn local(&self, outline: Vec<DVec2>) -> Vec<DVec2> {
        outline.into_iter().map(|at| at - self.origin).collect()
    }

    fn within<'a>(
        &'a self,
        outlines: impl Iterator<Item = Vec<DVec2>> + 'a,
    ) -> impl Iterator<Item = Vec<DVec2>> + 'a {
        outlines.filter_map(move |outline| {
            let outline: Vec<Pos<Meters>> =
                outline.into_iter().map(|at| Pos::new(at.x, at.y)).collect();
            let cut = clip_polygon(&outline, &self.clip);
            (cut.len() >= 3).then(|| self.local(cut.into_iter().map(vec2).collect()))
        })
    }
}

/// How far off the mesh a point may lie and still count as on it, and be routed from or to, searched
/// along rings out to there.
const LOCATE_FUZZ: f32 = 0.05;
const LOCATE_RINGS: u32 = 3;
const POLYGON_BITS: u32 = 0x00FF_FFFF;
const AREA_EPSILON: f64 = 1e-6;
const DRAWS: usize = 32;
const POLYGON_CELL: Meters = Meters(16.0);
const CIRCLE_SIDES: usize = 24;
/// How far past a tile its frame keeps what an obstacle reaching into it covers.
const FRAME_MARGIN: Meters = Meters(1.0);
/// How far off a seam a vertex may land through the arithmetic and still be the seam's: both tiles
/// cut the same outline at the same seam, so their vertices there differ by the rounding alone,
/// far under a millimetre.
pub const SEAM_SNAP: f64 = 1e-3;
/// How far past the walker's radius a grown obstacle may reach, as a share of the radius.
const OVERREACH: f64 = 0.1;

/// The layer's lists trimmed to what they hold: built by pushing, they keep room for as much again.
fn fit(layer: &mut Layer) {
    for vertex in &mut layer.vertices {
        vertex.polygons.shrink_to_fit();
    }
    for polygon in &mut layer.polygons {
        polygon.vertices.shrink_to_fit();
    }
    layer.vertices.shrink_to_fit();
    layer.polygons.shrink_to_fit();
}

/// The tiles as one layer: every vertex on a seam snapped onto it and shared by the tiles meeting
/// there, so the polygons on both sides neighbour each other through it.
fn joined<'a>(
    tiles: impl Iterator<Item = (&'a Layer, DVec2)>,
    seams_x: &[f64],
    seams_y: &[f64],
) -> Layer {
    let Layer {
        mut vertices,
        mut polygons,
        ..
    } = beside(tiles);
    for vertex in &mut vertices {
        let coords = &mut vertex.coords;
        if let Some(seam) = seams_x
            .iter()
            .find(|x| (f64::from(coords.x) - *x).abs() <= SEAM_SNAP)
        {
            coords.x = *seam as f32;
        }
        if let Some(seam) = seams_y
            .iter()
            .find(|y| (f64::from(coords.y) - *y).abs() <= SEAM_SNAP)
        {
            coords.y = *seam as f32;
        }
    }
    let mut parent: Vec<usize> = (0..vertices.len()).collect();
    fn root(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    let same_along = |seams: &[f64], across: fn(&Vertex) -> f64, along: fn(&Vertex) -> f64| {
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        for seam in seams {
            let mut on_it: Vec<usize> = (0..vertices.len())
                .filter(|&index| across(&vertices[index]) == *seam)
                .collect();
            on_it.sort_by(|a, b| along(&vertices[*a]).total_cmp(&along(&vertices[*b])));
            pairs.extend(
                on_it
                    .windows(2)
                    .filter(|pair| {
                        along(&vertices[pair[1]]) - along(&vertices[pair[0]]) <= SEAM_SNAP
                    })
                    .map(|pair| (pair[0], pair[1])),
            );
        }
        pairs
    };
    let mut pairs = same_along(
        seams_x,
        |v| f64::from(v.coords.x),
        |v| f64::from(v.coords.y),
    );
    pairs.extend(same_along(
        seams_y,
        |v| f64::from(v.coords.y),
        |v| f64::from(v.coords.x),
    ));
    for (a, b) in pairs {
        let (a, b) = (root(&mut parent, a), root(&mut parent, b));
        if a != b {
            parent[a] = b;
        }
    }
    let mut renumbered: Vec<Option<u32>> = vec![None; vertices.len()];
    let mut shared: Vec<Vertex> = Vec::new();
    for (index, vertex) in vertices.into_iter().enumerate() {
        let root = root(&mut parent, index);
        match renumbered[root] {
            Some(kept) => shared[kept as usize]
                .polygons
                .extend(vertex.polygons.into_iter().filter(|p| *p != u32::MAX)),
            None => {
                renumbered[root] = Some(shared.len() as u32);
                shared.push(vertex);
            }
        }
    }
    for polygon in &mut polygons {
        for vertex in &mut polygon.vertices {
            *vertex = renumbered[root(&mut parent, *vertex as usize)].expect("a renumbered vertex");
        }
    }
    let mut layer = Layer::default();
    layer.vertices = shared;
    layer.polygons = polygons;
    layer
}

/// The layers as one, each beside the others and moved by its offset: no vertex is shared between
/// two of them.
fn beside<'a>(layers: impl Iterator<Item = (&'a Layer, DVec2)>) -> Layer {
    let mut all = Layer::default();
    for (layer, offset) in layers {
        let (first_vertex, first_polygon) = (all.vertices.len() as u32, all.polygons.len() as u32);
        all.polygons.extend(layer.polygons.iter().map(|polygon| {
            Polygon::new(
                polygon.vertices.iter().map(|v| v + first_vertex).collect(),
                polygon.is_one_way,
            )
        }));
        let moved = |at: Vec2| {
            Vec2::new(
                (f64::from(at.x) + offset.x) as f32,
                (f64::from(at.y) + offset.y) as f32,
            )
        };
        all.vertices.extend(layer.vertices.iter().map(|vertex| {
            Vertex::new(
                moved(vertex.coords),
                vertex
                    .polygons
                    .iter()
                    .map(|p| {
                        if *p == u32::MAX {
                            *p
                        } else {
                            p + first_polygon
                        }
                    })
                    .collect(),
            )
        }));
    }
    all
}

/// The finest grid a float holds every point of exactly, anywhere within a tile's frame. Ground is
/// cut on it in whole numbers, where no rounding makes two outlines cross, and what is left of it
/// comes back as the very floats: a triangulation is only ever handed outlines that keep clear of
/// each other, which is all it lays reliably.
struct Grid {
    cells_per_meter: f64,
}

impl Grid {
    /// The grid of the frame of a tile of `size`, reaching past it by the frame's margin.
    fn of(size: Size<Meters>) -> Grid {
        let farthest = (size.width.max(size.height) + FRAME_MARGIN.0).max(1.0);
        Grid {
            cells_per_meter: 2f64.powi(f32::MANTISSA_DIGITS as i32 - farthest.log2().ceil() as i32),
        }
    }

    fn contour(&self, outline: &[DVec2]) -> IntContour {
        outline
            .iter()
            .map(|at| {
                let cell = (*at * self.cells_per_meter).round();
                IntPoint::new(cell.x as i32, cell.y as i32)
            })
            .collect()
    }

    /// The `open` ground less what the `obstacles`, each going round counter-clockwise, cover.
    fn less(
        &self,
        open: Vec<IntShape>,
        obstacles: impl Iterator<Item = Vec<DVec2>>,
    ) -> Vec<IntShape> {
        let obstacles: Vec<IntContour> = obstacles.map(|outline| self.contour(&outline)).collect();
        if obstacles.is_empty() {
            return open;
        }
        let edges = open.iter().flatten().chain(&obstacles).map(Vec::len).sum();
        let mut overlay = Overlay::new(edges);
        overlay.add_shapes(&open, ShapeType::Subject);
        overlay.add_contours(&obstacles, ShapeType::Clip);
        overlay.overlay(OverlayRule::Difference, FillRule::NonZero)
    }

    /// The `open` ground in triangles, each stretch of it triangulated on its own.
    fn triangulated(&self, open: &[IntShape]) -> Layer {
        let ring = |contour: &IntContour| {
            LineString::from_iter(contour.iter().map(|at| {
                (
                    (f64::from(at.x) / self.cells_per_meter) as f32,
                    (f64::from(at.y) / self.cells_per_meter) as f32,
                )
            }))
        };
        let mut stretches: Vec<Layer> = open
            .iter()
            .filter_map(|stretch| {
                let (outer, holes) = stretch.split_first()?;
                let ground = geo::Polygon::new(ring(outer), holes.iter().map(ring).collect());
                Some(Triangulation::from_geo_polygon(ground).as_layer())
            })
            .collect();
        match stretches.len() {
            1 => stretches.remove(0),
            _ => beside(stretches.iter().map(|stretch| (stretch, DVec2::ZERO))),
        }
    }
}

fn vec2(at: Pos<Meters>) -> DVec2 {
    DVec2::new(at.x, at.y)
}

/// Each polygon's island, polygons sharing a vertex sharing an island.
fn islands(layer: &polyanya::Layer) -> Vec<Island> {
    let count = layer.polygons.len();
    let mut parent: Vec<usize> = (0..count).collect();
    fn root(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    for vertex in &layer.vertices {
        let mut shared = vertex.polygons.iter().filter(|&&p| p != u32::MAX);
        if let Some(&first) = shared.next() {
            for &other in shared {
                let (a, b) = (
                    root(&mut parent, first as usize),
                    root(&mut parent, other as usize),
                );
                if a != b {
                    parent[a] = b;
                }
            }
        }
    }
    let mut numbered: Vec<Option<usize>> = vec![None; count];
    let mut next = 0;
    (0..count)
        .map(|index| {
            let root = root(&mut parent, index);
            let island = *numbered[root].get_or_insert_with(|| {
                next += 1;
                next - 1
            });
            Island(island)
        })
        .collect()
}

/// A convex outline as triangles fanned from its first corner.
fn fan(outline: &[Pos<Meters>]) -> impl Iterator<Item = [Pos<Meters>; 3]> + '_ {
    let first = outline.first().copied();
    outline
        .windows(2)
        .skip(1)
        .filter_map(move |pair| Some([first?, pair[0], pair[1]]))
}

fn edges(outline: &[Pos<Meters>]) -> impl Iterator<Item = (Pos<Meters>, Pos<Meters>)> + '_ {
    outline
        .iter()
        .zip(outline.iter().cycle().skip(1))
        .map(|(&a, &b)| (a, b))
}

fn area(outline: &[Pos<Meters>]) -> f64 {
    edges(outline)
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum::<f64>()
        .abs()
        / 2.0
}

fn centroid(outline: &[Pos<Meters>]) -> Pos<Meters> {
    let sum = outline
        .iter()
        .fold(Offset::zero(), |sum, point| sum + point.to_vector());
    Pos::origin() + sum / outline.len().max(1) as f64
}

fn closest_on_segment(a: Pos<Meters>, b: Pos<Meters>, at: Pos<Meters>) -> Pos<Meters> {
    let along = b - a;
    let length2 = along.square_length();
    if length2 < f64::EPSILON {
        return a;
    }
    let t = ((at - a).dot(along) / length2).clamp(0.0, 1.0);
    a + along * t
}

fn circle_outline(center: Pos<Meters>, radius: Meters) -> Vec<Pos<Meters>> {
    (0..CIRCLE_SIDES)
        .map(|side| {
            let angle = std::f64::consts::TAU * side as f64 / CIRCLE_SIDES as f64;
            center + Offset::new(angle.cos() * radius.0, angle.sin() * radius.0)
        })
        .collect()
}

/// `subject` cut down to the convex `clip`, by Sutherland–Hodgman.
fn clip_polygon(subject: &[Pos<Meters>], clip: &[Pos<Meters>]) -> Vec<Pos<Meters>> {
    let orientation = edges(clip)
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum::<f64>()
        .signum();
    let inside = |a: Pos<Meters>, b: Pos<Meters>, p: Pos<Meters>| {
        ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)) * orientation >= 0.0
    };
    let mut output = subject.to_vec();
    for (a, b) in edges(clip) {
        let input = std::mem::take(&mut output);
        if input.is_empty() {
            break;
        }
        for (previous, current) in edges(&input) {
            let (current_in, previous_in) = (inside(a, b, current), inside(a, b, previous));
            if current_in {
                if !previous_in {
                    output.push(intersection(previous, current, a, b));
                }
                output.push(current);
            } else if previous_in {
                output.push(intersection(previous, current, a, b));
            }
        }
    }
    output
}

fn intersection(p: Pos<Meters>, q: Pos<Meters>, a: Pos<Meters>, b: Pos<Meters>) -> Pos<Meters> {
    let (d1, d2) = (q - p, b - a);
    let cross = d1.x * d2.y - d1.y * d2.x;
    if cross.abs() < f64::EPSILON {
        return p;
    }
    let t = ((a.x - p.x) * d2.y - (a.y - p.y) * d2.x) / cross;
    p + d1 * t
}

/// A point in the convex outline, each spot as likely as any other of the same size.
fn point_in_outline(rng: &mut Rng, outline: &[Pos<Meters>]) -> Option<Pos<Meters>> {
    let total = area(outline);
    let target = f64::from(rng.rand_float()) * total;
    let mut covered = 0.0;
    let mut last = None;
    for corners in fan(outline) {
        last = Some(corners);
        covered += area(&corners);
        if covered >= target {
            break;
        }
    }
    last.map(|corners| point_in(rng, corners))
}

fn point_in(rng: &mut Rng, [a, b, c]: [Pos<Meters>; 3]) -> Pos<Meters> {
    let (r1, r2) = (
        f64::from(rng.rand_float()).sqrt(),
        f64::from(rng.rand_float()),
    );
    a + (b - a) * (r1 * (1.0 - r2)) + (c - a) * (r1 * r2)
}

/// The ground walkers `radius` round keep clear of around an obstacle of `outline`, as the outlines
/// that together hold it.
pub fn kept_clear(outline: &[Pos<Meters>], radius: Meters) -> Vec<Vec<Pos<Meters>>> {
    grown(outline, radius)
        .into_iter()
        .map(|grown| grown.into_iter().map(|at| Pos::new(at.x, at.y)).collect())
        .collect()
}

/// The outlines of `obstacles` that reach into `rect` once grown by `radius`, grown.
fn reaching<'a>(
    obstacles: &'a [Vec<Pos<Meters>>],
    rect: Rect<Meters>,
    radius: Meters,
) -> impl Iterator<Item = Vec<DVec2>> + 'a {
    obstacles
        .iter()
        .filter(|outline| outline.len() >= 3)
        .filter(move |outline| {
            Rect::from_points(outline.iter().copied())
                .inflate(radius.0, radius.0)
                .intersects(&rect)
        })
        .flat_map(move |outline| grown(outline, radius))
}

/// `outline` grown by `radius` all round, as outlines whose ground together holds every point
/// within `radius` of it and reaches at most a tenth of `radius` further. A convex outline grows
/// into one: its edges pushed out, its corners rounded by edges touching the rounding. Any other
/// grows as the triangles it splits into, the ground of their growths overlapping as theirs does.
fn grown(outline: &[Pos<Meters>], radius: Meters) -> Vec<Vec<DVec2>> {
    let mut points: Vec<DVec2> = outline.iter().copied().map(vec2).collect();
    points.dedup_by(|a, b| a.distance_squared(*b) < AREA_EPSILON);
    if points.len() > 1 && points[0].distance_squared(points[points.len() - 1]) < AREA_EPSILON {
        points.pop();
    }
    if points.len() < 3 {
        return Vec::new();
    }
    if signed_area(&points) < 0.0 {
        points.reverse();
    }
    if is_convex(&points) {
        return vec![grown_convex(&points, radius.0)];
    }
    let polygon = geo::Polygon::new(
        points.iter().map(|point| (point.x, point.y)).collect(),
        Vec::new(),
    );
    polygon
        .earcut_triangles_iter()
        .filter_map(|triangle| {
            let mut corners = triangle
                .to_array()
                .map(|corner| DVec2::new(corner.x, corner.y))
                .to_vec();
            let area = signed_area(&corners);
            if area.abs() < AREA_EPSILON {
                return None;
            }
            if area < 0.0 {
                corners.reverse();
            }
            Some(grown_convex(&corners, radius.0))
        })
        .collect()
}

/// The convex, counter-clockwise `corners` grown by `radius`: every edge of the growth lies on a
/// line touching the rounded outline `radius` out, and every corner of it lies at most a tenth of
/// `radius` further, with as few corners as that allows.
fn grown_convex(corners: &[DVec2], radius: f64) -> Vec<DVec2> {
    let farthest = radius * (1.0 + OVERREACH);
    let widest_step = 2.0 * (1.0 / (1.0 + OVERREACH)).acos();
    let outward = |from: DVec2, to: DVec2| {
        let along = (to - from).normalize_or_zero();
        DVec2::new(along.y, -along.x)
    };
    let count = corners.len();
    let mut touching: Vec<Line> = Vec::with_capacity(count * 2);
    for at in 0..count {
        let before = corners[(at + count - 1) % count];
        let corner = corners[at];
        let after = corners[(at + 1) % count];
        let (from, to) = (outward(before, corner), outward(corner, after));
        let turn = from.perp_dot(to).atan2(from.dot(to)).max(0.0);
        let steps = (turn / widest_step).floor() as usize;
        let start = from.y.atan2(from.x);
        touching.extend((1..=steps).map(|index| {
            let angle = start + turn * index as f64 / (steps + 1) as f64;
            let normal = DVec2::new(angle.cos(), angle.sin());
            Line {
                through: corner + normal * radius,
                normal,
            }
        }));
        touching.push(Line {
            through: corner + to * radius,
            normal: to,
        });
    }
    let reaches =
        |point: Option<DVec2>| point.is_some_and(|point| beyond(corners, point) <= farthest);
    let mut at = 0;
    while touching.len() > 3 && at < touching.len() {
        let next = (at + 2) % touching.len();
        if reaches(touching[at].meeting(&touching[next])) {
            let dropped = (at + 1) % touching.len();
            touching.remove(dropped);
            if dropped < at {
                at -= 1;
            }
        } else {
            at += 1;
        }
    }
    (0..touching.len())
        .filter_map(|at| touching[at].meeting(&touching[(at + 1) % touching.len()]))
        .collect()
}

/// A straight line, by a point on it and the way it faces.
struct Line {
    through: DVec2,
    normal: DVec2,
}

impl Line {
    /// Where the line crosses `other`; none when they run alike or turn back on each other.
    fn meeting(&self, other: &Line) -> Option<DVec2> {
        let turn = self.normal.perp_dot(other.normal);
        if turn <= AREA_EPSILON {
            return None;
        }
        let along = self.normal.perp();
        let t = (other.through - self.through).dot(other.normal) / along.dot(other.normal);
        Some(self.through + along * t)
    }
}

/// How far `point` lies outside the convex, counter-clockwise `corners`.
fn beyond(corners: &[DVec2], point: DVec2) -> f64 {
    let count = corners.len();
    (0..count)
        .map(|at| {
            let (a, b) = (corners[at], corners[(at + 1) % count]);
            let along = b - a;
            let t = ((point - a).dot(along) / along.length_squared()).clamp(0.0, 1.0);
            point.distance(a + along * t)
        })
        .fold(f64::INFINITY, f64::min)
}

fn signed_area(points: &[DVec2]) -> f64 {
    (0..points.len())
        .map(|at| points[at].perp_dot(points[(at + 1) % points.len()]))
        .sum::<f64>()
        / 2.0
}

fn is_convex(points: &[DVec2]) -> bool {
    let count = points.len();
    (0..count).all(|at| {
        let (a, b, c) = (
            points[at],
            points[(at + 1) % count],
            points[(at + 2) % count],
        );
        (b - a).perp_dot(c - b) >= -AREA_EPSILON
    })
}

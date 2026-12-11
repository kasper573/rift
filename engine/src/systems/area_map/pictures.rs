//! The pictures of the ground the maps show: each square of an area drawn as the maps look at it
//! (see [`super::drawn`]), and kept to read again. The squares come in levels as a slippy map's
//! do: each level up covers twice as far each way in the same pixels. Until a square's picture is
//! there, the map shows what it holds of another level, or else the bare ground's colour, and the
//! square's picture fades in over it once it is. A square drawn again fades in over its picture
//! before.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use bevy_egui::{EguiTextureHandle, EguiUserTextures};
use image::{RgbaImage, imageops};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ui::egui;

use super::drawn::{self, Planning};
use super::survey::Survey;
use crate::core::content::Content;
use crate::core::gui;
use crate::core::math::{Pos, Rect};
use crate::core::render::transition::ActiveTransition;
use crate::core::timeline;
use crate::core::units::{MeterSize, Meters};
use crate::core::work::{THREADS_BEHIND, Work, WorkKind, WorkStep};
use crate::systems::area::{self, Area, AreaDef, AreaId};

/// The surveys the maps of an area are drawn from made.
pub static SURVEYING: WorkKind = WorkKind::new("Surveying the map", WorkStep::Drawing);
/// The squares a map shows drawn.
pub static DRAWING: WorkKind = WorkKind::new("Drawing map squares", WorkStep::Drawing);
/// The squares a map may come to show drawn behind the view.
pub static DRAWING_AHEAD: WorkKind = WorkKind::new("Drawing map squares ahead", WorkStep::Refining);

/// How many pixels a picture of a square is across, and down.
pub const MAP_PICTURE_PIXELS: u32 = 512;

/// How many pixels of a picture of the sharpest level a metre spans.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(transparent)]
pub struct MapDetail(pub f32);

/// A square of an area's ground as the map shows it from above: its level, and which square of
/// that level, counted from the ground's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MapTile {
    pub level: u8,
    pub column: u32,
    pub row: u32,
}

impl MapTile {
    /// The square's name in its folder of pictures, `<level>_<column>_<row>`.
    pub fn key(self) -> String {
        format!("{}_{}_{}", self.level, self.column, self.row)
    }

    /// The square named `key`, written as [`MapTile::key`] writes it.
    pub fn from_key(key: &str) -> Option<MapTile> {
        let mut numbers = key.split('_');
        let tile = MapTile {
            level: numbers.next()?.parse().ok()?,
            column: numbers.next()?.parse().ok()?,
            row: numbers.next()?.parse().ok()?,
        };
        (tile.key() == key).then_some(tile)
    }

    /// How far a square of `level` reaches each way.
    pub fn side(level: u8, detail: MapDetail) -> Meters {
        Meters(f64::from(MAP_PICTURE_PIXELS) / f64::from(detail.0) * f64::from(level).exp2())
    }

    /// The square of `level` that `at` lies in.
    pub fn at(level: u8, at: Pos<Meters>, detail: MapDetail) -> MapTile {
        let side = MapTile::side(level, detail).0;
        MapTile {
            level,
            column: (at.x / side).floor().max(0.0) as u32,
            row: (at.y / side).floor().max(0.0) as u32,
        }
    }

    /// The square of the level above that this one is a quarter of.
    pub fn parent(self) -> MapTile {
        MapTile {
            level: self.level + 1,
            column: self.column / 2,
            row: self.row / 2,
        }
    }

    /// The first square of `level`, as squares are ordered: every square of a level comes
    /// before every square of the levels above it.
    pub fn first_of(level: u8) -> MapTile {
        MapTile {
            level,
            column: 0,
            row: 0,
        }
    }

    pub fn rect(self, detail: MapDetail) -> Rect<Meters> {
        let side = MapTile::side(self.level, detail).0;
        Rect::new(
            Pos::new(f64::from(self.column) * side, f64::from(self.row) * side),
            euclid::Size2D::new(side, side),
        )
    }

    /// The squares of `level` reaching into `rect`, as far as `bounds` holds ground.
    pub fn within(
        level: u8,
        rect: Rect<Meters>,
        bounds: Rect<Meters>,
        detail: MapDetail,
    ) -> Vec<MapTile> {
        let Some(held) = rect.intersection(&bounds) else {
            return Vec::new();
        };
        let side = MapTile::side(level, detail).0;
        let first = |at: f64| (at / side).floor().max(0.0) as u32;
        let last = |at: f64| ((at / side).ceil().max(1.0) as u32) - 1;
        let (columns, rows) = (
            first(held.min_x())..=last(held.max_x()),
            first(held.min_y())..=last(held.max_y()),
        );
        rows.flat_map(|row| {
            columns
                .clone()
                .map(move |column| MapTile { level, column, row })
        })
        .collect()
    }

    /// The coarsest level whose pixels are still no larger than the screen's at
    /// `pixels_per_meter`, so the picture never shows blurrier than the screen could; no higher
    /// than `most`.
    pub fn level_for(detail: MapDetail, pixels_per_meter: f32, most: u8) -> u8 {
        let level = (detail.0 / pixels_per_meter.max(f32::EPSILON))
            .log2()
            .floor();
        level.clamp(0.0, f32::from(most)) as u8
    }
}

/// Which map wants a square, most pressing first: what the minimap shows, then what the Map tab
/// shows, then the squares of the highest level over the whole area, which show wherever a finer
/// square is still on its way and so are drawn before any, then the ring just past each map,
/// which a walk or a drag shows next, then what the Map tab would show a zoom step either way,
/// held as pictures so a step shows sharp at once, then what the Map tab shows at each of its
/// zoom steps when it opens: those are drawn ahead and kept in the derived store, to be read
/// when the tab shows them, and held by no picture until then. Last come the pictures of another
/// level kept under squares whose own picture hasn't faded in yet, so a change of zoom never
/// shows the bare ground through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Wanted {
    Minimap,
    Map,
    Floor,
    NextToMinimap,
    NextToMap,
    Ahead,
    Preload,
    Underneath,
}

impl Wanted {
    fn shown(self) -> bool {
        matches!(self, Wanted::Minimap | Wanted::Map)
    }

    /// Whether a map waits for the square before it counts as ready: one it shows, or the floor
    /// it shows wherever that is still on its way. A square wanted ahead of its showing is drawn
    /// while the map is already seen.
    fn awaited(self) -> bool {
        matches!(self, Wanted::Minimap | Wanted::Map | Wanted::Floor)
    }

    /// The lane of work the square is drawn in: what a map shows and waits for, and what the full
    /// map shows next, among the view's work; the rest behind the view.
    fn lane(self) -> Lane {
        match self {
            Wanted::Map => Lane::Opened,
            Wanted::Minimap | Wanted::Floor => Lane::Awaited,
            Wanted::NextToMap | Wanted::Ahead | Wanted::Underneath => Lane::Beside,
            Wanted::NextToMinimap | Wanted::Preload => Lane::Behind,
        }
    }

    /// Whether the square is held as a picture: one drawn only to be kept for later holds none.
    fn pictured(self) -> bool {
        self != Wanted::Preload
    }
}

/// A picture of a square ready to draw: the ground it covers and when it came, to fade in from.
pub(super) struct MapPicture {
    pub texture: egui::TextureId,
    pub rect: Rect<Meters>,
    came: f64,
    image: Handle<Image>,
    /// Whether the whole survey drew it, rather than one standing in while plans come.
    whole: bool,
    /// The square's picture before this one, shown under it until this one has faded in.
    before: Option<Box<MapPicture>>,
}

impl MapPicture {
    /// How far the picture has faded in over what was there before by `now`, 0 to 1.
    pub fn shown(&self, now: f64) -> f32 {
        ((now - self.came) / FADE_SECS).clamp(0.0, 1.0) as f32
    }

    /// The square's pictures to draw, the oldest first: this one over those it is still fading
    /// in over.
    pub fn layers(&self) -> Vec<&MapPicture> {
        let mut layers = self
            .before
            .as_deref()
            .map_or_else(Vec::new, MapPicture::layers);
        layers.push(self);
        layers
    }

    /// The images of this picture and of every one under it.
    fn images(self) -> Vec<Handle<Image>> {
        let mut images = self.before.map_or_else(Vec::new, |before| before.images());
        images.push(self.image);
        images
    }
}

/// How many of the squares the maps show that draw have their picture, and how many squares asked
/// for ahead of being shown are still on their way, for a driver of the client.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MapTileCounts {
    pub wanted: u32,
    pub shown: u32,
    pub ahead: u32,
}

/// The pictures of what the maps show, those on their way, and the squares that don't draw.
#[derive(Resource, Default)]
pub struct MapPictures {
    content: Option<Content>,
    /// What draws each area's squares, once the plans of the props it shows have come.
    surveys: HashMap<AreaId, AreaSurvey>,
    asked: HashMap<Place, Wanted>,
    /// What the maps asked for on the last frame that did any work.
    kept_for: HashMap<Place, Wanted>,
    pictures: HashMap<Place, MapPicture>,
    reading: HashMap<Place, Reading>,
    /// The squares asked for ahead of their showing that the derived store keeps.
    kept: HashSet<Place>,
    absent: HashSet<Place>,
    told: MapTileCounts,
    /// The areas the maps asked squares of on the last frame, and whether each holds all of them.
    ready: HashMap<AreaId, bool>,
}

impl MapPictures {
    /// The pictures of `area`, coarsest level first, so the finer ones are drawn over them.
    pub(super) fn pictures(&self, area: AreaId) -> Vec<&MapPicture> {
        let mut pictures: Vec<(&MapTile, &MapPicture)> = self
            .pictures
            .iter()
            .filter(|((of, _), _)| *of == area)
            .map(|((_, tile), picture)| (tile, picture))
            .collect();
        pictures.sort_by_key(|(tile, _)| std::cmp::Reverse(tile.level));
        pictures.into_iter().map(|(_, picture)| picture).collect()
    }

    pub fn tiles(&self) -> MapTileCounts {
        self.told
    }

    /// Whether the maps asked for squares of `area` on the last frame, and hold every one of them
    /// that draws.
    pub fn ready_for(&self, area: AreaId) -> bool {
        self.ready.get(&area).copied().unwrap_or(false)
    }
}

/// Asks for the squares of the highest level over the whole of `area`: they stand under whatever
/// a map shows of it, and are what the full map shows at its widest.
pub(super) fn want_whole(world: &mut World, area: AreaId) {
    let content = world.resource::<Content>().clone();
    let Some(loaded) = area::loaded(&content, area) else {
        return;
    };
    let detail = detail(world, area);
    let most = most_level(loaded, detail);
    let bounds = loaded.size.bounds();
    let mut map = world.resource_mut::<MapPictures>();
    for tile in MapTile::within(most, bounds, bounds, detail) {
        let rank = map.asked.entry((area, tile)).or_insert(Wanted::Floor);
        *rank = (*rank).min(Wanted::Floor);
    }
}

/// Asks for the pictures of `shown` of `area`, which a map draws at `pixels_per_meter`,
/// and, for a map on screen, of the ring of squares around it.
pub(super) fn want(
    world: &mut World,
    area: AreaId,
    shown: Rect<Meters>,
    pixels_per_meter: f32,
    wanted: Wanted,
) {
    let content = world.resource::<Content>().clone();
    let Some(loaded) = area::loaded(&content, area) else {
        return;
    };
    let detail = detail(world, area);
    let most = most_level(loaded, detail);
    let level = MapTile::level_for(detail, pixels_per_meter, most);
    let side = MapTile::side(level, detail).0;
    let bounds = loaded.size.bounds();
    let ring = match wanted {
        Wanted::Minimap => Some(Wanted::NextToMinimap),
        Wanted::Map => Some(Wanted::NextToMap),
        _ => None,
    };
    let now = gui::context(world).map_or(0.0, |gui| gui.input(|input| input.time));
    let mut map = world.resource_mut::<MapPictures>();
    let asks = ring
        .map(|ring| (level, shown.inflate(side, side), ring))
        .into_iter()
        .chain([(level, shown, wanted), (most, shown, Wanted::Floor)]);
    for (level, rect, asked) in asks {
        for tile in MapTile::within(level, rect, bounds, detail) {
            let rank = map.asked.entry((area, tile)).or_insert(asked);
            *rank = (*rank).min(asked);
        }
    }
    if !wanted.shown() {
        return;
    }
    let unshown: Vec<Rect<Meters>> = MapTile::within(level, shown, bounds, detail)
        .into_iter()
        .filter(|tile| {
            map.pictures
                .get(&(area, *tile))
                .is_none_or(|picture| picture.shown(now) < 1.0)
        })
        .map(|tile| tile.rect(detail))
        .collect();
    let underneath: Vec<Place> = map
        .pictures
        .iter()
        .filter(|((of, tile), picture)| {
            *of == area
                && tile.level != level
                && unshown.iter().any(|rect| rect.intersects(&picture.rect))
        })
        .map(|(place, _)| *place)
        .collect();
    for place in underneath {
        map.asked.entry(place).or_insert(Wanted::Underneath);
    }
}

/// Keeps what the maps asked for this frame: draws it, or reads it where it was drawn before,
/// off the frame, and lets go of what no map shows any more.
pub fn keep(world: &mut World) {
    let content = world.resource::<Content>().clone();
    if world
        .resource::<MapPictures>()
        .content
        .as_ref()
        .is_none_or(|kept| !kept.is(&content))
    {
        forget(world);
        world.resource_mut::<MapPictures>().content = Some(content.clone());
    }
    let asked = std::mem::take(&mut world.resource_mut::<MapPictures>().asked);
    let Some(now) = gui::context(world).map(|gui| gui.input(|input| input.time)) else {
        return;
    };
    let_go_of_faded(world, now);
    {
        // What was asked for already stands, so a frame that asks for it again has nothing to do.
        // Only so many squares are started at a time, so it stands only once every one has come,
        // and every picture drawn while plans were coming has been drawn again with them.
        let map = world.resource::<MapPictures>();
        let settled = map.reading.is_empty()
            && (map.surveys.values())
                .all(|survey| survey.planning.is_none() && survey.making.is_none())
            && map.pictures.values().all(|picture| picture.whole)
            && asked
                .iter()
                .all(|(place, &wanted)| come(map, place, wanted));
        if settled && asked == map.kept_for {
            return;
        }
    }
    let mut released = Vec::new();
    {
        let mut map = world.resource_mut::<MapPictures>();
        let pictures = std::mem::take(&mut map.pictures);
        for (place, picture) in pictures {
            if asked.get(&place).is_some_and(|wanted| wanted.pictured()) {
                map.pictures.insert(place, picture);
            } else {
                released.extend(picture.images());
            }
        }
        map.reading.retain(|place, _| asked.contains_key(place));
        map.kept.retain(|place| asked.contains_key(place));
    }
    release(world, released);
    world.resource_mut::<MapPictures>().kept_for = asked.clone();
    let mut order: Vec<(Place, Wanted)> = asked.into_iter().collect();
    // The floor stands in for every finer square, so it is drawn before any of them.
    order.sort_by_key(|&(place, wanted)| (wanted != Wanted::Floor, wanted, place.1));
    survey(world, &content, &order);
    start_reading(world, &order);
    finish_reading(world, now);
    tell(&mut world.resource_mut::<MapPictures>());
}

/// Counts what the maps asked for that has come, once this frame's pictures are taken in: a frame
/// that has nothing to do leaves the counts as they are, so they must hold what came last.
fn tell(map: &mut MapPictures) {
    let asked = &map.kept_for;
    let told = MapTileCounts {
        wanted: asked
            .iter()
            .filter(|(place, wanted)| wanted.shown() && !map.absent.contains(place))
            .count() as u32,
        shown: asked
            .iter()
            .filter(|(place, wanted)| wanted.shown() && map.pictures.contains_key(place))
            .count() as u32,
        ahead: asked
            .iter()
            .filter(|&(place, &wanted)| {
                matches!(wanted, Wanted::Floor | Wanted::Preload) && !come(map, place, wanted)
            })
            .count() as u32,
    };
    let mut ready = HashMap::new();
    for (place, &wanted) in asked {
        let held = !wanted.awaited() || come(map, place, wanted);
        *ready.entry(place.0).or_insert(true) &= held;
    }
    map.told = told;
    map.ready = ready;
}

/// Whether what was asked of `place` has come: its picture, or that it doesn't draw, or for a
/// square asked for only to be kept, that the derived store keeps it.
fn come(map: &MapPictures, place: &Place, wanted: Wanted) -> bool {
    map.pictures.contains_key(place)
        || map.absent.contains(place)
        || (!wanted.pictured() && map.kept.contains(place))
}

/// What draws an area's squares: the plans of the props it shows while they are on their way,
/// a survey being made, and the survey last made. Until every plan has come, a provisional
/// survey stands in, drawing the kinds still coming by their footprints.
struct AreaSurvey {
    planning: Option<Planning>,
    making: Option<Task<Survey>>,
    made: Option<Arc<Survey>>,
}

/// Moves on the surveys of the areas `order` asks squares of. Each survey is kept until the content
/// changes, so a return to an area finds its survey made: it is what the area's authored content
/// already costs.
fn survey(world: &mut World, content: &Content, order: &[(Place, Wanted)]) {
    let areas: HashSet<AreaId> = order.iter().map(|((area, _), _)| *area).collect();
    let work = world.resource::<Work>().clone();
    let mut surveys = std::mem::take(&mut world.resource_mut::<MapPictures>().surveys);
    for area in areas {
        let survey = surveys.entry(area).or_insert_with(|| AreaSurvey {
            planning: Some(Planning::begin(content, area)),
            making: None,
            made: None,
        });
        if let Some(task) = &mut survey.making
            && let Some(made) = check_ready(task)
        {
            survey.made = Some(Arc::new(made));
            survey.making = None;
        }
        if survey.making.is_some() {
            continue;
        }
        let Some(planning) = &mut survey.planning else {
            continue;
        };
        let planned = planning.advance(world, content);
        if !planned && survey.made.is_some() {
            continue;
        }
        if planned {
            timeline::since("map: props planned", planning.began);
        }
        let (plans, coming) = planning.so_far();
        if planned {
            survey.planning = None;
        }
        let content = content.clone();
        let detail = detail_of(&content, area);
        survey.making = Some(work.spawn(&SURVEYING, async move {
            let loaded = area::loaded(&content, area).expect("an area the maps show");
            timeline::time("map: survey made", || {
                Survey::new(&content, loaded, detail, &plans, &coming)
            })
        }));
    }
    world.resource_mut::<MapPictures>().surveys = surveys;
}

/// Lets go of every picture and what is on its way.
pub(super) fn forget(world: &mut World) {
    let mut map = std::mem::take(&mut *world.resource_mut::<MapPictures>());
    let images = map
        .pictures
        .drain()
        .flat_map(|(_, picture)| picture.images());
    release(world, images.collect());
}

/// Lets go of the pictures that those drawn again over them have faded in over.
fn let_go_of_faded(world: &mut World, now: f64) {
    let mut map = world.resource_mut::<MapPictures>();
    let faded: Vec<Handle<Image>> = (map.pictures.values_mut())
        .filter(|picture| picture.shown(now) >= 1.0)
        .filter_map(|picture| picture.before.take())
        .flat_map(|before| before.images())
        .collect();
    release(world, faded);
}

fn release(world: &mut World, images: Vec<Handle<Image>>) {
    let mut textures = world.resource_mut::<EguiUserTextures>();
    for image in images {
        textures.remove_image(&image);
    }
}

/// The detail the maps of the game in `world` draw their pictures in.
pub(super) fn detail(world: &World, area: AreaId) -> MapDetail {
    detail_of(world.resource::<Content>(), area)
}

/// The detail the maps of `area` of `content` draw their pictures in: the area's own, or else the
/// game's.
pub(super) fn detail_of(content: &Content, area: AreaId) -> MapDetail {
    content
        .table::<AreaDef>()
        .get(area)
        .and_then(|def| def.map_detail)
        .unwrap_or_else(|| content.built::<crate::systems::GameSettings>().map_detail)
}

/// The highest level a square of `area` is drawn at: the first whose one square covers the
/// whole area.
pub(super) fn most_level(area: &Area, detail: MapDetail) -> u8 {
    let longest = area.size.width.max(area.size.height);
    (0..u8::MAX)
        .find(|&level| MapTile::side(level, detail).0 >= longest)
        .unwrap_or(u8::MAX)
}

/// The pixels of a picture, row by row from the top, four bytes each, not premultiplied.
pub type Pixels = Vec<u8>;

type Place = (AreaId, MapTile);

/// A square on its way, and the lane of work it is drawn in.
struct Reading {
    task: Task<Option<Drawn>>,
    lane: Lane,
}

/// Where a square is drawn: among the view's work, as what the Map tab or another map waits for or
/// beside that, as what it shows next; or behind the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane {
    Opened,
    Awaited,
    Beside,
    Behind,
}

/// What came of a square asked for: its picture, and whether the whole survey drew it; or for
/// one asked for ahead of its showing, that the derived store keeps it.
enum Drawn {
    Picture(Mipmapped, bool),
    Kept,
}

/// A picture with its smaller copies, premultiplied, ready to hand the renderer.
struct Mipmapped {
    data: Vec<u8>,
    levels: u32,
}

/// How long a picture takes to fade in over what was there before.
const FADE_SECS: f64 = 0.25;

/// Draws the squares asked for, or reads them where they were drawn before, each once its area's
/// survey is made. What a map waits for, and what the full map shows next as it is dragged or
/// zoomed, is the view's own work, drawn on its threads, on no more than half of them at a time
/// so the ground and the props coming into view never queue after the maps, and what it shows
/// next on no more than half of those, so it never holds up what a map waits for. Only what the
/// Map tab waits for may take every thread: the player has stopped to look at it, so the view
/// around it stands still, and a zoom shows sharp as soon as the threads can draw it. A square asked
/// for ahead of any map's showing is drawn behind the view, as many at a time as work there, and
/// again among the view's work once a map comes to want it.
///
/// While a cover keeps the place from showing, nothing comes into view: the cover waits on the
/// maps and the ground alike, and falls the sooner the less any thread stands idle. So what a map
/// waits for may then take every thread too, and no square is begun behind the view, where a
/// thread would only share the cores of the work the cover waits on.
fn start_reading(world: &mut World, order: &[(Place, Wanted)]) {
    let jobs = world.resource::<Work>().clone();
    let covered = world
        .get_resource::<ActiveTransition>()
        .is_some_and(ActiveTransition::covers_place);
    let opened_room = crate::core::work::threads();
    let room = (opened_room / 2).max(1);
    let awaited_room = if covered { opened_room } else { room };
    let beside_room = (room / 2).max(1);
    let mut map = world.resource_mut::<MapPictures>();
    let busy = |map: &MapPictures, lane: Lane| {
        (map.reading.values())
            .filter(|reading| reading.lane == lane)
            .count()
    };
    let (mut opened, mut awaited, mut beside, mut behind) = (
        busy(&map, Lane::Opened),
        busy(&map, Lane::Awaited),
        busy(&map, Lane::Beside),
        busy(&map, Lane::Behind),
    );
    for (place, wanted) in order {
        let lane = wanted.lane();
        let full = match lane {
            Lane::Opened => opened + awaited + beside >= opened_room,
            Lane::Awaited => opened + awaited + beside >= awaited_room,
            Lane::Beside => opened + awaited + beside >= room || beside >= beside_room,
            Lane::Behind => covered || behind >= THREADS_BEHIND,
        };
        if full {
            continue;
        }
        let Some(survey) = map
            .surveys
            .get(&place.0)
            .and_then(|survey| survey.made.as_ref())
        else {
            continue;
        };
        let moves_up = (map.reading.get(place))
            .is_some_and(|reading| reading.lane == Lane::Behind && lane != Lane::Behind);
        let stands_in = (map.pictures.get(place))
            .is_some_and(|picture| !picture.whole && !survey.provisional());
        if (map.pictures.contains_key(place) && !stands_in)
            || (map.reading.contains_key(place) && !moves_up)
            || map.absent.contains(place)
            || (!wanted.pictured() && (map.kept.contains(place) || survey.provisional()))
        {
            continue;
        }
        let (survey, tile, pictured) = (survey.clone(), place.1, wanted.pictured());
        let drawing = async move {
            if pictured {
                drawn::picture(&survey, tile)
                    .map(|(pixels, whole)| Drawn::Picture(mipmapped(pixels), whole))
            } else {
                drawn::keep(&survey, tile).then_some(Drawn::Kept)
            }
        };
        let task = match lane {
            Lane::Behind => jobs.behind(&DRAWING_AHEAD, drawing),
            Lane::Opened | Lane::Awaited | Lane::Beside => jobs.spawn(&DRAWING, drawing),
        };
        if map.reading.insert(*place, Reading { task, lane }).is_some() {
            behind -= 1;
        }
        match lane {
            Lane::Opened => opened += 1,
            Lane::Awaited => awaited += 1,
            Lane::Beside => beside += 1,
            Lane::Behind => behind += 1,
        }
    }
}

/// Takes the pictures come, made ready for the renderer; a square that doesn't draw is noted so it
/// isn't drawn again.
fn finish_reading(world: &mut World, now: f64) {
    let mut made = Vec::new();
    {
        let mut map = world.resource_mut::<MapPictures>();
        let (mut kept, mut absent) = (Vec::new(), Vec::new());
        map.reading
            .retain(|place, reading| match check_ready(&mut reading.task) {
                Some(Some(Drawn::Picture(mipmapped, whole))) => {
                    made.push((*place, mipmapped, whole));
                    false
                }
                Some(Some(Drawn::Kept)) => {
                    kept.push(*place);
                    false
                }
                Some(None) => {
                    absent.push(*place);
                    false
                }
                None => true,
            });
        map.kept.extend(kept);
        map.absent.extend(absent);
    }
    for (place, made, whole) in made {
        let detail = detail(world, place.0);
        let mut picture = upload(world, made, place.1.rect(detail), now, whole);
        let mut map = world.resource_mut::<MapPictures>();
        picture.before = map.pictures.remove(&place).map(Box::new);
        map.pictures.insert(place, picture);
    }
}

/// `pixels` with every smaller copy down to a pixel, premultiplied as egui blends them.
fn mipmapped(mut pixels: Pixels) -> Mipmapped {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let [red, green, blue, alpha] = *pixel;
        *pixel = egui::Color32::from_rgba_unmultiplied(red, green, blue, alpha).to_array();
    }
    let levels = MAP_PICTURE_PIXELS.ilog2() + 1;
    let Some(picture) = RgbaImage::from_raw(MAP_PICTURE_PIXELS, MAP_PICTURE_PIXELS, pixels) else {
        return Mipmapped {
            data: Vec::new(),
            levels: 0,
        };
    };
    let data = (0..levels)
        .scan(picture, |level, _| {
            let bytes = level.as_raw().clone();
            *level = imageops::thumbnail(
                level,
                (level.width() / 2).max(1),
                (level.height() / 2).max(1),
            );
            Some(bytes)
        })
        .flatten()
        .collect();
    Mipmapped { data, levels }
}

fn upload(
    world: &mut World,
    made: Mipmapped,
    rect: Rect<Meters>,
    now: f64,
    whole: bool,
) -> MapPicture {
    let mut image = Image::new_uninit(
        Extent3d {
            width: MAP_PICTURE_PIXELS,
            height: MAP_PICTURE_PIXELS,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.mip_level_count = made.levels.max(1);
    image.data = Some(made.data);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor::linear());
    let image = world.resource_mut::<Assets<Image>>().add(image);
    let texture = world
        .resource_mut::<EguiUserTextures>()
        .add_image(EguiTextureHandle::Strong(image.clone()));
    MapPicture {
        texture,
        rect,
        came: now,
        image,
        whole,
        before: None,
    }
}

pub(super) fn init(app: &mut App) {
    app.init_resource::<MapPictures>();
}

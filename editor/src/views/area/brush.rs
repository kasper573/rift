//! The brushes that shape an area's terrain: sculpting its heights, painting its materials and
//! moving the liquid that lies on it, a stroke at a time. A stroke works on a copy of the terrain
//! the viewport shows as it goes, and lands in the area's files as one step when the button comes
//! up. A brush edits the level of the ground its size fits: a small one the finest, and each one
//! twice as wide the level above, so a continent is shaped in as few samples as a hill is.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use bevy::tasks::futures::check_ready;
use engine::core::content::{Content, ContentFile, ContentId, FolderReader};
use engine::core::geometry::inside_outline;
use engine::core::ground::{
    GroundGrid, GroundHeight, GroundSize, GroundValue, Heightfield, Level, LiquidMap,
    LiquidSurface, PaintMap, Relief, TileKey,
};
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{Bytes, Degrees, GROUND_ORIGIN, MeterPos, Meters};
use engine::core::work::{OffFrame, Work, WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::area::{
    AreaDef, AreaReads, LaidModule, Numbered, Picture, Pictured, PlayedGround, ReliefLimits,
    TerrainId,
};
use engine::systems::liquid::LiquidId;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, VariantArray};

use super::ahead::Stood;
use super::draw::Refused;
use super::pour::{Pour, PouredGround};
use super::viewport::{StrokeTerrain, read_tops};
use super::{AreaSnapshot, nodes};
use crate::app::Editor;
use crate::doc::SceneChanges;
use crate::forms::name_of_thing;
use crate::pools::PooledWork;
use crate::project::{ContentEdit, FileBytes};

pub const SMALLEST_RADIUS: Meters = Meters(0.5);
pub const LARGEST_RADIUS: Meters = Meters(1_048_576.0);
/// The widest a brush is that edits the finest level: each level up takes brushes twice as wide.
const FINEST_RADIUS: Meters = Meters(32.0);
/// How many times bigger or smaller a step of the radius keys makes the brush.
const RADIUS_STEP: f64 = 1.25;
/// Metres a second a full-strength sculpt moves the ground by.
const SCULPT_RATE: f32 = 6.0;
/// How much of the way toward the neighbours' mean a second of full-strength smoothing goes.
const SMOOTH_RATE: f32 = 4.0;
/// How much of the way toward the anchor a second of full-strength flattening goes.
const FLATTEN_RATE: f32 = 4.0;

/// How wide and hard a brush is, whether its strength falls off toward its rim, and what it
/// keeps to.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Brush {
    pub radius: Meters,
    pub strength: f32,
    /// Whether the strength falls off toward the rim: a sheer side without.
    pub soft_edge: bool,
    /// The height shaping holds the ground at: rising stops at it from below and sinking from
    /// above, and ground already past it is left as it is.
    pub stops_at: Option<Meters>,
    /// The slope a terrain is painted only above.
    pub steeper_than: Option<Degrees>,
}

impl Default for Brush {
    fn default() -> Brush {
        Brush {
            radius: Meters(4.0),
            strength: 0.5,
            soft_edge: true,
            stops_at: None,
            steeper_than: None,
        }
    }
}

/// How much of a soft-edged brush's strength falls off from its middle to its rim.
const SOFT_EDGE: f32 = 0.5;

impl Brush {
    pub fn grow(&mut self) {
        self.radius = Meters((self.radius.0 * RADIUS_STEP).min(LARGEST_RADIUS.0));
    }

    pub fn shrink(&mut self) {
        self.radius = Meters((self.radius.0 / RADIUS_STEP).max(SMALLEST_RADIUS.0));
    }

    /// The level of a ground whose coarsest is `top` that the brush edits: the finest whose
    /// samples lie no farther apart than those of the finest level under the widest brush that
    /// edits it, or the coarsest there is.
    pub fn level(&self, top: u8) -> u8 {
        let over = (self.radius.0 / FINEST_RADIUS.0).log2().ceil();
        over.clamp(0.0, f64::from(top)) as u8
    }

    /// How much of the brush's strength lands `distance` from its centre.
    pub fn weight(&self, distance: f64) -> f32 {
        let t = (distance / self.radius.0).clamp(0.0, 1.0) as f32;
        if t >= 1.0 {
            return 0.0;
        }
        if !self.soft_edge {
            return 1.0;
        }
        (1.0 - SOFT_EDGE) + SOFT_EDGE * (1.0 - t * t).powi(2)
    }
}

/// What a sculpt stroke does to the ground under the brush.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, VariantArray, AsRefStr,
)]
#[strum(serialize_all = "lowercase")]
pub enum SculptMode {
    #[default]
    Raise,
    Lower,
    Smooth,
    /// Toward the height where the stroke began.
    Level,
}

/// Which ground a paint stroke may lay its terrain on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray)]
pub enum PaintMask {
    #[default]
    Anywhere,
    /// Only the terrain the stroke's first dab lies on.
    Pressed,
    DryGround,
    UnderLiquid,
}

impl PaintMask {
    pub fn says(self) -> &'static str {
        match self {
            PaintMask::Anywhere => "everything",
            PaintMask::Pressed => "what the press lands on",
            PaintMask::DryGround => "dry ground",
            PaintMask::UnderLiquid => "under liquid",
        }
    }
}

/// A stroke of a terrain brush in progress: the terrain as the stroke has shaped it so far,
/// numbered anew at every change, the height a flatten stroke pulls toward, and the dabs of the
/// brush still waiting on the ground under them to be read.
pub struct Stroke {
    /// The ground as it is played once the stroke is written, as far as it is laid: what the
    /// view shows of it.
    pub shown: Arc<PlayedGround>,
    /// The heights and the paint of the files' ground `shown` is played over.
    shown_over: (Arc<Heightfield>, Arc<PaintMap>),
    /// What the stroke's ground is played with.
    played: Arc<PlayedOn>,
    pub heights: Arc<Heightfield>,
    pub paint: Arc<PaintMap>,
    pub liquid: Arc<LiquidSurface>,
    pub liquid_map: Arc<LiquidMap>,
    /// The area's terrains, with the one a paint stroke lays added when the area lacked it.
    pub terrains: Numbered<TerrainId>,
    /// The area's liquids, with the one a liquid stroke lays added when the area lacked it.
    pub liquids: Numbered<LiquidId>,
    /// Unlike that of any other stroke, and of this one before its last change.
    pub revision: u64,
    /// The height under the stroke's first dab, once it is laid.
    pub anchor: Option<Meters>,
    /// Where the stroke's first dab fell, or the first point of the outline it fills.
    began: Option<Pos<Meters>>,
    pub what: StrokeKind,
    /// The ground it is laid on, as the files held it when it began, or began again.
    under: GroundUnder,
    /// All the dabs of it, in the order the brush made them, and how many of them are laid or
    /// being laid.
    dabs: Vec<Dab>,
    begun: usize,
    /// The last dab laid on the ground shown.
    laid: Option<DabNumber>,
    /// The run of dabs being laid on the view's task threads, over the ground as it stood, with
    /// the ground it plays as then.
    laying: Option<WorkTask<(Laid, Option<PlayedGround>)>>,
    /// The tiles of ground read off the frame for the dabs.
    reads: GroundReads,
    ended: bool,
    /// Why the ground takes nothing of what the stroke lays.
    refused: Option<Refused>,
    pub work: Work,
}

/// What of an area a stroke is laid on.
struct GroundUnder {
    heights: Heightfield,
    paint: PaintMap,
    liquid: LiquidSurface,
    liquid_map: LiquidMap,
    terrains: Numbered<TerrainId>,
    liquids: Numbered<LiquidId>,
    /// The area last found to have the same.
    same_in: Option<Arc<AreaDef>>,
}

impl GroundUnder {
    fn of(area: &AreaDef) -> GroundUnder {
        GroundUnder {
            heights: area.heights.clone(),
            paint: area.paint.clone(),
            liquid: area.liquid.clone(),
            liquid_map: area.liquid_map.clone(),
            terrains: area.terrains.clone(),
            liquids: area.liquids.clone(),
            same_in: None,
        }
    }

    fn is_of(&mut self, area: &Arc<AreaDef>) -> bool {
        if (self.same_in.as_ref()).is_some_and(|same| Arc::ptr_eq(same, area)) {
            return true;
        }
        let is_same = self.terrains == area.terrains
            && self.liquids == area.liquids
            && self.heights.says_as(&area.heights)
            && self.paint.says_as(&area.paint)
            && self.liquid.says_as(&area.liquid)
            && self.liquid_map.says_as(&area.liquid_map);
        if is_same {
            self.same_in = Some(area.clone());
        }
        is_same
    }
}

/// A stroke of the brush before it is laid on the ground: what it lays, as the kind armed and
/// the keys held when it began said, its dabs, in the order the brush made them, and whether it
/// has ended.
pub struct HeldStroke {
    pub what: StrokeKind,
    dabs: Vec<Dab>,
    ended: bool,
}

/// Which dab of the brush one is, of all the editor's strokes: the later the greater.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DabNumber(u64);

impl DabNumber {
    pub(super) fn next() -> DabNumber {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        DabNumber(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl HeldStroke {
    pub fn new(what: StrokeKind) -> HeldStroke {
        HeldStroke {
            what,
            dabs: Vec::new(),
            ended: false,
        }
    }

    /// The whole of `pour`, laid at `points`.
    pub fn pouring(pour: Pour, points: Vec<Pos<Meters>>) -> HeldStroke {
        let mut held = HeldStroke::new(StrokeKind::Pour(pour));
        held.fill(&Brush::default(), points);
        held.end();
        held
    }

    /// Adds the brush at `at` for `seconds` of stroke.
    pub fn dab(&mut self, brush: &Brush, at: Pos<Meters>, seconds: f32) {
        self.dabs.push(Dab {
            number: DabNumber::next(),
            brush: *brush,
            at,
            seconds,
            fill: None,
        });
    }

    /// Adds the whole of `outline`, laid at once as the brush lays what it covers.
    pub fn fill(&mut self, brush: &Brush, outline: Vec<Pos<Meters>>) {
        self.dabs.push(Dab {
            number: DabNumber::next(),
            brush: *brush,
            at: Rect::from_points(outline.iter().copied()).center(),
            seconds: 0.0,
            fill: Some(outline.into()),
        });
    }

    /// Ends the stroke, so no dab comes after those it has.
    pub fn end(&mut self) {
        self.ended = true;
    }

    /// Whether the stroke has ended: no dab comes after those it has.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// The last dab the brush made of it.
    pub fn last_dab(&self) -> Option<DabNumber> {
        Some(self.dabs.last()?.number)
    }

    /// The stroke on `area`, played on as `on` plays it, its dabs waiting to be laid in order;
    /// none when the area already names every terrain or liquid it can and the stroke lays yet
    /// another. `last` is `area`'s ground as the stroke before left it shown, where the content
    /// `on` holds has yet to follow that one.
    pub fn begin(
        self,
        work: &Work,
        area: &AreaDef,
        on: Arc<PlayedOn>,
        last: Option<Arc<PlayedGround>>,
    ) -> Option<Stroke> {
        let mut stroke = Stroke::begin(work, area, on, self.what)?;
        if let Some(last) = last {
            stroke.shown = last;
            stroke.shown_over = (stroke.heights.clone(), stroke.paint.clone());
        }
        stroke.dabs = self.dabs;
        stroke.ended = self.ended;
        Some(stroke)
    }
}

/// The brush as it stood at a moment of a stroke: where, and for how long; or the outline it
/// fills whole.
#[derive(Clone)]
struct Dab {
    number: DabNumber,
    brush: Brush,
    at: Pos<Meters>,
    seconds: f32,
    fill: Option<Arc<[Pos<Meters>]>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StrokeKind {
    Sculpt(SculptMode),
    Paint {
        terrain: TerrainId,
        mask: PaintMask,
    },
    /// The paint taken off that a brush of this size or a smaller one lays, so the ground shows
    /// what coarser paint and the area's made terrains lay there: a brush never strips paint
    /// coarser than its own, whose every pixel reaches far past the brush.
    Unpaint {
        mask: PaintMask,
    },
    /// A liquid flooded up to a level, shown before a body of it is laid.
    Flood {
        liquid: LiquidId,
    },
    /// Liquid laid, or taken away, at one go.
    Pour(Pour),
}

/// What a stroke's ground is played with: the area as the content the view shows holds it, the
/// picture of what its scene lays on it, and the reader whose ids the stroke's files name.
pub struct PlayedOn {
    area: AreaDef,
    content: Content,
    picture: Arc<Picture>,
    reader: Arc<FolderReader>,
}

impl PlayedOn {
    /// What plays the ground of the area `frame` shows: none for one the content doesn't hold.
    pub fn of(frame: &AreaSnapshot) -> Option<PlayedOn> {
        let area = frame.content.table::<AreaDef>().get(frame.area_id()?)?;
        Some(PlayedOn {
            area: area.clone(),
            content: frame.content.clone(),
            picture: frame.picture.clone(),
            reader: frame.reader.clone(),
        })
    }

    /// What plays the ground of the area `stood` is the scene of, whose files `reader` reads.
    pub(super) fn over(stood: &Stood, reader: &Arc<FolderReader>) -> Option<PlayedOn> {
        let (Pictured::Area(id), content, picture) = stood.pictured() else {
            return None;
        };
        Some(PlayedOn {
            area: content.table::<AreaDef>().get(id)?.clone(),
            content: content.clone(),
            picture: picture.clone(),
            reader: reader.clone(),
        })
    }

    /// The ids of the content of what the reader's `ids` name, under their numbers: none when the
    /// content lacks any of them.
    fn in_content<Row: ContentFile>(
        &self,
        ids: &Numbered<ContentId<Row>>,
    ) -> Option<Numbered<ContentId<Row>>> {
        ids.0
            .iter()
            .map(|(&number, &id)| {
                let id = self.content.by_path::<Row>(self.reader.path_of(id)?)?;
                Some((number, id))
            })
            .collect::<Option<_>>()
            .map(Numbered)
    }
}

impl Stroke {
    /// A stroke starting on `area`'s ground, played on as `on` plays it; none when the area
    /// already names every terrain or liquid it can and `what` lays yet another.
    pub fn begin(
        work: &Work,
        area: &AreaDef,
        on: Arc<PlayedOn>,
        what: StrokeKind,
    ) -> Option<Stroke> {
        let mut terrains = area.terrains.clone();
        let mut liquids = area.liquids.clone();
        match what {
            StrokeKind::Paint { terrain, .. } => {
                terrains.number(terrain)?;
            }
            StrokeKind::Flood { liquid } => {
                liquids.number(liquid)?;
            }
            StrokeKind::Pour(pour) => {
                if let Some(liquid) = pour.liquid() {
                    liquids.number(liquid)?;
                }
            }
            StrokeKind::Sculpt(_) | StrokeKind::Unpaint { .. } => {}
        }
        // The ground the content holds wherever it says what the files' ground does, so the
        // stroke's ground is played on with all the picture's ground has worked out already.
        let loaded = &on.area;
        Some(Stroke {
            anchor: None,
            began: None,
            shown: Arc::new(PlayedGround::of(&on.picture.area)),
            shown_over: (
                Arc::new(loaded.heights.clone()),
                Arc::new(loaded.paint.clone()),
            ),
            heights: Arc::new(shared(&area.heights, &loaded.heights)),
            paint: Arc::new(shared(&area.paint, &loaded.paint)),
            liquid: Arc::new(shared(&area.liquid, &loaded.liquid)),
            liquid_map: Arc::new(shared(&area.liquid_map, &loaded.liquid_map)),
            terrains,
            liquids,
            revision: next_revision(),
            what,
            under: GroundUnder::of(area),
            dabs: Vec::new(),
            begun: 0,
            laid: None,
            laying: None,
            reads: GroundReads::default(),
            ended: false,
            refused: None,
            work: work.clone(),
            played: on,
        })
    }

    /// Adds the brush at `at` for `seconds` of stroke, laid once the ground under it is read,
    /// after every dab before it.
    pub fn dab(&mut self, brush: &Brush, at: Pos<Meters>, seconds: f32) {
        self.dabs.push(Dab {
            number: DabNumber::next(),
            brush: *brush,
            at,
            seconds,
            fill: None,
        });
    }

    /// Whether `area` is what it was laid on: its ground reads as it did when the stroke began, so
    /// what the stroke made of it is all it changes.
    pub(super) fn stands_on(&mut self, area: &Arc<AreaDef>) -> bool {
        self.under.is_of(area)
    }

    /// Lays it anew on the ground of `area`, played on as `on` plays it, which no longer reads as
    /// what it was laid on: every dab of it once more, in order. The view goes on showing it as it
    /// was laid until they are. Whether `area` has room for the terrain or liquid it lays.
    pub(super) fn begin_again(&mut self, area: &AreaDef, on: Arc<PlayedOn>) -> bool {
        let was_shown = self.terrain().is_named_as_in(&on.content);
        let Some(anew) = Stroke::begin(&self.work, area, on, self.what) else {
            return false;
        };
        let before = std::mem::replace(self, anew);
        self.dabs = before.dabs;
        self.ended = before.ended;
        if was_shown {
            self.shown = before.shown;
            self.shown_over = before.shown_over;
            self.laid = before.laid;
            self.revision = before.revision;
        }
        true
    }

    /// Lays the dabs waiting, in order, as far as the ground under them is read, on the view's
    /// task threads: the stroke shows the ground as the last run laid it until the next is laid,
    /// so a dab never costs a frame however wide it is. Whether none is left waiting or being
    /// laid.
    pub fn lay(&mut self) -> bool {
        if let Some(laying) = &mut self.laying {
            let Some((laid, shown)) = check_ready(laying) else {
                return false;
            };
            self.laying = None;
            if let Some(shown) = shown {
                self.shown = Arc::new(shown);
                self.shown_over = (laid.heights.clone(), laid.paint.clone());
            }
            self.heights = laid.heights;
            self.paint = laid.paint;
            self.liquid = laid.liquid;
            self.liquid_map = laid.liquid_map;
            self.terrains = laid.terrains;
            self.liquids = laid.liquids;
            self.anchor = laid.anchor;
            self.refused = laid.refused;
            self.laid = laid.to;
            self.revision = next_revision();
        }
        let mut ready = Vec::new();
        while let Some(dab) = self.dabs.get(self.begun).cloned() {
            if !self.read_under(&dab) {
                break;
            }
            ready.push(dab);
            self.begun += 1;
        }
        let Some(first) = ready.first() else {
            return self.begun == self.dabs.len();
        };
        self.began.get_or_insert_with(|| {
            (first.fill.as_ref())
                .and_then(|outline| outline.first().copied())
                .unwrap_or(first.at)
        });
        let mut laid = self.laid();
        laid.to = ready.last().map(|dab| dab.number);
        let ready = stamped(ready);
        let what = self.what;
        self.laying = Some(self.work.spawn(
            &LAYING,
            off_frame(move |off| {
                for dab in ready {
                    laid.apply(what, &dab, off);
                }
                let shown = laid.played(off);
                (laid, shown)
            }),
        ));
        false
    }

    /// Ends the stroke, so no dab comes after those it has.
    pub fn end(&mut self) {
        self.ended = true;
    }

    /// Whether the stroke has ended: no dab comes after those it has.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Whether the ground it shows holds any dab of it yet.
    pub(super) fn has_laid(&self) -> bool {
        self.laid.is_some()
    }

    /// The last dab the brush made of it.
    pub fn last_dab(&self) -> Option<DabNumber> {
        Some(self.dabs.last()?.number)
    }

    /// How much memory the ground it shows keeps for as long as it is kept.
    pub(super) fn kept_bytes(&self) -> Bytes {
        let grids = [
            self.heights.kept_bytes(),
            self.paint.kept_bytes(),
            self.liquid.kept_bytes(),
            self.liquid_map.kept_bytes(),
        ];
        Bytes(grids.iter().map(|grid| grid.0).sum())
    }

    /// The ground the stroke shows, as the view lays it: the liquids named by their files.
    pub fn terrain(&self) -> StrokeTerrain {
        StrokeTerrain {
            dab: self.laid,
            ..shown_terrain(self.revision, self.shown.clone(), &self.played.content)
        }
    }

    /// The ground as the stroke has laid it so far, with what plays it, to work on off the frame.
    pub(super) fn laid(&self) -> Laid {
        Laid {
            heights: self.heights.clone(),
            paint: self.paint.clone(),
            liquid: self.liquid.clone(),
            liquid_map: self.liquid_map.clone(),
            terrains: self.terrains.clone(),
            liquids: self.liquids.clone(),
            anchor: self.anchor,
            began: self.began,
            refused: self.refused.clone(),
            to: self.laid,
            played: self.played.clone(),
            shown: self.shown.clone(),
            shown_over: self.shown_over.clone(),
        }
    }

    /// Whether the stroke has ended and every dab of it is laid, so it is whole.
    pub fn is_whole(&self) -> bool {
        self.ended && self.begun == self.dabs.len() && self.laying.is_none()
    }

    /// Why the ground takes nothing of what the stroke lays: none where it takes it.
    pub fn refused(&self) -> Option<&Refused> {
        self.refused.as_ref()
    }

    /// Whether the ground under the brush at `at` is read from its files, at the level the brush
    /// works on, each tile not yet read set reading off the frame: until then a tile is known by
    /// the levels above it alone, and a stroke would shape what isn't there.
    fn read_under(&mut self, dab: &Dab) -> bool {
        let Dab { brush, at, .. } = *dab;
        let levels = match (&dab.fill, self.what) {
            // A pour may reach far, and reads the ground it reaches as it is laid, off the frame.
            (_, StrokeKind::Pour(_)) => 0..0,
            (Some(_), _) => 0..1,
            (None, _) => {
                let level = brush.level(self.heights.top());
                level..level + 1
            }
        };
        let mut read = true;
        for level in levels {
            let under = match &dab.fill {
                Some(outline) => Rect::from_points(outline.iter().copied()),
                None => {
                    let reach = brush.radius.0 + TileKey::spacing(level).0;
                    Rect::new(
                        Pos::new(at.x - reach, at.y - reach),
                        Size::new(reach * 2.0, reach * 2.0),
                    )
                }
            };
            read &= self.read_tiles(level, under);
        }
        read
    }

    /// Whether the ground's tiles of `level` within `under` are read, as [`Stroke::read_under`]
    /// reads them.
    fn read_tiles(&mut self, level: u8, under: Rect<Meters>) -> bool {
        let mut read = true;
        for tile in self.heights.size().keys_within(level, under) {
            let loaded = self.heights.is_read(tile)
                && self.paint.is_read(tile)
                && self.liquid.is_read(tile)
                && self.liquid_map.is_read(tile);
            let (heights, paint, liquid, liquid_map) = (
                (*self.heights).clone(),
                (*self.paint).clone(),
                (*self.liquid).clone(),
                (*self.liquid_map).clone(),
            );
            read &= self.reads.ready(&self.work, tile, loaded, move || {
                let ground = tile.whole_rect();
                let read = [
                    heights.read_said_within(tile.level, ground),
                    paint.read_said_within(tile.level, ground),
                    liquid.read_said_within(tile.level, ground),
                    liquid_map.read_said_within(tile.level, ground),
                    heights.read(tile),
                    paint.read(tile),
                    liquid.read(tile),
                    liquid_map.read(tile),
                ];
                let mut whole = true;
                for problem in read.into_iter().filter_map(Result::err) {
                    bevy::log::warn!("ground tile {} doesn't load: {problem}", tile.name());
                    whole = false;
                }
                whole
            });
        }
        read
    }
}

/// The ground of `area` as its files hold it with `modules` laid on it, as a stroke would show it
/// over the scene of `on`: none within where that shows it already, which `shaped` says it doesn't
/// for what is laid. None at all where the content of `on` lacks a terrain or a liquid it lays.
pub(super) fn ground_ahead<'a>(
    area: &AreaDef,
    on: Arc<PlayedOn>,
    modules: impl IntoIterator<Item = &'a LaidModule>,
    shaped: bool,
    off: &OffFrame,
) -> Option<Option<StrokeTerrain>> {
    let loaded = &on.area;
    let ahead = AreaDef {
        heights: shared(&area.heights, &loaded.heights),
        paint: shared(&area.paint, &loaded.paint),
        liquid: shared(&area.liquid, &loaded.liquid),
        liquid_map: shared(&area.liquid_map, &loaded.liquid_map),
        terrains: on.in_content(&area.terrains)?,
        liquids: on.in_content(&area.liquids)?,
        ..loaded.clone()
    };
    let lies_alike = ahead.heights.shares_sources(&loaded.heights)
        && ahead.paint.shares_sources(&loaded.paint)
        && ahead.liquid.shares_sources(&loaded.liquid)
        && ahead.liquid_map.shares_sources(&loaded.liquid_map);
    if lies_alike && !shaped {
        return Some(None);
    }
    let stands = PlayedGround::of(&on.picture.area);
    let played = ahead.played_ground(&on.content, modules, (loaded, &on.picture), off);
    let ground = Arc::new(played.keeping(&on.content, &stands));
    read_tops(&ground);
    Some(Some(shown_terrain(next_revision(), ground, &on.content)))
}

/// `ground` as the view lays it, what its ids name in `content` named by the files.
fn shown_terrain(revision: u64, ground: Arc<PlayedGround>, content: &Content) -> StrokeTerrain {
    StrokeTerrain {
        revision,
        dab: None,
        terrains: (ground.terrains.iter())
            .map(|terrain| terrain.path(content).to_owned())
            .collect(),
        liquids: (ground.liquids.iter())
            .map(|liquid| liquid.path(content).to_owned())
            .collect(),
        ground,
    }
}

impl StrokeTerrain {
    /// Whether `content` calls what the ground names just as it is named here.
    pub(super) fn is_named_as_in(&self, content: &Content) -> bool {
        let named = shown_terrain(self.revision, self.ground.clone(), content);
        named.terrains == self.terrains && named.liquids == self.liquids
    }
}

/// A stroke's ground as a run of its dabs lays it, off the frame, and what plays it.
pub(super) struct Laid {
    heights: Arc<Heightfield>,
    paint: Arc<PaintMap>,
    pub(super) liquid: Arc<LiquidSurface>,
    pub(super) liquid_map: Arc<LiquidMap>,
    terrains: Numbered<TerrainId>,
    liquids: Numbered<LiquidId>,
    anchor: Option<Meters>,
    began: Option<Pos<Meters>>,
    refused: Option<Refused>,
    /// The last dab laid.
    to: Option<DabNumber>,
    played: Arc<PlayedOn>,
    /// The ground as it was shown before the run, and the files' ground it is played over.
    shown: Arc<PlayedGround>,
    shown_over: (Arc<Heightfield>, Arc<PaintMap>),
}

impl Laid {
    /// The ground as it is played over the files' ground as laid, with what the scene lays on it
    /// left as it stood where it can be: none while the content the view shows lacks a terrain or
    /// a liquid the stroke lays.
    pub(super) fn played(&self, off: &OffFrame) -> Option<PlayedGround> {
        let area = AreaDef {
            heights: (*self.heights).clone(),
            paint: (*self.paint).clone(),
            liquid: (*self.liquid).clone(),
            liquid_map: (*self.liquid_map).clone(),
            terrains: self.played.in_content(&self.terrains)?,
            liquids: self.played.in_content(&self.liquids)?,
            ..self.played.area.clone()
        };
        let content = &self.played.content;
        let (heights, paint) = &self.shown_over;
        let reshaped = area.ground_reshaped(content, &self.shown, (heights, paint));
        let played = reshaped.unwrap_or_else(|| {
            let on = (&self.played.area, &*self.played.picture);
            let modules = (self.played.picture.placed.iter()).map(|placed| &placed.module);
            area.played_ground(content, modules, on, off)
        });
        Some(played.keeping(content, &self.shown))
    }

    /// Works out what is said of the ground a dab of `brush` at `at` writes to.
    fn read_said(&self, what: StrokeKind, brush: &Brush, at: Pos<Meters>) {
        let reach = brush.radius.0 + 2.0 * TileKey::spacing(brush.level(self.heights.top())).0;
        let under = Rect::new(at, Size::zero()).inflate(reach, reach);
        let read = match what {
            StrokeKind::Sculpt(_) => {
                (self.heights).read_said_within(brush.level(self.heights.top()), under)
            }
            StrokeKind::Paint { .. } | StrokeKind::Unpaint { .. } => {
                (self.paint).read_said_within(brush.level(self.paint.top()), under)
            }
            StrokeKind::Flood { .. } | StrokeKind::Pour(_) => Ok(()),
        };
        if let Err(problem) = read {
            bevy::log::warn!("the ground under a brush doesn't load: {problem}");
        }
    }

    /// Applies `dab` of a stroke laying `what`, over ground read already.
    fn apply(&mut self, what: StrokeKind, dab: &Dab, off: &OffFrame) {
        let Dab {
            brush, at, seconds, ..
        } = *dab;
        let brush = &brush;
        let began = self.began.unwrap_or(at);
        let played = self.played.clone();
        let ground = played.picture.area.whole(off);
        let keeps = |mask| Keeps {
            mask,
            steeper_than: brush.steeper_than,
            began,
        };
        if dab.fill.is_none() {
            self.read_said(what, brush, at);
        }
        match what {
            StrokeKind::Sculpt(mode) => {
                // Only levelling asks where the ground lay as the stroke began.
                let anchor = (mode == SculptMode::Level).then(|| {
                    *(self.anchor).get_or_insert_with(|| self.heights.whole(off).height_at(began))
                });
                let heights = Arc::make_mut(&mut self.heights);
                sculpt(heights, brush, mode, at, seconds, anchor);
                let relief = heights.relief();
                if self.liquid.relief() != relief {
                    self.liquid = Arc::new(self.liquid.with_relief(relief));
                }
            }
            StrokeKind::Paint { terrain, mask } => {
                let index = self.terrains.number(terrain).unwrap_or(0);
                let painted = Arc::make_mut(&mut self.paint);
                match &dab.fill {
                    Some(outline) => fill(painted, outline, index, ground, keeps(mask)),
                    None => paint(painted, brush, index, at, ground, keeps(mask)),
                }
            }
            StrokeKind::Unpaint { mask } => {
                let painted = Arc::make_mut(&mut self.paint);
                unpaint(painted, brush, at, ground, keeps(mask));
            }
            StrokeKind::Flood { .. } => {}
            StrokeKind::Pour(pour) => {
                let index = pour
                    .liquid()
                    .and_then(|liquid| self.liquids.number(liquid))
                    .unwrap_or(0);
                let mut ground = PouredGround {
                    heights: Arc::make_mut(&mut self.heights),
                    liquid: Arc::make_mut(&mut self.liquid),
                    map: Arc::make_mut(&mut self.liquid_map),
                };
                let points = dab.fill.as_deref().unwrap_or(std::slice::from_ref(&at));
                self.refused = ground.take(pour, index, points, off).err();
            }
        }
    }
}

/// The tiles of ground set reading off the frame for a brush, so a frame never waits
/// on a tile's files or on making it from the levels above.
#[derive(Default)]
struct GroundReads(HashMap<TileKey, Arc<OnceLock<bool>>>);

impl GroundReads {
    /// Whether `tile` is read: `loaded` now, or tried off the frame by `read` and found not to
    /// read, so that it is shaped as the levels above say. Where it is neither and no read is
    /// under way, `read` is set off, saying whether it read the tile whole; a tile read whole
    /// that is no longer `loaded` was let go of since, and is read again.
    fn ready(
        &mut self,
        work: &Work,
        tile: TileKey,
        loaded: bool,
        read: impl FnOnce() -> bool + Send + 'static,
    ) -> bool {
        if loaded {
            return true;
        }
        match self.0.get(&tile).map(|done| done.get().copied()) {
            Some(Some(false)) => true,
            Some(None) => false,
            Some(Some(true)) | None => {
                let done = Arc::new(OnceLock::new());
                let finished = done.clone();
                READING_GROUND.spawn(work, move || {
                    let _ = finished.set(read());
                });
                self.0.insert(tile, done);
                false
            }
        }
    }
}

/// `loaded` where it says just what `files` does, else `files`.
fn shared<T: GroundValue>(files: &GroundGrid<T>, loaded: &GroundGrid<T>) -> GroundGrid<T> {
    if loaded.says_as(files) {
        loaded.clone()
    } else {
        files.clone()
    }
}

/// The dabs of a run as the brush stamps them: each nearer the stamp before it than
/// [`DAB_SPACING`] of the brush's radius is laid as part of that stamp, its time added and the
/// stamp drawn toward it by its share of the time, so a run costs as many stamps as the way the
/// brush went holds, however many frames dabbed it.
fn stamped(dabs: Vec<Dab>) -> Vec<Dab> {
    let mut stamps: Vec<Dab> = Vec::with_capacity(dabs.len());
    for dab in dabs {
        match stamps.last_mut() {
            Some(stamp)
                if stamp.brush == dab.brush
                    && stamp.fill.is_none()
                    && dab.fill.is_none()
                    && stamp.at.distance_to(dab.at) < dab.brush.radius.0 * DAB_SPACING =>
            {
                let seconds = stamp.seconds + dab.seconds;
                if seconds > 0.0 {
                    let share = f64::from(dab.seconds / seconds);
                    stamp.at = Pos::new(
                        stamp.at.x + (dab.at.x - stamp.at.x) * share,
                        stamp.at.y + (dab.at.y - stamp.at.y) * share,
                    );
                }
                stamp.seconds = seconds;
            }
            _ => stamps.push(dab),
        }
    }
    stamps
}

/// How far apart, as a share of a brush's radius, the stamps of a stroke lie at the least.
const DAB_SPACING: f64 = 0.25;

static LAYING: WorkKind = WorkKind::new("Laying a stroke", WorkStep::Preparing);
static READING_GROUND: PooledWork =
    PooledWork::awaited("Reading the ground under a brush", WorkStep::Loading);

/// A number no stroke has had yet, so a viewport that drew one stroke's terrain never takes
/// another's for it.
pub fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Moves the heights under the brush at `at` for `seconds` of stroke, widening the limits they
/// are held within where the ground goes past them.
fn sculpt(
    heights: &mut Heightfield,
    brush: &Brush,
    mode: SculptMode,
    at: Pos<Meters>,
    seconds: f32,
    anchor: Option<Meters>,
) {
    let level = brush.level(heights.top());
    let Some(reach) = Reach::of(heights.size(), level, true, brush, at) else {
        return;
    };
    let pace = f64::from(1u32 << level);
    let stop = brush.stops_at.map(|stop| stop.0);
    // Smoothing reads a value beyond each side of the brush.
    let before = Around::read(heights, level, &reach, 1);
    let height = |column: u32, row: u32| meters(before.at(column, row));
    heights.put_block(
        level,
        reach.first,
        reach.columns,
        reach.rows,
        |column, row| {
            let weight = brush.weight(reach.distance(column, row)?) * brush.strength;
            if weight <= 0.0 {
                return None;
            }
            let here = height(column, row);
            let step = f64::from(SCULPT_RATE * weight * seconds) * pace;
            let moved = match mode {
                SculptMode::Raise => match stop {
                    Some(stop) if here >= stop => return None,
                    stop => stop.map_or(here + step, |stop| stop.min(here + step)),
                },
                SculptMode::Lower => match stop {
                    Some(stop) if here <= stop => return None,
                    stop => stop.map_or(here - step, |stop| stop.max(here - step)),
                },
                SculptMode::Smooth => {
                    let mean = [
                        height(column.saturating_sub(1), row),
                        height(column + 1, row),
                        height(column, row.saturating_sub(1)),
                        height(column, row + 1),
                    ]
                    .iter()
                    .sum::<f64>()
                        / 4.0;
                    here + (mean - here) * f64::from((SMOOTH_RATE * weight * seconds).min(1.0))
                }
                SculptMode::Level => {
                    let share = f64::from((FLATTEN_RATE * weight * seconds).min(1.0));
                    here + (anchor?.0 - here) * share
                }
            };
            Some(GroundHeight::of(Meters(moved)))
        },
    );
    let first = (i64::from(reach.first.0), i64::from(reach.first.1));
    widen(
        heights,
        heights.block_at(level, first, reach.columns, reach.rows),
    );
}

/// Widens the limits `heights` is held within, a whole metre at a time, to hold `values`.
pub(super) fn widen(heights: &mut Heightfield, values: impl IntoIterator<Item = GroundHeight>) {
    let relief = heights.relief();
    let (lowest, highest) = values.into_iter().map(meters).fold(
        (relief.lowest.0, relief.highest.0),
        |(lowest, highest), value| (lowest.min(value), highest.max(value)),
    );
    if lowest < relief.lowest.0 || highest > relief.highest.0 {
        *heights = heights.with_relief(Relief {
            lowest: Meters(lowest.floor()),
            highest: Meters(highest.ceil()),
            ..relief
        });
    }
}

/// What a paint stroke keeps to, apart from the reach of its brush.
#[derive(Clone, Copy)]
struct Keeps {
    mask: PaintMask,
    steeper_than: Option<Degrees>,
    /// Where the stroke began.
    began: Pos<Meters>,
}

impl Keeps {
    /// Which pixels of the `columns` × `rows` block of `level` from `first` the stroke takes,
    /// judged on `ground` as the view plays it before the stroke.
    fn within(
        self,
        ground: AreaReads<'_>,
        level: u8,
        first: (u32, u32),
        columns: u32,
        rows: u32,
    ) -> impl Fn(u32, u32) -> bool + Sync {
        let from = (i64::from(first.0), i64::from(first.1));
        let pressed = (self.mask == PaintMask::Pressed).then(|| {
            let laid = ground.area().laid();
            (
                laid.block_at(level, from, columns, rows),
                laid.at(self.began),
            )
        });
        let corners = self.steeper_than.map(|steeper| {
            let corners = ground
                .heights
                .grid()
                .block_kept(level, from, columns + 1, rows + 1);
            (corners, steeper)
        });
        let spacing = TileKey::spacing(level).0;
        move |column, row| {
            let (x, y) = ((column - first.0) as usize, (row - first.1) as usize);
            let wet = || {
                let at = PaintMap::pixel_pos(column << level, row << level);
                ground.liquid.depth_at(ground.heights, at).0 > 0.0
            };
            let masked = match self.mask {
                PaintMask::Anywhere => true,
                PaintMask::Pressed => pressed.as_ref().is_some_and(|(terrains, pressed)| {
                    terrains[y * columns as usize + x] == *pressed
                }),
                PaintMask::UnderLiquid => wet(),
                PaintMask::DryGround => !wet(),
            };
            masked
                && corners.as_ref().is_none_or(|(corners, steeper)| {
                    let across = columns as usize + 1;
                    let corner = |dx: usize, dy: usize| meters(corners[(y + dy) * across + x + dx]);
                    let east = (corner(1, 0) - corner(0, 0) + corner(1, 1) - corner(0, 1)) / 2.0;
                    let south = (corner(0, 1) - corner(0, 0) + corner(1, 1) - corner(1, 0)) / 2.0;
                    (east.hypot(south) / spacing).atan().to_degrees() > f64::from(steeper.0)
                })
        }
    }
}

/// Lays the terrain at `index` among the area's under the brush at `at`, where `keeps` lets it:
/// wholly where the brush is strong, and dithered toward its rim as its falloff weakens, so a
/// painted edge frays instead of cutting.
fn paint(
    paint: &mut PaintMap,
    brush: &Brush,
    index: u8,
    at: Pos<Meters>,
    ground: AreaReads<'_>,
    keeps: Keeps,
) {
    let level = brush.level(paint.top());
    let Some(reach) = Reach::of(paint.size(), level, false, brush, at) else {
        return;
    };
    let takes = keeps.within(ground, level, reach.first, reach.columns, reach.rows);
    paint.put_block(
        level,
        reach.first,
        reach.columns,
        reach.rows,
        |column, row| (reach.stamps(brush, column, row) && takes(column, row)).then_some(index),
    );
}

/// Takes all paint off under the brush at `at`, where `keeps` lets it, however coarse it was
/// laid: the ground shows what lies there where nothing is painted.
fn unpaint(
    paint: &mut PaintMap,
    brush: &Brush,
    at: Pos<Meters>,
    ground: AreaReads<'_>,
    keeps: Keeps,
) {
    let level = brush.level(paint.top());
    let Some(reach) = Reach::of(paint.size(), level, false, brush, at) else {
        return;
    };
    let takes = keeps.within(ground, level, reach.first, reach.columns, reach.rows);
    paint.unsay(
        level,
        reach.first,
        reach.columns,
        reach.rows,
        |column, row| reach.stamps(brush, column, row) && takes(column, row),
    );
}

/// Paints the terrain at `index` among the area's over the whole of `outline`, at the finest
/// level, where `keeps` lets it.
fn fill(
    paint: &mut PaintMap,
    outline: &[Pos<Meters>],
    index: u8,
    ground: AreaReads<'_>,
    keeps: Keeps,
) {
    let bounds = Rect::from_points(outline.iter().copied());
    let cell = TileKey::spacing(0).0;
    let (across, down) = paint.size().paint_pixels();
    let to = |at: f64, origin: f64, count: u32| {
        (((at - origin) / cell).floor().max(0.0) as u32).min(count - 1)
    };
    let first = (
        to(bounds.min_x(), GROUND_ORIGIN.x, across),
        to(bounds.min_y(), GROUND_ORIGIN.y, down),
    );
    let columns = to(bounds.max_x(), GROUND_ORIGIN.x, across) - first.0 + 1;
    let rows = to(bounds.max_y(), GROUND_ORIGIN.y, down) - first.1 + 1;
    let takes = keeps.within(ground, 0, first, columns, rows);
    paint.put_block(0, first, columns, rows, |column, row| {
        let at = PaintMap::pixel_pos(column, row);
        let within = (first.0..first.0 + columns).contains(&column)
            && (first.1..first.1 + rows).contains(&row);
        (within && inside_outline(outline, at) && takes(column, row)).then_some(index)
    });
}

/// A threshold in 0..1 fixed to the pixel, so a stroke's rim frays the same way however often the
/// brush passes over it.
fn dither(column: u32, row: u32) -> f32 {
    let mut hash = column.wrapping_mul(0x9E37_79B1) ^ row.wrapping_mul(0x85EB_CA77);
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(0x2C1B_3C6D);
    hash ^= hash >> 12;
    (hash & 0xFFFF) as f32 / 65536.0
}

/// The values of `level` within the brush at `at`, each with its distance from the brush's
/// centre: the samples of a sampled grid, which lie on the points between pixels, or else the
/// pixels, each by its middle: none past the ground, however far the brush reaches.
fn under(
    size: GroundSize,
    level: u8,
    sampled: bool,
    brush: &Brush,
    at: Pos<Meters>,
) -> impl Iterator<Item = (u32, u32, f64)> {
    let spacing = TileKey::spacing(level).0;
    let shift = if sampled { 0.0 } else { 0.5 };
    let reach = brush.radius.0;
    let first = Heightfield::sample_pos(0, 0);
    let along = move |at: f64, from: f64| (at - from) / spacing - shift;
    let range = move |middle: f64, from: f64, finest: u32| {
        let last = if sampled {
            (finest - 1).div_ceil(1 << level)
        } else {
            (finest - 1) >> level
        };
        (along(middle - reach, from).floor().max(0.0) as u32)
            ..=(along(middle + reach, from).ceil().max(0.0) as u32).min(last)
    };
    let (across, down) = if sampled {
        size.samples()
    } else {
        size.paint_pixels()
    };
    let (columns, rows) = (range(at.x, first.x, across), range(at.y, first.y, down));
    rows.flat_map(move |row| {
        columns.clone().filter_map(move |column| {
            let place = Pos::new(
                first.x + (f64::from(column) + shift) * spacing,
                first.y + (f64::from(row) + shift) * spacing,
            );
            let distance = place.distance(at).0;
            (distance <= reach).then_some((column, row, distance))
        })
    })
}

/// The values of a level within a brush, as [`under`] gives them, over the block that bounds
/// them: what a dab sets at once.
struct Reach {
    first: (u32, u32),
    columns: u32,
    rows: u32,
    distances: Vec<Option<f64>>,
}

impl Reach {
    /// The values of `level` within the brush at `at`; none when it reaches none.
    fn of(
        size: GroundSize,
        level: u8,
        sampled: bool,
        brush: &Brush,
        at: Pos<Meters>,
    ) -> Option<Reach> {
        let within: Vec<(u32, u32, f64)> = under(size, level, sampled, brush, at).collect();
        let first = (
            within.iter().map(|&(column, ..)| column).min()?,
            within.iter().map(|&(_, row, _)| row).min()?,
        );
        let last = (
            within.iter().map(|&(column, ..)| column).max()?,
            within.iter().map(|&(_, row, _)| row).max()?,
        );
        let (columns, rows) = (last.0 - first.0 + 1, last.1 - first.1 + 1);
        let mut distances = vec![None; (columns * rows) as usize];
        for (column, row, distance) in within {
            distances[((row - first.1) * columns + column - first.0) as usize] = Some(distance);
        }
        Some(Reach {
            first,
            columns,
            rows,
            distances,
        })
    }

    /// Whether the brush paints the pixel at `(column, row)`: the weaker its strength there, the
    /// fewer of the pixels round it do.
    fn stamps(&self, brush: &Brush, column: u32, row: u32) -> bool {
        self.distance(column, row).is_some_and(|distance| {
            let weight = brush.weight(distance);
            weight > 0.0 && weight >= dither(column, row)
        })
    }

    /// How far the value at `(column, row)` lies from the brush's centre; none outside it.
    fn distance(&self, column: u32, row: u32) -> Option<f64> {
        let x = column
            .checked_sub(self.first.0)
            .filter(|x| *x < self.columns)?;
        let y = row.checked_sub(self.first.1).filter(|y| *y < self.rows)?;
        self.distances[(y * self.columns + x) as usize]
    }
}

/// The values of a level over a brush's reach and `margin` beyond each side of it, read at once
/// before a dab changes them.
struct Around<T> {
    first: (i64, i64),
    columns: u32,
    values: Vec<T>,
}

impl<T: GroundValue> Around<T> {
    fn read(ground: &GroundGrid<T>, level: u8, reach: &Reach, margin: u32) -> Around<T> {
        let first = (
            i64::from(reach.first.0) - i64::from(margin),
            i64::from(reach.first.1) - i64::from(margin),
        );
        let (columns, rows) = (reach.columns + 2 * margin, reach.rows + 2 * margin);
        Around {
            first,
            columns,
            values: ground.block_at(level, first, columns, rows),
        }
    }

    /// The value at `(column, row)`, which lies within what was read.
    fn at(&self, column: u32, row: u32) -> T {
        let x = (i64::from(column) - self.first.0) as usize;
        let y = (i64::from(row) - self.first.1) as usize;
        self.values[y * self.columns as usize + x]
    }
}

fn meters(value: GroundHeight) -> f64 {
    f64::from(value.millimeters()) / 1000.0
}

/// Writes the stroke's terrain into the area at `bundle` as one step, made here and now: what its
/// files hold is encoded once something reads them, off the frame, and the area's view shows the
/// stroke until the content follows. Whether it made one.
pub fn commit(editor: &mut Editor, bundle: &str, stroke: Stroke) -> bool {
    let Some(nodes::SceneBundle::Area(before)) = nodes::bundle_of(editor, bundle) else {
        return false;
    };
    let Some(project) = editor.project.as_ref() else {
        return false;
    };
    let mut area = (*before).clone();
    let reader = project.reader();
    let here = name_of_thing(project, bundle);
    let named = |path: Option<&str>| path.map(|path| name_of_thing(project, path));
    let terrain = |terrain: TerrainId| named(reader.path_of(terrain));
    let liquid = |liquid: LiquidId| named(reader.path_of(liquid));
    let label = match stroke.what {
        StrokeKind::Sculpt(mode) => format!("{} the ground of {here}", title(mode.as_ref())),
        StrokeKind::Paint {
            terrain: painted, ..
        } => format!(
            "Paint {} on {here}",
            terrain(painted).unwrap_or_else(|| "terrain".to_owned())
        ),
        StrokeKind::Unpaint { .. } => format!("Take hand paint off {here}"),
        StrokeKind::Flood { liquid: poured } => format!(
            "Flood {here} with {}",
            liquid(poured).unwrap_or_else(|| "liquid".to_owned())
        ),
        StrokeKind::Pour(pour) => match pour.liquid() {
            Some(poured) => format!(
                "Lay {} on {here}",
                liquid(poured).unwrap_or_else(|| "liquid".to_owned())
            ),
            None => format!("Take liquid off {here}"),
        },
    };
    area.heights = (*stroke.heights).clone();
    area.paint = (*stroke.paint).clone();
    area.liquid = (*stroke.liquid).clone();
    area.liquid_map = (*stroke.liquid_map).clone();
    area.terrains = stroke.terrains.clone();
    area.liquids = stroke.liquids.clone();
    let relief = stroke.heights.relief();
    area.relief = ReliefLimits {
        lowest: relief.lowest,
        highest: relief.highest,
    };
    let changed = match area.ground_files_changed(&before, bundle) {
        Ok(changed) => changed,
        Err(error) => {
            editor.warn(format!("{here} does not write: {error}"));
            return false;
        }
    };
    let mut edit = ContentEdit::new(label);
    for file in changed {
        match file.encode {
            Some(encode) => edit.write_as_is(file.path, FileBytes::later(encode)),
            None => edit.remove(file.path),
        };
    }
    let fields = (area.terrains != before.terrains
        || area.liquids != before.liquids
        || area.relief != before.relief)
        .then(|| match project.unfinished::<AreaDef>(bundle) {
            Some(read) => read.write_fields(&area),
            None => reader.write_fields(bundle, &area),
        });
    let written = fields.transpose().map_err(|error| error.to_string());
    let written = written.and_then(|fields| {
        if let Some((file, bytes)) = fields {
            edit.write_as_is(file, FileBytes::from(bytes));
        }
        let scene = nodes::SceneBundle::Area(Arc::new(area));
        edit.change_scene(&reader, bundle, scene, SceneChanges::default())
            .map(drop)
    });
    if let Err(error) = written {
        editor.warn(format!("{here} does not write: {error}"));
        return false;
    }
    let before = project.files.step();
    if !editor.apply_in(bundle, edit) {
        return false;
    }
    let Some(project) = editor.project.as_ref() else {
        return false;
    };
    let (step, held) = (project.files.step(), project.files_held(bundle));
    let view = editor.views.area.view_mut(&super::view_key(bundle));
    let terrain = stroke.terrain();
    (view.grounds).keep(held, terrain.clone(), stroke.kept_bytes());
    view.written = Some(super::WrittenStroke {
        terrain,
        step,
        is_all: true,
    });
    step != before
}

fn title(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

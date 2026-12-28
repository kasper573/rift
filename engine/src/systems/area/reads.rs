//! What lies and what is stood on at a place of an area, read by one of the doors to its ground:
//! at hand on a frame, whole off it.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bevy_ecs::world::World;
use bevy_math::{Vec3, Vec3Swizzles};

use super::area_def::REGION_READS;
use super::laid_things::StoodDeck;
use super::sky::SkyOver;
use super::standing::{Area, LiquidLying};
use super::stood_things::{StoodPiece, spot};
use super::{
    AreaClimb, ClimateRegion, PropId, PropPlacement, ReachEnd, RegionClimate, SnapSurfaces,
    TerrainId, WeatherRegion, rain, walk,
};
use crate::core::audio::playback::SfxId;
use crate::core::content::Content;
use crate::core::geometry::inside_outline;
use crate::core::ground::{
    BuildingKey, HeightReads, HousedIn, LaidReads, LiquidReads, StoodOn, TileKey, UpperFloor,
};
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::units::{
    CellPos, Celsius, Degrees, GridDims, GroundCell, MeterSize, Meters, Storey, StoreyPos,
};
use crate::core::work::{NoFrames, OffFrame};
use crate::systems::build::{BuiltPiece, BuiltShape, GroundUnder, LaidUpon};
use crate::systems::liquid::Footing;
use crate::systems::movement::field::WalkChunk;
use crate::systems::population::LivedUpon;

/// An area read a point at a time, through the door to its ground its reader took:
/// [`Area::at_hand`] or [`Area::whole`].
#[derive(Clone, Copy)]
pub struct AreaReads<'a> {
    area: &'a Area,
    pub heights: HeightReads<'a>,
    pub liquid: LiquidReads<'a>,
    /// Where it is read whole, what works out here what isn't in memory.
    pub(super) off: Option<&'a OffFrame>,
    /// Set where a walk asked about ground nobody has worked out yet.
    pub(super) walked_unknown: Option<&'a AtomicBool>,
}

impl Area {
    /// The area read at hand: its ground as memory has it, coarser where it must be, so a frame
    /// may read it ([`crate::core::ground::GroundGrid::at_hand`]).
    pub fn at_hand(&self) -> AreaReads<'_> {
        AreaReads {
            area: self,
            heights: self.heights.at_hand(),
            liquid: self.liquid.at_hand(),
            off: None,
            walked_unknown: None,
        }
    }

    /// The area read whole: what of its ground isn't in memory is worked out by the read.
    pub fn whole<'a>(&'a self, off: &'a OffFrame) -> AreaReads<'a> {
        AreaReads {
            area: self,
            heights: self.heights.whole(off),
            liquid: self.liquid.whole(off),
            off: Some(off),
            walked_unknown: None,
        }
    }

    /// What `ask` comes to, read at hand: none where a walk it asks about crosses ground nobody has
    /// worked out where bodies walk on yet, which is noted as missed.
    pub fn known<T>(&self, ask: impl FnOnce(AreaReads<'_>) -> T) -> Option<T> {
        let unknown = AtomicBool::new(false);
        let told = ask(AreaReads {
            walked_unknown: Some(&unknown),
            ..self.at_hand()
        });
        (!unknown.into_inner()).then_some(told)
    }

    /// The area read whole where `off` lets what isn't in memory be worked out, at hand otherwise.
    pub fn read<'a>(&'a self, off: Option<&'a OffFrame>) -> AreaReads<'a> {
        off.map_or_else(|| self.at_hand(), |off| self.whole(off))
    }

    /// Every piece its buildings and its laid works are built of, where it stands.
    pub fn pieces(&self) -> impl Iterator<Item = &BuiltPiece> {
        let pieces = self.parts.every::<StoodPiece>().into_iter();
        pieces.map(|(_, piece)| &piece.0)
    }

    /// The pieces standing over some of `stretch`.
    pub fn pieces_over(&self, stretch: Rect<Meters>) -> impl Iterator<Item = &BuiltPiece> {
        let near = self.parts.near::<StoodPiece>(stretch).into_iter();
        near.map(|(_, piece)| &piece.0)
    }

    /// The shape of every piece, once for each piece built as it.
    pub fn built_shapes(&self) -> impl Iterator<Item = &Arc<BuiltShape>> {
        self.pieces().map(|piece| &piece.shape)
    }

    /// What its props that snap to the ground rest on.
    pub fn snap_surfaces(&self) -> SnapSurfaces<'_> {
        SnapSurfaces::of(&self.parts)
    }

    /// Every prop the area's placed props, scatters and stands may stand, once each and in order.
    pub fn prop_kinds(&self) -> BTreeSet<PropId> {
        let brought = self.parts.summed::<PropId>().copied();
        brought.chain(self.stands().kinds()).collect()
    }

    /// Whether reads at hand of its ground found any missing that nobody has worked out yet.
    pub fn missed_any(&self) -> bool {
        self.heights.missed_any()
            || self.liquid.missed_any()
            || self.liquid_map.missed_any()
            || self.paint.missed_any()
            || self.rain.missed_any()
            || self.warmth.missed_any()
            || !lock(&self.grown_missed).is_empty()
            || !lock(&self.walks_missed).is_empty()
    }

    /// Works out what reads at hand of its ground found missing: for a thread beside the one that
    /// reads.
    pub fn work_out_missed(&self, off: &OffFrame) {
        self.heights.work_out_missed();
        self.liquid.work_out_missed();
        self.liquid_map.work_out_missed();
        self.paint.read_missed();
        self.rain.work_out_missed();
        self.warmth.work_out_missed();
        let grown = std::mem::take(&mut *lock(&self.grown_missed));
        for chunk in grown {
            self.grown_in(chunk, off);
        }
        let walked = std::mem::take(&mut *lock(&self.walks_missed));
        for place in walked {
            self.parts.at::<WalkChunk>(place, off);
        }
    }
}

impl GroundUnder for AreaReads<'_> {
    fn heights(&self, _: Pos<Meters>) -> HeightReads<'_> {
        self.heights
    }

    fn liquid(&self, _: Pos<Meters>) -> LiquidReads<'_> {
        self.liquid
    }
}

impl LaidUpon for AreaReads<'_> {
    fn stood(&self, _: Pos<Meters>) -> &StoodOn {
        self.area.stood_on()
    }
}

impl LivedUpon for AreaReads<'_> {
    fn housed_at(&self, at: Pos<Meters>) -> Option<BuildingKey> {
        let housed = self.area.building_at(at, Storey::GROUND);
        housed.map(|building| building.key)
    }

    fn terrain_at(&self, at: Pos<Meters>) -> Option<TerrainId> {
        let number = self.laid().at(at);
        self.area.terrains.get(usize::from(number)).copied()
    }

    fn lying_at(&self, at: Pos<Meters>) -> Option<LiquidLying> {
        AreaReads::lying_at(*self, at)
    }

    fn waded_at(&self, at: Pos<Meters>) -> bool {
        let number = || self.heights.beside(&self.area.liquid_map).at(at);
        self.lying_at(at).is_some() && self.area.afoot_in(number()).footing != Footing::Solid
    }
}

impl<'a> AreaReads<'a> {
    /// `area` read as `world` may read it: whole where it has no frames to hold up, at hand where
    /// it draws them. For what a server and a client both work out.
    pub fn in_world(world: &'a World, area: &'a Area) -> AreaReads<'a> {
        area.read(world.get_resource::<NoFrames>().map(NoFrames::off))
    }

    pub fn area(self) -> &'a Area {
        self.area
    }

    /// The area's paint as it lies on its heights under its air.
    pub fn laid(self) -> LaidReads<'a> {
        let laid = self.area.laid();
        self.off
            .map_or_else(|| laid.at_hand(), |off| laid.whole(off))
    }

    /// The liquid lying at `at` and how deep it stands there: none on dry ground.
    pub fn lying_at(self, at: Pos<Meters>) -> Option<LiquidLying> {
        let depth = self.liquid.depth_at(self.heights, at);
        if depth.0 <= 0.0 {
            return None;
        }
        let liquid = *self.area.liquids.get(usize::from(
            self.heights.beside(&self.area.liquid_map).at(at),
        ))?;
        Some(LiquidLying { liquid, depth })
    }

    /// The liquid a body on foot at `at` on the ground's storey stands in: none on dry ground,
    /// on a deck laid over the liquid, nor on a liquid walked on as ground is.
    pub fn immersed(self, content: &Content, at: Pos<Meters>) -> Option<LiquidLying> {
        self.lying_at(at)
            .filter(|lying| lying.liquid.get(content).footing() != Footing::Solid)
            .filter(|_| self.area.stood_on().deck_at(at).is_none())
    }

    /// The liquid a body on foot standing at `at` stands in: none over the ground's storey,
    /// nor on the rise of a climb.
    pub fn immersed_on(self, content: &Content, at: StoreyPos) -> Option<LiquidLying> {
        if !at.storey.is_ground() || self.area.rise_under(at).is_some() {
            return None;
        }
        self.immersed(content, at.pos)
    }

    /// Where a character lands in the area with nowhere else to go: the walkable ground nearest its
    /// middle, within a tile of it.
    pub fn fallback_spawn(self) -> Pos<Meters> {
        let middle = self.area.center();
        self.walk().nearest(middle).unwrap_or(middle)
    }

    /// The storey a prop placed in the area stands on: that of the highest floor over the
    /// ground lying where it stands that its foot stands no lower than, the ground's without.
    pub fn storey_of(self, placed: &PropPlacement) -> Storey {
        storey_under(&self, placed)
    }

    /// How high what a body stands on at `at` lies: the ground, a deck laid over it, or the
    /// surface of a liquid walked on as ground is where one lies over it.
    pub fn stood_at(self, at: Pos<Meters>) -> Meters {
        self.area.stood_on().stood_at(self.heights, self.liquid, at)
    }

    /// The share of its pace a body on foot standing at `at` keeps: all of it on a floor or a
    /// deck, and on the ground what the liquid it wades leaves it. What a climb leaves of it is
    /// the walk's along the climb to tell.
    pub fn pace_at(self, content: &Content, at: impl Into<StoreyPos>) -> f32 {
        let at = at.into();
        if !at.storey.is_ground() || self.area.stood_on().deck_at(at.pos).is_some() {
            return 1.0;
        }
        self.immersed_on(content, at)
            .map_or(1.0, |immersed| immersed.pace_kept(content))
    }

    /// Which way and how fast the liquid lying at `at` runs, in metres a second east and south:
    /// down the fall of its surface, as fast as the liquid runs down a fall that steep. None
    /// where none lies, or it lies still.
    pub fn flow_at(self, content: &Content, at: Pos<Meters>) -> Option<Offset<Meters>> {
        let lying = self.lying_at(at)?;
        let liquid = lying.liquid.get(content);
        let flow = liquid.flow?;
        let level = |at: Pos<Meters>| self.liquid.surface_over(self.heights, at);
        let here = level(at)?;
        let reach = TileKey::spacing(0).0;
        let falls = |east: f64, south: f64| {
            let ahead = level(at + Offset::new(east, south)).unwrap_or(here);
            let behind = level(at - Offset::new(east, south)).unwrap_or(here);
            (behind.0 - ahead.0) / (2.0 * reach)
        };
        let down = Offset::new(falls(reach, 0.0), falls(0.0, reach));
        let fall = down.length();
        (fall > 0.0).then(|| down * (flow.speed(liquid.viscosity, fall).0.0 / fall))
    }

    /// How fast the liquid lying at `at` carries whoever stands in it there, in metres a second
    /// east and south: as much of its flow as it carries a body along, the less the shallower
    /// it is waded. None where nothing carries.
    pub fn carries_at(self, content: &Content, at: Pos<Meters>) -> Option<Offset<Meters>> {
        let lying = self.immersed(content, at)?;
        let liquid = lying.liquid.get(content);
        let carries = liquid
            .flow
            .map(|flow| flow.carries)
            .filter(|carries| *carries > 0.0)?;
        let deep = match liquid.footing() {
            Footing::Waded(wading) => (lying.depth.0 / wading.deepest.0).clamp(0.0, 1.0),
            Footing::Solid | Footing::Barred => 1.0,
        };
        Some(self.flow_at(content, at)? * (f64::from(carries) * deep))
    }

    /// The share of the downpour that falls at `at`, 0 none to 1 all of it.
    pub fn rain_share(self, at: Pos<Meters>) -> f32 {
        self.heights
            .beside(&self.area.rain)
            .share_at(at, rain::RAIN_CELL) as f32
    }

    /// How warm the air lies over the ground at `at`, read at the coarsest levels whose samples lie
    /// no farther apart than `spacing`: none in an area that says nothing of its air.
    pub fn warmth_at(self, at: Pos<Meters>, spacing: Meters) -> Option<Celsius> {
        let air = self.area.air?;
        Some(
            air.warmth(
                self.heights
                    .beside(&self.area.warmth)
                    .warmth_at(at, spacing),
                self.heights.height_at_spacing(at, spacing),
            ),
        )
    }

    /// The region `at` of the area's weather, and the climate its course runs in: the
    /// air's warmth over its ground and its share of the downpour, as its middle has them over a
    /// stretch as wide as a few of the region's own.
    pub fn weather_region(self, at: WeatherRegion) -> ClimateRegion {
        let (middle, spacing) = self.climate_read(at);
        ClimateRegion {
            at,
            climate: RegionClimate {
                warmth: self.warmth_at(middle, spacing),
                wetness: (self.area.rain.is_said()).then(|| {
                    self.heights
                        .beside(&self.area.rain)
                        .share_at(middle, spacing) as f32
                }),
            },
        }
    }

    /// Whether [`AreaReads::weather_region`] tells the region `at` as its ground is.
    pub fn knows_region(self, at: WeatherRegion) -> bool {
        let (middle, spacing) = self.climate_read(at);
        let (rain, warmth) = (
            self.heights.beside(&self.area.rain),
            self.heights.beside(&self.area.warmth),
        );
        self.heights.knows(middle, spacing)
            && rain.knows(middle, spacing)
            && warmth.knows(middle, spacing)
    }

    /// Where the climate of the region `at` is read, and how finely.
    fn climate_read(self, at: WeatherRegion) -> (Pos<Meters>, Meters) {
        let bounds = self.area.size.bounds();
        let wide =
            (self.area.weather.patches).map_or(bounds.width().max(bounds.height()), |wide| wide.0);
        (
            self.area.weather.region_middle(at, bounds),
            Meters(wide / REGION_READS),
        )
    }

    /// The part of a building `placed` stands in, by the floor it stands on.
    pub fn housing(self, placed: &PropPlacement) -> Option<HousedIn> {
        self.housing_at(placed.at, placed.rise)
    }

    /// The part of a building what lies `over` the ground at `at` is in, by the floor under it.
    pub fn housing_at(self, at: Pos<Meters>, over: Meters) -> Option<HousedIn> {
        housing(self.area.stood_on(), self.heights, (at, over))
    }

    /// How high what a body on `storey` stands on at `at` lies: the ground, a deck or a liquid
    /// walked on for the ground's storey, a floor for one above, and a climb for a body on one.
    pub fn height_at(self, at: Pos<Meters>, storey: Storey) -> Meters {
        self.area
            .stood_on()
            .height_on(self.heights, self.liquid, at, storey)
    }

    /// How high the tallest prop of its storey taking up what is stood on at `at` stands
    /// there, as its model tells it; none where no footprint of the storey covers the point.
    pub fn top_over(self, content: &Content, at: StoreyPos) -> Option<Meters> {
        let StoreyPos { pos: at, storey } = at;
        self.area
            .footprints_within(Rect::new(at, Size::zero()))
            .filter(|obstacle| inside_outline(&obstacle.outline, at) && obstacle.storey == storey)
            .filter_map(|obstacle| {
                let model = obstacle.placed.prop.get(content).info(content)?;
                let ground = (self.heights, self.liquid);
                let stands = self.area.snap_surfaces().stand(ground, &obstacle.placed);
                let local = stands.into_model(at, stands.foot).xz();
                let height = model.top.over(local)?;
                Some(Meters(
                    stands.out_of_model(Vec3::new(local.x, height, local.y)).y,
                ))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// How far apart two bodies stand, as what reaches from one to the other measures it: over
    /// the ground alone for two on one storey, and with how much higher one stands than the
    /// other for two on different storeys, or with one on the rise of a climb.
    pub fn apart(self, a: StoreyPos, b: StoreyPos) -> Meters {
        let over = a.pos.distance_to(b.pos);
        let level = a.storey == b.storey
            && (!self.area.parts.any::<AreaClimb>()
                || (self.area.rise_under(a).is_none() && self.area.rise_under(b).is_none()));
        if level {
            return Meters(over);
        }
        let rise = self.height_at(a.pos, a.storey).0 - self.height_at(b.pos, b.storey).0;
        Meters(over.hypot(rise))
    }

    /// Whether what stands at `from` reaches what stands at `to` from no farther than `range`:
    /// near enough, a storey's height counted, with a clear line between the two under the sky
    /// of `sky`.
    pub fn reaches(self, from: ReachEnd, to: ReachEnd, range: Meters, sky: SkyOver) -> bool {
        self.apart(from.at, to.at) <= range && self.sees(from, to, sky)
    }

    /// Whether the line between what stands at `from` and what stands at `to` is clear of
    /// everything built, under the sky of `sky`.
    pub fn sees(self, from: ReachEnd, to: ReachEnd, sky: SkyOver) -> bool {
        if self.area.shuts_no_line() {
            return true;
        }
        let end = |end: ReachEnd| {
            let stood = self.height_at(end.at.pos, end.at.storey);
            (end.at.pos, Meters(stood.0 + end.over.0))
        };
        self.area.clear_line(end(from), end(to), sky)
    }

    /// What a foot put down by a body standing at `at` sounds like: over the ground's storey
    /// the floor laid there, and on it the deck laid there where it says, else the liquid's
    /// surface where liquid stands over the ground, and else the terrain painting most of the
    /// cell.
    pub fn footstep_at(self, at: impl Into<StoreyPos>) -> Option<SfxId> {
        let StoreyPos { pos: at, storey } = at.into();
        if !storey.is_ground() {
            return self.area.floor_footstep(at, storey).copied();
        }
        let cell = self.area.size.grid().cell_under(at)?;
        let underfoot = || self.area.underfoot_of(self.laid().dominant(cell));
        if let Some(StoodDeck { footstep, .. }) = self.area.deck_laid_at(at) {
            return Some(footstep.unwrap_or_else(underfoot));
        }
        let lying = usize::from(self.heights.beside(&self.area.liquid_map).at(at));
        let wading = (self.area.wading.get(lying))
            .filter(|_| self.liquid.depth_at(self.heights, at).0 > 0.0);
        Some(wading.copied().unwrap_or_else(underfoot))
    }

    /// The metre cells reaching into `rect` whose ground is too steep for anyone to climb, each
    /// with how steep it is.
    pub fn too_steep(self, rect: Rect<Meters>) -> Vec<(CellPos, Degrees)> {
        walk::too_steep(self, rect)
    }

    /// How steep the ground round `at` is where it is too steep for anyone to climb.
    pub fn too_steep_at(self, at: Pos<Meters>) -> Option<Degrees> {
        let cell = self.area.size.grid().cell_under(at)?;
        let found = self.too_steep(Rect::new(cell.center(), Size::zero()));
        found.first().map(|(_, slope)| *slope)
    }
}

/// As [`AreaReads::storey_of`], over the ground of `upon`.
pub(super) fn storey_under(upon: &dyn LaidUpon, placed: &PropPlacement) -> Storey {
    let stood = upon.stood(placed.at);
    if stood.floors_within(spot(placed.at)).next().is_none() {
        return Storey::GROUND;
    }
    floor_under(stood, upon.heights(placed.at), (placed.at, placed.rise))
        .map_or(Storey::GROUND, |floor| floor.storey)
}

/// The part of a building what lies `over` the ground at `at` is in: the storey of the floor
/// under it, where a building's roof or storeys lie over that floor.
pub(super) fn housing(
    stood: &StoodOn,
    heights: HeightReads<'_>,
    placed: (Pos<Meters>, Meters),
) -> Option<HousedIn> {
    floor_under(stood, heights, placed)
        .and_then(|floor| Some(HousedIn::on(floor.under?, floor.storey)))
}

/// How far under a floor the foot of a prop may stand and the prop still stand on the floor.
const STANDS_WITHIN: f64 = 0.25;

/// The floor over the ground what lies `over` what is stood on at `at` on the ground's storey
/// stands on: the highest lying there that it lies no lower than, none for what is on the
/// ground's storey.
fn floor_under<'a>(
    stood: &'a StoodOn,
    heights: HeightReads<'_>,
    (at, over): (Pos<Meters>, Meters),
) -> Option<&'a UpperFloor> {
    let mut round = stood
        .floors_within(Rect::from_points([at]))
        .filter(|floor| inside_outline(&floor.outline, at))
        .peekable();
    round.peek()?;
    let under = stood
        .deck_at(at)
        .map_or_else(|| heights.height_at(at), |deck| deck.height_at(at));
    let foot = under.0 + over.0;
    round
        .filter(|floor| floor.height.0 <= foot + STANDS_WITHIN)
        .max_by_key(|floor| floor.storey)
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

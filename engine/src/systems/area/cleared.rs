//! The ground taken by what stands in an area, which nothing is strewn or grown on.

use std::sync::Arc;

use super::automatic::SKIP_REACH;
use super::grown::GrownUpon;
use super::laid_scene::AreaModules;
use super::laid_things::{ClimbLaid, StoodDeck, WayLaid};
use super::prop::{Footprint, Wades, outlines_meet};
use super::stand::Stands;
use super::stood_things::{StoodObject, own_module};
use super::{Area, Flattened, LaidModule, PropPlacement, scenery};
use crate::core::geometry::inside_outline;
use crate::core::ground::{HeightReads, LiquidReads};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{Asking, HeldParts, Laying, SceneField, ScenePart};
use crate::core::units::Meters;

/// An outline nothing is strewn or grown within.
#[derive(PartialEq)]
pub(super) struct ClearedGround(pub Vec<Pos<Meters>>);

/// Where the patches of an area strew nothing and its terrains grow nothing: on the ground something
/// takes, and where a prop the ground grows is left out.
pub struct StrewClearing {
    taken: HeldParts<AreaModules, ClearedGround>,
    /// The places the area leaves out the prop nearest each.
    skips: Vec<Pos<Meters>>,
    /// Where a prop the ground grows is left out, each just where it would stand.
    left_out: Vec<Pos<Meters>>,
}

/// The heights and the liquid something grows on.
pub type GrownOn<'a> = (HeightReads<'a>, LiquidReads<'a>);

impl Area {
    pub fn strew_clearing(&self) -> &StrewClearing {
        self.parts.field()
    }
}

impl StrewClearing {
    /// Whether a prop with `footprint` strewn at `placed` grows there: clear of the ground taken, and
    /// where liquid lies over the ground, only as `wades` lets it.
    pub fn lets_grow(
        &self,
        (heights, liquid): GrownOn<'_>,
        (placed, footprint): (&PropPlacement, &Footprint),
        wades: &Wades,
    ) -> bool {
        let depth = || {
            let surface = liquid.surface_over(heights, placed.at)?;
            Some(Meters(surface.0 - heights.height_at(placed.at).0))
        };
        let depth = (!liquid.grid().is_dry()).then(depth).flatten();
        wades.grows(placed.at, depth) && self.keeps_clear(placed, footprint)
    }

    /// [`StrewClearing::lets_grow`] by the liquid and the ground read no finer than `spacing`,
    /// making no finer tile of either.
    pub fn lets_grow_from_afar(
        &self,
        (heights, liquid): GrownOn<'_>,
        (placed, footprint): (&PropPlacement, &Footprint),
        wades: &Wades,
        spacing: Meters,
    ) -> bool {
        let depth = || {
            let surface = liquid.surface_over_spacing(heights, placed.at, spacing)?;
            let ground = heights.height_at_spacing(placed.at, spacing);
            Some(Meters(surface.0 - ground.0))
        };
        let depth = (!liquid.grid().is_dry()).then(depth).flatten();
        wades.grows(placed.at, depth) && self.keeps_clear(placed, footprint)
    }

    /// Whether neither where the prop stands nor any of its own footprint lies on ground taken.
    fn keeps_clear(&self, placed: &PropPlacement, footprint: &Footprint) -> bool {
        if self.left_out.contains(&placed.at) {
            return false;
        }
        let own = footprint.outlines(placed.at, placed.yaw, placed.scale);
        let reach = Rect::from_points(own.iter().flatten().copied().chain([placed.at]));
        let taken = self.taken.near(reach).into_iter();
        taken.map(|(_, taken)| &taken.0).all(|taken| {
            !inside_outline(taken, placed.at) && own.iter().all(|part| !outlines_meet(part, taken))
        })
    }

    /// What it clears, told in the scene's order.
    pub(super) fn told(&self) -> String {
        let taken = self.taken.every().into_iter();
        let taken: Vec<_> = taken.map(|(_, taken)| &taken.0).collect();
        format!("{taken:?} {:?}", self.left_out)
    }
}

impl SceneField<AreaModules> for StrewClearing {
    fn after(before: Option<&StrewClearing>, laying: &Laying<AreaModules>) -> StrewClearing {
        let (upon, stands) = (laying.field::<GrownUpon>(), laying.setting::<Stands>());
        let mut clearing = StrewClearing {
            taken: laying.held::<ClearedGround>(),
            skips: upon.skips.clone(),
            left_out: Vec::new(),
        };
        let reach = SKIP_REACH.0 + stands.reach().0;
        let decided_by = |skip: &Pos<Meters>| {
            let near = Rect::new(*skip, Size::zero()).inflate(reach, reach);
            scenery::as_wide_as_read(near)
        };
        let stays = before.filter(|before| {
            let mut near = upon.skips.iter().map(decided_by);
            before.skips == upon.skips
                && !near.any(|near| laying.changed().iter().any(|spot| spot.intersects(&near)))
        });
        clearing.left_out = match stays {
            Some(before) => before.left_out.clone(),
            None => upon.places_left_out(stands, &clearing, laying.off()),
        };
        clearing
    }

    fn apart(&self, was: &StrewClearing) -> Vec<Rect<Meters>> {
        let only_in = |these: &StrewClearing, those: &StrewClearing| -> Vec<Rect<Meters>> {
            let these = these.left_out.iter();
            let only = these.filter(|at| !those.left_out.contains(at));
            only.map(|&at| Rect::new(at, Size::zero())).collect()
        };
        let mut apart = self.taken.apart_from(&was.taken);
        apart.extend(only_in(self, was));
        apart.extend(only_in(was, self));
        apart
    }
}

impl ScenePart<AreaModules> for ClearedGround {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<ClearedGround> {
        let content = asking.content();
        let footprint = |placed: &PropPlacement| {
            let footprint = &placed.prop.get(content).footprint;
            footprint.outlines(placed.at, placed.yaw, placed.scale)
        };
        let outlines = match &own_module(asking).module {
            LaidModule::Prop(placed) => footprint(placed),
            LaidModule::Object(_) => {
                let stood = asking.own::<StoodObject>().iter();
                stood.flat_map(|object| footprint(&object.placed)).collect()
            }
            LaidModule::Floor(_) => decked(asking).collect(),
            LaidModule::Way(_) => {
                let dry = asking.own::<WayLaid>().iter();
                let dry = dry.flat_map(|laid| laid.dry.iter().cloned());
                dry.chain(decked(asking)).collect()
            }
            LaidModule::Building(_) | LaidModule::Climb(_) => {
                let climbs = asking.own::<ClimbLaid>().iter();
                climbs.map(|climb| climb.laid.line.taken()).collect()
            }
            _ => Vec::new(),
        };
        outlines.into_iter().map(ClearedGround).collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::from_points(self.0.iter().copied()))
    }
}

/// The outlines of the decks the module of the parts lays.
fn decked<'a>(asking: &Asking<'a, AreaModules>) -> impl Iterator<Item = Vec<Pos<Meters>>> + 'a {
    let decks = asking.own::<StoodDeck>().iter();
    decks.map(|laid| laid.deck.outline.clone())
}

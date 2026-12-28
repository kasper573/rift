use super::said::{warps, warps_at};
use super::standing::loaded;
use super::walk::{AreaWalk, WalkReach};
use super::{Place, character_select};
use crate::core::content::{Content, ContentProblem};
use crate::core::ground::TILE_SIDE;
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::Meters;
use crate::core::work::OffFrame;

/// What is wrong with the ground a game starts on at `start`, where a warp leads into its area too:
/// nothing where a walk leads out of that ground, or to one.
pub fn check_start(content: &Content, start: Place, off: &OffFrame) -> Option<ContentProblem> {
    let warps = warps(content, start.area);
    let area = loaded(content, start.area).filter(|_| !warps.is_empty())?;
    let walk = area.whole(off).walk();
    let leads_to_warp = |led: &Led| {
        let mut warps = warps.iter();
        warps.any(|(_, warp)| led.touches(warp.shape.bounds()))
    };
    let step = area.bodies.spacing();
    let at = walk.walkable(start.at).then_some(start.at)?;
    let shut_in = ShutIn::found(&walk, (at, step), leads_to_warp)?;
    Some(shut_in.told("the initial spawn"))
}

/// Ground from which no walk as long as the game lets one be leads out, nor to anywhere whoever goes
/// on foot comes into its area: where it was asked about, and the nearest ground a walk does lead out
/// of.
pub(super) struct ShutIn {
    at: Pos<Meters>,
    nearest: Option<Pos<Meters>>,
}

/// The ground a walk leads over, as far round where it set out as one may go.
pub(super) struct Led<'w, 'a> {
    walk: &'w AreaWalk<'a>,
    reached: WalkReach,
    pub window: Rect<Meters>,
}

impl ShutIn {
    /// Whether the ground round `at` is shut in, `enters` telling whether a walk was found to lead to
    /// an entrance: looked at only as far round it as the longest walk goes, however wide the area is,
    /// and for the nearest way out along rings `step` apart.
    pub fn found(
        walk: &AreaWalk,
        (at, step): (Pos<Meters>, Meters),
        enters: impl Fn(&Led) -> bool,
    ) -> Option<ShutIn> {
        let reach = walk.longest().0.max(TILE_SIDE.0);
        let led = |from: Pos<Meters>| {
            let window = Rect::new(from, Size::zero()).inflate(reach, reach);
            let reached = walk.reach(from, window);
            Led {
                walk,
                reached,
                window,
            }
        };
        let out = |led: &Led| led.reached.leaves() || enters(led);
        let round = led(at);
        if out(&round) {
            return None;
        }
        let beyond = |spot| !round.reached.holds(walk, spot) && out(&led(spot));
        Some(ShutIn {
            at,
            nearest: walk.nearest_where(at, step, beyond),
        })
    }

    pub fn told(&self, what: &str) -> ContentProblem {
        ContentProblem::new(
            "unreachable",
            format!("{what} at {}", describe_point(self.at)),
            "ground a walk leads out of, or a warp into the area or the spawn reaches",
        )
        .near(self.nearest.map(describe_point))
        .at_spot(self.nearest)
        .flaw()
    }
}

impl Led<'_, '_> {
    pub fn touches(&self, bounds: Rect<Meters>) -> bool {
        self.reached.touches(self.walk, bounds)
    }
}

/// `place` when a character can be put there, else the nearest place of its area where one can:
/// on walkable ground, outside every warp object. None where the area has no such place.
pub fn standable(content: &Content, place: Place, off: Option<&OffFrame>) -> Option<Place> {
    if check_place(content, place, off).is_ok() {
        return Some(place);
    }
    let area = loaded(content, place.area)?;
    let at = area.read(off).walk_on(place.storey, false).nearest_where(
        place.at,
        area.bodies.spacing(),
        |at| !warps_at(content, place.area, at),
    )?;
    Some(Place { at, ..place })
}

/// Whether a character can be put at `place`, on ground worked out where `off` lets it be, and
/// otherwise as far as it is at hand.
pub fn check_place(
    content: &Content,
    place: Place,
    off: Option<&OffFrame>,
) -> Result<(), ContentProblem> {
    if character_select::is_select(content, place.area) {
        return Err(ContentProblem::new(
            "not a world",
            format!("{} {}", place.area.path(content), describe_point(place.at)),
            "a place in an area players play in: the character select scene is only seen",
        ));
    }
    let Some(area) = loaded(content, place.area) else {
        return Ok(());
    };
    let walk = area.read(off).walk_on(place.storey, false);
    let key = place.area.path(content);
    let problem = |rule: &'static str, found: String| {
        let nearest = walk
            .nearest_where(place.at, area.bodies.spacing(), |at| {
                !warps_at(content, place.area, at)
            })
            .map(describe_point);
        ContentProblem::new(
            rule,
            found,
            format!("a place on walkable ground of {key}, outside every warp object"),
        )
        .near(nearest)
    };
    if !walk.walkable(place.at) {
        return Err(problem(
            "not walkable",
            format!("{key} {}", describe_point(place.at)),
        ));
    }
    for (_, warp) in warps(content, place.area) {
        if warp.shape.covers(place.at) {
            return Err(problem(
                "in a warp object",
                format!(
                    "{key} {}, {} inside object {}",
                    place.at.x,
                    place.at.y,
                    warp.called()
                ),
            ));
        }
    }
    Ok(())
}

pub(super) fn describe_point(at: Pos<Meters>) -> String {
    format!("{:.2}, {:.2}", at.x, at.y)
}

pub fn sixteenth(v: f64) -> f64 {
    (v * 16.0).round() / 16.0
}

use rayon::prelude::*;

use super::area_def::AreaDef;
use super::checks::module_pointer;
use super::laid_scene::ModuleKey;
use super::recheck::AreasRechecked;
use super::said::{warps, warps_at};
use super::scene::scene_file;
use super::standing::{Area, loaded, placed};
use super::{LaidModule, Place, character_select};
use crate::core::chunk::CHUNK_SIDE;
use crate::core::content::{Content, ContentProblem};
use crate::core::ground::TILE_SIDE;
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::{MeterSize, Meters};
use crate::core::work::OffFrame;
use crate::systems::movement::WalkLimits;
use crate::systems::spawner::Stocked;

/// Where a problem with an area's connectivity is reported.
#[derive(Clone, Debug, PartialEq)]
pub enum IslandSite {
    /// A node of an area's scene: the file and the JSON pointer.
    Scene(String, String),
    /// The game's initial spawn.
    Spawn,
}

/// Every resident, spawner, warp and the spawn standing on ground shut in, in the areas
/// `rechecks` asks for: ground from which no walk as long as the game lets one be leads out, nor to
/// a warp into its area or the spawn. An area nothing enters is left alone. Each is looked at only
/// as far round it as such a walk goes, so the check costs what the area places, however wide it
/// is.
pub fn check_islands(
    content: &Content,
    spawn: Place,
    off: &OffFrame,
) -> Vec<(IslandSite, ContentProblem)> {
    let reach = WalkLimits::of(content).distance_cap.0.max(TILE_SIDE.0);
    let rechecked = content.built::<AreasRechecked>();
    let mut problems = Vec::new();
    for id in content.ids::<AreaDef>() {
        let again = rechecked.of(id);
        let Some(area) = loaded(content, id).filter(|_| again.anything()) else {
            continue;
        };
        let walk = area.whole(off).walk();
        let modules = placed(content, id);
        let mut entrances: Vec<(Option<ModuleKey>, Rect<Meters>)> = warps(content, id)
            .into_iter()
            .map(|(key, warp)| (Some(key), warp.shape.bounds()))
            .collect();
        if spawn.area == id {
            entrances.push((None, Rect::new(spawn.at, Size::zero())));
        }
        if entrances.is_empty() {
            continue;
        }
        let several = entrances.len() > 1;
        let scene = scene_file(id.path(content));
        let mut asked: Vec<Asked> = Vec::new();
        for (index, placed) in modules.iter().enumerate() {
            let site =
                |field: &str| IslandSite::Scene(scene.clone(), module_pointer(placed, field));
            let (site, what, place, except) = match &placed.module {
                LaidModule::Resident(resident) => (
                    site("/at"),
                    resident.npc.path(content).to_owned(),
                    AskedPlace::At(resident.at),
                    None,
                ),
                LaidModule::Spawner(_) | LaidModule::Population(_) => {
                    let stocked = Stocked::of(&placed.module, || area.size.bounds());
                    match stocked
                        .and_then(|stocked| Some((stocked.spawner.within.bounds()?, stocked)))
                    {
                        Some((within, stocked)) => (
                            site(""),
                            stocked.spawner.named(content),
                            AskedPlace::Within(within),
                            None,
                        ),
                        None => continue,
                    }
                }
                LaidModule::Object(object)
                    if several && entrances.iter().any(|(warp, _)| *warp == Some(placed.key)) =>
                {
                    (
                        site(""),
                        object.display_name(index as u32),
                        AskedPlace::Within(object.shape.bounds()),
                        Some(Some(placed.key)),
                    )
                }
                _ => continue,
            };
            asked.push(Asked {
                site,
                what,
                place,
                except,
            });
        }
        if spawn.area == id && several {
            asked.push(Asked {
                site: IslandSite::Spawn,
                what: "the initial spawn".to_owned(),
                place: AskedPlace::At(spawn.at),
                except: Some(None),
            });
        }
        // A walk is held to its window, and the chunks it crosses read the ground beside them.
        let near = Meters(reach + CHUNK_SIDE.0 * 2.0 + area.strewn_reach().0 * 2.0);
        asked.retain(|asked| again.reaches(asked.place.bounds(), near));
        let window = |at: Pos<Meters>| Rect::new(at, Size::zero()).inflate(reach, reach);
        let shut_in: Vec<Option<ShutIn>> = asked
            .par_iter()
            .map(|asked| {
                let at = match asked.place {
                    AskedPlace::At(at) => walk.walkable(at).then_some(at),
                    AskedPlace::Within(within) => walk.ground_within(within),
                }?;
                // Whether a walk from `spot` leads out of the ground round it, or to an entrance
                // other than the one asking: all there is to go over when it doesn't.
                let led = |spot: Pos<Meters>| {
                    let reached = walk.reach(spot, window(spot));
                    let out = reached.leaves()
                        || entrances
                            .iter()
                            .filter(|(warp, _)| Some(*warp) != asked.except)
                            .any(|(_, bounds)| reached.touches(&walk, *bounds));
                    (out, reached)
                };
                let (out, reached) = led(at);
                if out {
                    return None;
                }
                let nearest = walk.nearest_where(at, area.bodies.spacing(), |spot| {
                    !reached.holds(&walk, spot) && led(spot).0
                });
                Some(ShutIn { at, nearest })
            })
            .collect();
        for (asked, shut_in) in asked.iter().zip(shut_in) {
            let Some(ShutIn { at, nearest }) = shut_in else {
                continue;
            };
            problems.push((
                asked.site.clone(),
                ContentProblem::new(
                    "unreachable",
                    format!("{} at {}", asked.what, describe_point(at)),
                    "ground a walk leads out of, or a warp into the area or the spawn reaches",
                )
                .near(nearest.map(describe_point))
                .at_spot(nearest)
                .flaw(),
            ));
        }
    }
    problems
}

/// Ground no walk leads out of nor to an entrance: where it was asked about, and the nearest
/// ground a walk does lead out of.
struct ShutIn {
    at: Pos<Meters>,
    nearest: Option<Pos<Meters>>,
}

/// A place a check asks whether a walk leads out of: what it is, and where.
struct Asked {
    site: IslandSite,
    what: String,
    place: AskedPlace,
    /// The entrance it is, which leads nowhere else from it.
    except: Option<Option<ModuleKey>>,
}

/// Where a place a check asks about lies: at a point, or at the first ground within bounds.
enum AskedPlace {
    At(Pos<Meters>),
    Within(Rect<Meters>),
}

impl AskedPlace {
    fn bounds(&self) -> Rect<Meters> {
        match *self {
            AskedPlace::At(at) => Rect::new(at, Size::zero()),
            AskedPlace::Within(within) => within,
        }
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

/// How far from a point lies all that decides whether it walks in `area`.
pub(crate) fn walk_reach(area: &Area) -> Meters {
    // A walk chunk reads the ground of the chunks beside it for the stands that reach into it.
    Meters(CHUNK_SIDE.0 * 2.0 + area.strewn_reach().0 * 2.0 + area.bodies.spacing().0)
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

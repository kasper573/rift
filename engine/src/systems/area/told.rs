//! What an area is once it stands, told piece by piece.

use std::collections::BTreeMap;
use std::fmt::Debug;

use super::cleared::ClearedGround;
use super::enlivened::Enlivens;
use super::grounds::LiquidsAfoot;
use super::group::{Flattened, PlacedModule};
use super::laid_things::{BlockedGround, StoodDeck, StoodFloor, StoodWork};
use super::scenery::expand::SceneryChunk;
use super::snap::RestedOn;
use super::soundscape::SoundingProp;
use super::stood_things::{ActingProp, PropSource, StoodLight, StoodObject, TakenGround};
use super::storey::{AreaBuilding, AreaClimb, SightWall};
use super::walk::LongestWalk;
use super::{Area, AreaDef, AreaModules, Areas, UnderLaid, standing};
use crate::core::content::{BuiltOfRows, Content};
use crate::core::ground::{HousedIn, UpperFloor};
use crate::core::math::{Pos, Rect};
use crate::core::parts::ScenePart;
use crate::core::units::{MeterSize, Meters, Storey};
use crate::core::work::wait_for;
use crate::systems::build::{BuiltPiece, LaidFault};

/// How many stretches of an area are read along each of its sides.
const READ_ALONG: u32 = 12;

impl BuiltOfRows for Areas {
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let mut pieces = BTreeMap::new();
        for id in content.table::<AreaDef>().ids() {
            let path = id.path(content);
            let stood = standing(content, id).and_then(|standing| standing.stood.as_ref());
            let Some(stands) = stood else {
                pieces.insert(path.to_owned(), "stands nowhere".to_owned());
                continue;
            };
            for (index, placed) in stands.placed().iter().enumerate() {
                pieces.insert(format!("{path}: module {index}"), told_module(placed));
            }
            let told = match &stands.area {
                Some(area) => told(area),
                None => vec![("stands", "it can't be built".to_owned())],
            };
            let told = told.into_iter();
            pieces.extend(told.map(|(what, piece)| (format!("{path}: {what}"), piece)));
        }
        pieces
    }
}

impl Area {
    /// The part of a building something is in, the building told by its place among the placed.
    pub fn told_housed(&self, housed: Option<HousedIn>) -> Option<(Option<u32>, Storey)> {
        let HousedIn { building, storey } = housed?;
        Some((self.place_of(building.into()), storey))
    }
}

fn told_module(placed: &PlacedModule) -> String {
    let PlacedModule {
        // Told by where it is laid: a key is only for as long as its scene is held.
        key: _,
        origin,
        laid,
    } = placed;
    let Flattened {
        module,
        chain,
        dressing,
        light,
        stands,
        foot,
        said_at,
        // The module and its light as they are written, once something asks.
        written: _,
    } = &**laid;
    let module = written(module);
    let said_at = said_at.as_ref().map(|at| at.in_scene(origin));
    format!("{module} {origin} {chain:?} {dressing:?} {light:?} {stands:?} {foot:?} {said_at:?}")
}

fn told(area: &Area) -> Vec<(&'static str, String)> {
    let Area {
        size,
        max_slope,
        bodies,
        terrains,
        liquids,
        heights,
        under,
        paint,
        made_terrains,
        liquid,
        liquid_map,
        rain,
        warmth,
        light,
        weather,
        air,
        regions,
        underfoot,
        wading,
        liquids_act,
        // Told one by one.
        placed: _,
        by_origin: _,
        // What a read at hand has yet to be given.
        grown_missed: _,
        walks_missed: _,
        parts,
    } = area;
    let bounds: Rect<Meters> = size.bounds();
    let spots: Vec<Pos<Meters>> = (0..READ_ALONG)
        .flat_map(|column| (0..READ_ALONG).map(move |row| (column, row)))
        .map(|(column, row)| {
            let along = |of: u32| (f64::from(of) + 0.5) / f64::from(READ_ALONG);
            Pos::new(
                bounds.min_x() + bounds.width() * along(column),
                bounds.min_y() + bounds.height() * along(row),
            )
        })
        .collect();
    let finest = Meters(0.0);
    let ground: Vec<_> = wait_for(|off| {
        spots
            .iter()
            .map(|&at| {
                let under = under.as_ref().map(|under| {
                    let UnderLaid { files, floored } = under;
                    (
                        files.whole(off).height_at(at),
                        floored.whole(off).height_at(at),
                    )
                });
                let lies = (
                    heights.whole(off).height_at(at),
                    under,
                    paint.whole(off).at(at),
                    liquid.whole(off).surface_over(heights.whole(off), at),
                    liquid_map.whole(off).at(at),
                );
                (
                    lies,
                    rain.whole(off).share_at(at, finest),
                    warmth.whole(off).warmth_at(at, finest),
                    area.whole(off).walk().walkable(at),
                )
            })
            .collect()
    });
    let grown: Vec<_> = SceneryChunk::all(bounds)
        .map(|chunk| wait_for(|off| area.grown_in(chunk, off)))
        .collect();
    let grown: Vec<_> = grown.iter().map(|grown| &grown.props).collect();
    let sources: Vec<_> = (parts.every::<PropSource>().iter())
        .map(|(by, source)| {
            let node = area.origin_of(by.node);
            (
                area.place_of(by.node),
                by.nth,
                node,
                source.told(area),
                area.openings_in(*by),
            )
        })
        .collect();
    let strewn: Vec<_> = (area.strewn_within(bounds))
        .map(|(by, placed)| (area.place_of(by), placed))
        .collect();
    let footprints: Vec<_> = (parts.every::<TakenGround>().iter())
        .map(|(_, taken)| &taken.0)
        .collect();
    let objects: Vec<_> = (parts.every::<StoodObject>().iter())
        .map(|(_, object)| &object.placed)
        .collect();
    let safe: Vec<_> = area.safe_grounds(bounds).collect();
    let fogs: Vec<_> = area.fogs().map(|fog| &fog.bank).collect();
    let sounds: Vec<_> = area.soundscapes().collect();
    let enlivened: Vec<_> = (parts.every::<Enlivens>().iter())
        .map(|(by, brought)| (area.place_of(by.node), *brought))
        .collect();
    let sounding: Vec<_> = (parts.every::<SoundingProp>().iter())
        .map(|(_, sounding)| &sounding.placed)
        .collect();
    let lights: Vec<_> = (parts.every::<StoodLight>().iter())
        .map(|(by, light)| (area.place_of(by.node), &light.light))
        .collect();
    let acting: Vec<_> = (parts.every::<ActingProp>().iter())
        .map(|(by, acting)| (area.place_of(by.node), &acting.0))
        .collect();
    let afoot = &parts.setting::<LiquidsAfoot>().0;
    let built: Vec<_> = (area.pieces())
        .map(|piece| {
            let BuiltPiece {
                shape,
                at,
                yaw,
                foot,
                housed,
            } = piece;
            (shape, at, yaw, foot, area.told_housed(*housed))
        })
        .collect();
    let floors: Vec<_> = (parts.every::<StoodFloor>().iter())
        .map(|(by, stood)| {
            let StoodFloor {
                floor,
                footstep,
                rails,
            } = stood;
            let UpperFloor {
                storey,
                outline,
                height,
                wells,
                under,
            } = floor;
            let under = under.map(|under| area.place_of(under.into()));
            let floor = (storey, outline, height, wells, under);
            (area.place_of(by.node), floor, footstep, rails)
        })
        .collect();
    let buildings: Vec<_> = (parts.every::<AreaBuilding>().iter())
        .map(|(_, stood)| {
            let AreaBuilding {
                key,
                building,
                at,
                yaw,
                low,
                high,
                bounds,
                storeys,
            } = stood;
            let place = area.place_of((*key).into());
            (place, building, (at, yaw), (low, high, bounds), storeys)
        })
        .collect();
    let steps = (underfoot, wading);
    // The area holds them by their ids, which each load hands out as it reads.
    let mut props: Vec<_> = area
        .prop_kinds()
        .iter()
        .map(|kind| format!("{kind:?}"))
        .collect();
    props.sort();
    vec![
        ("size", format!("{size:?}")),
        ("ground", format!("{ground:?}")),
        ("grown", format!("{grown:?}")),
        ("slope", format!("{max_slope:?}")),
        ("bodies", format!("{bodies:?}")),
        (
            "walk cap",
            format!("{:?}", parts.setting::<LongestWalk>().0),
        ),
        ("terrains", format!("{terrains:?}")),
        ("made terrains", format!("{made_terrains:?}")),
        ("liquids", format!("{liquids:?} {afoot:?} {liquids_act}")),
        ("steps", format!("{steps:?}")),
        ("light", written(light)),
        ("weather", written(weather)),
        ("air", format!("{air:?}")),
        ("safe", format!("{safe:?}")),
        ("regions", format!("{regions:?}")),
        ("fogs", format!("{fogs:?}")),
        ("sounds", format!("{sounds:?}")),
        ("stood", format!("{objects:?}")),
        ("cleared", each::<ClearedGround>(area)),
        ("left out", area.strew_clearing().told()),
        ("rested on", each::<RestedOn>(area)),
        ("props", format!("{props:?}")),
        ("prop sources", format!("{sources:?}")),
        ("strewn", format!("{strewn:?}")),
        ("built", format!("{built:?}")),
        ("lights", format!("{lights:?}")),
        ("sounding", format!("{sounding:?}")),
        ("acting", format!("{acting:?}")),
        ("decks", each::<StoodDeck>(area)),
        ("floors", format!("{floors:?}")),
        ("climbs", each::<AreaClimb>(area)),
        ("buildings", format!("{buildings:?}")),
        ("walls", each::<SightWall>(area)),
        ("blocks", each::<BlockedGround>(area)),
        ("works", each::<StoodWork>(area)),
        ("faults", each::<LaidFault>(area)),
        (
            "footprints",
            format!("{footprints:?} {:?}", area.strewn_reach()),
        ),
        ("enlivened", format!("{enlivened:?}")),
    ]
}

/// Every part of a kind, each with the place of its module among the placed.
fn each<P: ScenePart<AreaModules> + Debug>(area: &Area) -> String {
    let parts = area.parts.every::<P>().into_iter();
    let parts = parts.map(|(key, part)| (area.place_of(key.node), part));
    format!("{:?}", parts.collect::<Vec<_>>())
}

fn written(value: &(impl serde::Serialize + ?Sized)) -> String {
    serde_json::to_string(value).unwrap_or_else(|error| error.to_string())
}

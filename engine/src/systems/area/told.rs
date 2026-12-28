//! What an area is once it stands, told piece by piece.

use std::collections::BTreeMap;

use super::group::Flattened;
use super::scenery::expand::SceneryChunk;
use super::stood_things::{StoodObject, TakenGround};
use super::{Area, AreaDef, Areas, UnderLaid, standing};
use crate::core::content::{BuiltOfRows, Content, pieces_of};
use crate::core::math::{Pos, Rect};
use crate::core::units::{MeterSize, Meters};
use crate::core::work::wait_for;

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
            for (index, placed) in stands.placed.iter().enumerate() {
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

fn told_module(placed: &Flattened) -> String {
    let Flattened {
        module,
        origin,
        chain,
        dressing,
        light,
        stands,
        foot,
        said_at,
        // The module and its light as they are written, once something asks.
        written: _,
    } = placed;
    let module = written(module);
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
        safe,
        regions,
        fogs,
        soundscapes,
        // Told by what they grow.
        stands: _,
        // What was grown lately, of what is told as grown.
        grown_lately: _,
        strew_clearing,
        snap_surfaces,
        prop_kinds,
        prop_sources,
        prop_brought_by,
        prop_housing,
        // `prop_sources` and what clears them, found by where they stand.
        sources_by_chunk: _,
        built,
        // Counted by a thorough load alone, for the one after it.
        counted: _,
        prop_origins,
        lights,
        lit_by,
        light_origins,
        automatic,
        sounding,
        door_leaves,
        acting,
        acting_origins,
        underfoot,
        wading,
        afoot,
        stood_on,
        deck_steps,
        storeys,
        // Worked out of `stood_on` once something asks.
        deck_rails: _,
        laid_blocks,
        laid_faults,
        liquids_act,
        carvings,
        // Where each of `laid_blocks` and `spawners` is found.
        laid_block_index: _,
        spawner_index: _,
        strewn_reach,
        // Told by where they let a body walk.
        fields: _,
        walk_cap,
        modules_by_chunk,
        spawners,
        populations,
        warps,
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
    let walk = area.walk();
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
                    walk.walkable(at),
                )
            })
            .collect()
    });
    let grown: Vec<_> = SceneryChunk::all(bounds)
        .map(|chunk| area.grown_in(chunk).to_vec())
        .collect();
    let footprints: Vec<_> = (parts.every::<TakenGround>().iter())
        .map(|(_, taken)| &taken.0)
        .collect();
    let objects: Vec<_> = (parts.every::<StoodObject>().iter())
        .map(|(_, object)| &object.placed)
        .collect();
    let modules: BTreeMap<_, _> = modules_by_chunk.iter().collect();
    let steps = (underfoot, wading, deck_steps);
    // The area holds them by their ids, which each load hands out as it reads.
    let mut props: Vec<_> = prop_kinds.iter().map(|kind| format!("{kind:?}")).collect();
    props.sort();
    vec![
        ("size", format!("{size:?}")),
        ("ground", format!("{ground:?}")),
        ("grown", format!("{grown:?}")),
        ("slope", format!("{max_slope:?}")),
        ("bodies", format!("{bodies:?}")),
        ("walk cap", format!("{walk_cap:?}")),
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
        ("sounds", format!("{soundscapes:?}")),
        ("stood", format!("{objects:?}")),
        ("clearing", strew_clearing.told()),
        ("rested on", snap_surfaces.told()),
        ("props", format!("{props:?}")),
        ("prop sources", written(&**prop_sources)),
        (
            "brought by",
            format!("{prop_brought_by:?} {prop_origins:?}"),
        ),
        ("housing", format!("{prop_housing:?}")),
        ("built", format!("{built:?}")),
        ("lights", format!("{lights:?} {lit_by:?} {light_origins:?}")),
        ("automatic", format!("{automatic:?}")),
        ("sounding", format!("{sounding:?}")),
        ("doors", format!("{:?}", pieces_of(door_leaves.iter()))),
        ("acting", format!("{acting:?} {acting_origins:?}")),
        ("stood on", format!("{stood_on:?}")),
        ("storeys", format!("{storeys:?}")),
        ("blocks", format!("{laid_blocks:?}")),
        ("faults", format!("{laid_faults:?}")),
        ("carvings", format!("{carvings:?}")),
        ("footprints", format!("{footprints:?} {strewn_reach:?}")),
        ("modules", format!("{modules:?}")),
        ("spawners", format!("{spawners:?}")),
        ("populations", format!("{populations:?}")),
        ("warps", format!("{warps:?}")),
    ]
}

fn written(value: &(impl serde::Serialize + ?Sized)) -> String {
    serde_json::to_string(value).unwrap_or_else(|error| error.to_string())
}

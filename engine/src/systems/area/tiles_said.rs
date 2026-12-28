//! What an area is held to of its ground by itself, apart from all that lies on it: told tile by
//! tile, so judging it after an edit reads no more than the tiles the edit changed.

use std::collections::BTreeSet;

use imbl::{OrdMap, OrdSet};
use rayon::prelude::*;

use super::broken::JudgedArea;
use super::laid_scene::AreaModules;
use super::numbered::Numbered;
use super::shaped::tile_alike;
use super::{HEIGHT, LIQUID};
use crate::core::content::{ContentProblem, FileHashes, PartSpec, fields_file};
use crate::core::ground::{GroundGrid, GroundValue, PaintMap, PaintNames, TileKey};
use crate::core::math::Rect;
use crate::core::parts::{Laying, SceneField, SceneSetting, Untold};
use crate::core::units::Meters;

#[derive(PartialEq)]
pub(super) struct TilesSaid {
    area: Untold<JudgedArea>,
    painted: OrdMap<TileKey, PaintNames>,
    mapped: OrdMap<TileKey, PaintNames>,
    /// The tiles beside each other that say two things along the edge they share.
    heights_apart: Seams,
    liquid_apart: Seams,
}

type Seams = OrdSet<(TileKey, TileKey)>;

impl SceneField<AreaModules> for TilesSaid {
    fn after(before: Option<&TilesSaid>, laying: &Laying<AreaModules>) -> TilesSaid {
        let area = laying.given().judged().clone();
        let hashes = (before.map(|before| &*before.area.0.hashes), &*area.hashes);
        let def = &area.def;
        let names = |was: Option<(&PaintMap, &OrdMap<TileKey, PaintNames>)>, now: &PaintMap| {
            let changed = changed(was.map(|(was, _)| was), now, hashes);
            let mut names = was.map_or_else(OrdMap::new, |(_, names)| names.clone());
            for tile in &changed {
                names.remove(tile);
            }
            let read = changed
                .into_par_iter()
                .map(|tile| (tile, now.names_said_by(tile)));
            let read: Vec<_> = read.filter(|(_, names)| !names.is_empty()).collect();
            names.extend(read);
            names
        };
        let was = before.map(|before| (&*before.area.0.def, before));
        TilesSaid {
            painted: names(was.map(|(def, was)| (&def.paint, &was.painted)), &def.paint),
            mapped: names(
                was.map(|(def, was)| (&def.liquid_map, &was.mapped)),
                &def.liquid_map,
            ),
            heights_apart: seams(
                was.map(|(def, was)| (&def.heights, &was.heights_apart)),
                &def.heights,
                hashes,
            ),
            liquid_apart: seams(
                was.map(|(def, was)| (&def.liquid, &was.liquid_apart)),
                &def.liquid,
                hashes,
            ),
            area: Untold(area),
        }
    }

    fn apart(&self, was: &TilesSaid) -> Vec<Rect<Meters>> {
        let names = |now: &OrdMap<TileKey, PaintNames>, was: &OrdMap<TileKey, PaintNames>| {
            let tiles: BTreeSet<TileKey> = now.keys().chain(was.keys()).copied().collect();
            let apart = tiles
                .into_iter()
                .filter(|tile| now.get(tile) != was.get(tile));
            apart.collect::<Vec<_>>()
        };
        let seams = |now: &Seams, was: &Seams| {
            let apart = now.clone().symmetric_difference(was.clone());
            apart.into_iter().map(|(tile, _)| tile).collect::<Vec<_>>()
        };
        let tiles = [
            names(&self.painted, &was.painted),
            names(&self.mapped, &was.mapped),
            seams(&self.heights_apart, &was.heights_apart),
            seams(&self.liquid_apart, &was.liquid_apart),
        ];
        let size = self.area.0.def.size;
        let tiles = tiles.into_iter().flatten();
        tiles.map(|tile| tile.rect(size)).collect()
    }
}

/// The tiles `now` says otherwise than `was`: with nothing before, all it says anything of.
fn changed<T: GroundValue>(
    was: Option<&GroundGrid<T>>,
    now: &GroundGrid<T>,
    (before, after): (Option<&FileHashes>, &FileHashes),
) -> BTreeSet<TileKey> {
    let mut said = now.sources();
    if let (Some(was), Some(before)) = (was, before) {
        said.extend(was.sources());
        said.retain(|&tile| !tile_alike(was, now, tile, (&before.0, &after.0)));
    }
    said
}

fn seams<T: GroundValue>(
    was: Option<(&GroundGrid<T>, &Seams)>,
    now: &GroundGrid<T>,
    hashes: (Option<&FileHashes>, &FileHashes),
) -> Seams {
    let changed = changed(was.map(|(was, _)| was), now, hashes);
    let seams = was.map_or_else(OrdSet::new, |(_, seams)| seams.clone());
    if changed.is_empty() {
        return seams;
    }
    let stand = seams.into_iter().filter(|(tile, other)| {
        let touched = changed.contains(tile) || changed.contains(other);
        !touched
    });
    let apart = now.seams_apart(|tile| changed.contains(&tile));
    stand.chain(apart).collect()
}

/// What of an area's ground breaks a rule: the file and the pointer it is told at, and what it is.
#[derive(PartialEq)]
pub(super) struct GroundBreaks(pub Vec<(String, &'static str, ContentProblem)>);

impl SceneSetting<AreaModules> for GroundBreaks {
    fn of(laying: &Laying<AreaModules>) -> GroundBreaks {
        let said = laying.field::<TilesSaid>();
        let Untold(area) = &said.area;
        let (path, def) = (area.id.path(laying.content()), &area.def);
        let mut broken = Vec::new();
        let fields = || fields_file(path);
        for number in missing(&said.painted, &def.terrains) {
            broken.push((
                fields(),
                "/terrains",
                ContentProblem::new(
                    "paint names a missing terrain",
                    format!("terrain {number}"),
                    format!(
                        "The paint names terrain {number}, and this area has none of that number."
                    ),
                ),
            ));
        }
        // A dry area names no liquid but by a map that says more than its first number, which is
        // what a map says where nothing was said.
        let wet = !def.liquid.is_dry();
        let unnamed = wet && !names_all(&said.mapped).contains(0) && def.liquids.get(0).is_none();
        let mapped = missing(&said.mapped, &def.liquids).filter(|&number| wet || number > 0);
        for number in unnamed.then_some(0).into_iter().chain(mapped) {
            broken.push((
                fields(),
                "/liquids",
                ContentProblem::new(
                    "the liquid map names a missing liquid",
                    format!("liquid {number}"),
                    format!(
                        "The liquid map names liquid {number}, and this area has none of that \
                         number."
                    ),
                ),
            ));
        }
        let grounds: [(&str, PartSpec, &Seams); 2] = [
            ("heights", HEIGHT, &said.heights_apart),
            ("liquid", LIQUID, &said.liquid_apart),
        ];
        for (what, spec, apart) in grounds {
            for (tile, other) in apart {
                broken.push((
                    format!("{path}/{}", spec.named(&tile.name(), "png")),
                    "",
                    ContentProblem::new(
                        "tiles apart",
                        format!("{what} {} and {}", tile.name(), other.name()),
                        format!(
                            "Two tiles of ground don't meet: {what} {} and {}.",
                            tile.name(),
                            other.name()
                        ),
                    ),
                ));
            }
        }
        GroundBreaks(broken)
    }
}

fn names_all(by_tile: &OrdMap<TileKey, PaintNames>) -> PaintNames {
    let names = by_tile.values().copied();
    names.fold(PaintNames::default(), PaintNames::with)
}

/// The numbers the tiles name that `listed` has nothing at.
fn missing<Id: Copy + PartialEq>(
    by_tile: &OrdMap<TileKey, PaintNames>,
    listed: &Numbered<Id>,
) -> impl Iterator<Item = u8> {
    let names = names_all(by_tile);
    (0..=u8::MAX).filter(move |&number| names.contains(number) && listed.get(number).is_none())
}

//! What an area is held to of its ground by itself, apart from all that lies on it: told tile by
//! tile, so judging it after an edit reads no more than the tiles the edit changed.

use std::collections::BTreeSet;

use rayon::prelude::*;

use super::grounds::Lying;
use super::laid_scene::AreaModules;
use super::numbered::Numbered;
use super::scene::scene_file;
use super::{HEIGHT, LIQUID};
use crate::core::content::{ContentProblem, PartSpec, fields_file};
use crate::core::ground::{
    GroundHeight, GroundValue, LiquidLevel, MAX_TERRAINS, PaintNames, TileKey,
};
use crate::core::math::Rect;
use crate::core::parts::{ByPlace, Laying, Lies, SceneField, SceneSetting};
use crate::core::units::Meters;
use crate::read_by_place;
use crate::systems::liquid::MAX_LIQUIDS;

read_by_place! {
    pub(super) struct TilesSaid {
        paint: Lying<u8>,
        liquid_map: Lying<u8>,
        heights: Lying<GroundHeight>,
        liquid: Lying<LiquidLevel>,
        painted: Names,
        mapped: Names,
        /// The tiles beside each other that say two things along the edge they share.
        heights_apart: Seams,
        liquid_apart: Seams,
    }
}

type Names = ByPlace<TileKey, PaintNames>;
type Seams = ByPlace<(TileKey, TileKey), ()>;

impl Lies for TileKey {
    fn lies(&self) -> Rect<Meters> {
        self.whole_rect()
    }
}

impl Lies for (TileKey, TileKey) {
    fn lies(&self) -> Rect<Meters> {
        self.0.whole_rect().union(&self.1.whole_rect())
    }
}

impl SceneField<AreaModules> for TilesSaid {
    fn after(before: Option<&TilesSaid>, laying: &Laying<AreaModules, Self>) -> TilesSaid {
        let given = laying.given();
        let def = &given.judged().def;
        let paint = Lying::of(&def.paint, given);
        let liquid_map = Lying::of(&def.liquid_map, given);
        let heights = Lying::of(&def.heights, given);
        let liquid = Lying::of(&def.liquid, given);
        TilesSaid {
            painted: names(before.map(|was| (&was.paint, &was.painted)), &paint),
            mapped: names(
                before.map(|was| (&was.liquid_map, &was.mapped)),
                &liquid_map,
            ),
            heights_apart: seams(
                before.map(|was| (&was.heights, &was.heights_apart)),
                &heights,
            ),
            liquid_apart: seams(before.map(|was| (&was.liquid, &was.liquid_apart)), &liquid),
            paint,
            liquid_map,
            heights,
            liquid,
        }
    }
}

/// The tiles `now` says otherwise than `was`: with nothing before, all it says anything of.
fn changed<T: GroundValue>(was: Option<&Lying<T>>, now: &Lying<T>) -> BTreeSet<TileKey> {
    let mut said = now.sources();
    if let Some(was) = was {
        said.extend(was.sources());
        said.retain(|&tile| !now.says_alike(was, tile));
    }
    said
}

fn names(was: Option<(&Lying<u8>, &Names)>, now: &Lying<u8>) -> Names {
    let changed = changed(was.map(|(was, _)| was), now);
    let mut names = was.map_or_else(Names::default, |(_, names)| names.clone());
    let read = (changed.into_par_iter()).map(|tile| (tile, now.names_said_by(tile)));
    for (tile, said) in read.collect::<Vec<_>>() {
        if said.is_empty() {
            names.take(&tile);
        } else {
            names.put(tile, said);
        }
    }
    names
}

fn seams<T: GroundValue>(was: Option<(&Lying<T>, &Seams)>, now: &Lying<T>) -> Seams {
    let changed = changed(was.map(|(was, _)| was), now);
    let seams = was.map_or_else(Seams::default, |(_, seams)| seams.clone());
    if changed.is_empty() {
        return seams;
    }
    let stand = seams.every().map(|(seam, ())| *seam);
    let stand = stand.filter(|(tile, other)| {
        let touched = changed.contains(tile) || changed.contains(other);
        !touched
    });
    let apart = now.seams_apart(|tile| changed.contains(&tile));
    stand.chain(apart).map(|seam| (seam, ())).collect()
}

/// What of an area's ground breaks a rule: the file and the pointer it is told at, and what it is.
#[derive(PartialEq)]
pub(super) struct GroundBreaks(pub Vec<(String, &'static str, ContentProblem)>);

impl SceneSetting<AreaModules> for GroundBreaks {
    fn of(laying: &Laying<AreaModules, Self>) -> GroundBreaks {
        let said = laying.field::<TilesSaid>();
        let area = laying.given().judged();
        let (path, def) = (area.id.path(laying.content()), &area.def);
        let mut broken = Vec::new();
        let ground = &laying.given().ground;
        let (terrains, liquids) = (ground.terrains.len(), ground.liquids.len());
        let too_many = [
            (
                terrains > MAX_TERRAINS,
                ContentProblem::new(
                    "too many terrains",
                    format!("{terrains} terrains lie on the area"),
                    format!("at most {MAX_TERRAINS}, those its floors and ways lay among them"),
                ),
            ),
            (
                liquids > MAX_LIQUIDS,
                ContentProblem::new(
                    "too many liquids",
                    format!("{liquids} liquids lie on the area"),
                    format!("at most {MAX_LIQUIDS}, those they freeze into among them"),
                ),
            ),
        ];
        let too_many = too_many.into_iter().filter(|(over, _)| *over);
        broken.extend(too_many.map(|(_, problem)| (scene_file(path), "", problem)));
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
            for ((tile, other), ()) in apart.every() {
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

fn names_all(by_tile: &Names) -> PaintNames {
    let names = by_tile.every().map(|(_, names)| *names);
    names.fold(PaintNames::default(), PaintNames::with)
}

/// The numbers the tiles name that `listed` has nothing at.
fn missing<Id: Copy + PartialEq>(
    by_tile: &Names,
    listed: &Numbered<Id>,
) -> impl Iterator<Item = u8> {
    let names = names_all(by_tile);
    (0..=u8::MAX).filter(move |&number| names.contains(number) && listed.get(number).is_none())
}

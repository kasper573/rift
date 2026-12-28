//! Which of the looks its draw reads each terrain of the ground is drawn in. A terrain keeps its
//! look's row for as long as any of the ground is drawn in it, whatever number the paint names it
//! by meanwhile: so ground on its way to being drawn otherwise goes on looking as it did.

use std::sync::Arc;

use super::terrain_layers;
use crate::core::content::Content;
use crate::core::render::world::terrain::GroundLayer;
use crate::systems::area::terrain::TerrainId;

/// The looks the ground is drawn in, by row, and the row of each terrain the paint names.
#[derive(Clone, Default)]
pub(super) struct GroundLooks {
    rows: Vec<LookRow>,
    of: Arc<[u8]>,
    /// The terrains whose looks were asked for ahead of any ground painted with them.
    readied: Vec<Named>,
}

/// A look the draw reads, and the terrain that is drawn in it: none once nothing is.
#[derive(Clone)]
struct LookRow {
    terrain: Option<Named>,
    layer: GroundLayer,
}

/// A terrain among those a paint names: its file, and which of the numbers that name the file,
/// since what grows on each of them grows by its own number.
#[derive(Clone, PartialEq, Eq)]
struct Named {
    path: String,
    nth: usize,
}

impl GroundLooks {
    /// The looks of `terrains`, read from `content`, by the numbers the paint names them by, each
    /// in the row it had here, beside those of the terrains the ground may still be drawn in.
    pub(super) fn following(&self, content: &Content, terrains: &[TerrainId]) -> GroundLooks {
        let mut rows = self.rows.clone();
        let named = named(content, terrains);
        let layers = terrain_layers(content, terrains);
        let of = (named.iter().zip(layers))
            .map(|(terrain, layer)| lay_row(&mut rows, &named, (terrain, layer)))
            .collect();
        GroundLooks {
            rows,
            of,
            readied: self.readied.clone(),
        }
    }

    /// These looks with one for each of `terrains`, read from `content`, that has none yet, in
    /// place of those readied before: whether any came.
    pub(super) fn ready(&mut self, content: &Content, terrains: &[TerrainId]) -> bool {
        self.readied = named(content, terrains);
        let mut came = false;
        let layers = terrain_layers(content, terrains);
        for (terrain, layer) in self.readied.iter().zip(layers) {
            if (self.rows.iter()).all(|row| row.terrain.as_ref() != Some(terrain)) {
                let painted = (self.of.iter())
                    .filter_map(|row| self.rows.get(usize::from(*row))?.terrain.clone())
                    .collect::<Vec<_>>();
                lay_row(&mut self.rows, &painted, (terrain, layer));
                came = true;
            }
        }
        came
    }

    /// Lets go of the looks of the terrains the paint no longer names, but for those readied.
    pub(super) fn drop_past(&mut self) {
        for (row, look) in (0..).zip(&mut self.rows) {
            let readied = (look.terrain.as_ref()).is_some_and(|of| self.readied.contains(of));
            if !self.of.contains(&row) && !readied {
                look.terrain = None;
            }
        }
    }

    /// Whether the look at `row` is of the terrain whose look `was` has there.
    pub(super) fn keeps(&self, was: &GroundLooks, row: usize) -> bool {
        let of = |looks: &GroundLooks| looks.rows.get(row).and_then(|row| row.terrain.clone());
        of(self).is_some_and(|terrain| of(was) == Some(terrain))
    }

    /// The look at each row, as the ground's draw reads them.
    pub(super) fn layers(&self) -> Vec<GroundLayer> {
        self.rows.iter().map(|row| row.layer.clone()).collect()
    }

    /// The row of the look of each terrain, by its number in the paint.
    pub(super) fn rows(&self) -> &Arc<[u8]> {
        &self.of
    }

    /// The place among `area`'s terrains of each terrain the paint names, by its number in the
    /// paint, none of them (`u8::MAX`) where the area has none of it: nothing where every terrain
    /// of the area goes by its place already.
    pub(super) fn places_among(&self, content: &Content, area: &[TerrainId]) -> Option<Arc<[u8]>> {
        let rows = self.rows_of(content, area);
        let place = |row: &u8| {
            let at = rows.iter().position(|held| *held == Some(*row));
            at.map_or(u8::MAX, |at| at as u8)
        };
        let places: Arc<[u8]> = self.of.iter().map(place).collect();
        let in_place = (0..)
            .zip(places.iter())
            .take(area.len())
            .all(|(at, place)| at == *place);
        (!in_place || places.len() < area.len()).then_some(places)
    }

    /// The row of the look of each of `terrains`: none for one the ground is not drawn in.
    pub(super) fn rows_of(&self, content: &Content, terrains: &[TerrainId]) -> Vec<Option<u8>> {
        let row_of = |terrain: &Named| {
            let held = |row: &LookRow| row.terrain.as_ref() == Some(terrain);
            self.rows.iter().position(held).map(|row| row as u8)
        };
        named(content, terrains).iter().map(row_of).collect()
    }
}

/// Lays `layer` as the look of `terrain` in the row that has it, or in a free one: with every row
/// taken, that of a terrain not among `named` gives way. The row.
fn lay_row(
    rows: &mut Vec<LookRow>,
    named: &[Named],
    (terrain, layer): (&Named, GroundLayer),
) -> u8 {
    let held = |row: &LookRow| row.terrain.as_ref() == Some(terrain);
    let free = |row: &LookRow| row.terrain.is_none();
    let past =
        |row: &LookRow| (row.terrain.as_ref()).is_none_or(|terrain| !named.contains(terrain));
    let row = (rows.iter().position(held))
        .or_else(|| rows.iter().position(free))
        .or_else(|| (rows.len() <= usize::from(u8::MAX)).then_some(rows.len()))
        .or_else(|| rows.iter().position(past))
        .unwrap_or_default();
    let look = LookRow {
        terrain: Some(terrain.clone()),
        layer,
    };
    match rows.get_mut(row) {
        Some(held) => *held = look,
        None => rows.push(look),
    }
    row as u8
}

fn named(content: &Content, terrains: &[TerrainId]) -> Vec<Named> {
    let nth = |at: usize| {
        let before = terrains[..at].iter();
        before.filter(|id| **id == terrains[at]).count()
    };
    (terrains.iter().enumerate())
        .map(|(at, terrain)| Named {
            path: terrain.path(content).to_owned(),
            nth: nth(at),
        })
        .collect()
}

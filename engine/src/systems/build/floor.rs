//! A floor laid on an area: all inside its outline lies at one height. A floor that is the
//! ground levels it and lays its terrain there; a slab stands over whatever lies under it. Its
//! edge is held wherever the ground beside it lies lower.

use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::laid::{LaidBuilder, LaidLine, LaidOn, LaidWork, SUNK, WallStation, stand_along};
use super::{FloorDef, FloorId, FloorLook, HIGHEST_STOREY, StandsAlong};
use crate::core::audio::playback::SfxId;
use crate::core::content::{Content, RowCheck, SchemaMark, serial};
use crate::core::ground::{Deck, Groundwork, HeightReads, LaysGroundwork, TileKey, UpperFloor};
use crate::core::math::{Offset, Pos, Rect};
use crate::core::units::{Meters, Storey};
use crate::systems::area::automatic::{AutomaticPiece, LaidAutomatic, LeftOut, hidden};
use crate::systems::area::sixteenth;
use crate::systems::area::terrain::TerrainId;

/// How many corners the outline of a floor has at the most.
pub const MAX_FLOOR_CORNERS: usize = 256;

/// A floor of a kind laid on an area: all inside `outline` lies `height` high.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Floor {
    /// What it is called in the scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("called by its kind"))]
    pub name: Option<String>,
    /// The kind of floor it is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub floor: FloorId,
    /// The corners round it.
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from"
    )]
    pub outline: Vec<Pos<Meters>>,
    /// How high its top lies. In a saved group it counts from the ground under the group's foot.
    pub height: Meters,
    /// The storey it is walked on: the ground's, or one over it, as a balcony, a wall-walk and
    /// the top of a tower are.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "Storey::is_ground")]
    pub storey: Storey,
    /// The pieces it works out by itself that were deleted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub left_out: Vec<LeftOut>,
}

impl Floor {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.count(
            format!("{pointer}/outline"),
            self.outline.len(),
            3,
            MAX_FLOOR_CORNERS,
            "corners",
        );
        cx.range(
            format!("{pointer}/storey"),
            self.storey.0,
            0,
            HIGHEST_STOREY.0,
            "storeys over the ground",
        );
    }

    /// What is wrong with the floor by the kind it names: the ground laid over the ground.
    pub fn check_made(&self, content: &Content, pointer: &str, cx: &mut RowCheck) {
        if !self.storey.is_ground() && !self.floor.get(content).is_slab() {
            cx.error(
                format!("{pointer}/floor"),
                "a floor of ground above the ground",
                self.floor.path(content),
                "a floor made of a material",
            );
        }
    }

    /// The middle of the box round it.
    pub fn middle(&self) -> Pos<Meters> {
        Rect::from_points(self.outline.iter().copied()).center()
    }

    /// The terrain it lays inside its outline: none for a slab over the ground's storey, or one
    /// that leaves the ground as it is.
    pub fn terrain(&self, content: &Content) -> Option<TerrainId> {
        self.storey
            .is_ground()
            .then(|| self.floor.get(content).terrain())
            .flatten()
    }

    /// What a body stands on inside it and what a step on it sounds like: none for a floor that
    /// is the ground.
    pub fn deck(&self, content: &Content) -> Option<(Deck, Option<SfxId>)> {
        let slab = self.floor.get(content).slab(content)?;
        self.storey.is_ground().then(|| {
            (
                Deck::level(self.outline.clone(), self.height),
                slab.footstep,
            )
        })
    }

    /// What a body of its storey stands on inside it and what a step on it sounds like, for a
    /// slab laid over the ground's storey: open to the sky, with no well in it yet.
    pub fn upper(&self, content: &Content) -> Option<(UpperFloor, Option<SfxId>)> {
        let slab = self.floor.get(content).slab(content)?;
        (!self.storey.is_ground()).then(|| {
            (
                UpperFloor {
                    storey: self.storey,
                    outline: self.outline.clone(),
                    height: self.height,
                    wells: Vec::new(),
                    under: None,
                },
                slab.footstep,
            )
        })
    }

    /// Builds what the floor is on `on`: its slab on its posts, the wall under its edge and
    /// what stands along it wherever what lies beside it lies lower.
    pub fn lay(&self, on: &LaidOn, work: &mut LaidWork) {
        let content = on.content;
        let def = self.floor.get(content);
        let mut builder = LaidBuilder::at(snapped(self.middle()), self.height.0);
        let ring = self.ring();
        let slab = match def.look(content) {
            FloorLook::Slab(slab) => {
                let deck = Deck::level(self.outline.clone(), self.height);
                builder.slab(slab.material, (slab.tile, slab.thick), &deck);
                if let Some(posts) = slab.posts {
                    let line = LaidLine::of(&ring);
                    let inset = posts.thick.0 / 2.0;
                    for along in spaced_corners(&line, posts.every.0) {
                        let (at, way) = line.at(along);
                        let at = at + inward(way) * inset;
                        builder.post(
                            &posts,
                            at,
                            (on.ground(at) - SUNK, self.height.0 - slab.thick.0),
                        );
                    }
                }
                Some(slab.thick.0)
            }
            FloorLook::Ground { .. } => None,
        };
        self.hold_edge(on, def, (&ring, slab), &mut builder, work);
        work.pieces.extend(builder.finish(content));
    }

    /// The wall under the floor's edge and what stands along it, wherever what lies beside the
    /// floor lies lower.
    fn hold_edge(
        &self,
        on: &LaidOn,
        def: &FloorDef,
        (ring, slab): (&[Pos<Meters>], Option<f64>),
        builder: &mut LaidBuilder,
        work: &mut LaidWork,
    ) {
        if def.edge.is_none() && def.along.is_empty() {
            return;
        }
        let content = on.content;
        let wall = def.edge.map(|wall| wall.get(content));
        let height = self.height.0;
        // The wall under a slab hangs within its edge; one holding ground stands outside it,
        // over the bank the ground's samples leave between the floor and what lies beside it. Its
        // coping is as high as the floor, so it ends where the floor begins: over the floor the
        // two would lie in one plane, each drawn through the other.
        let thick = wall.map_or(0.0, |wall| wall.thick.0);
        let proud = wall
            .and_then(|wall| wall.cap.as_ref())
            .map_or(0.0, |cap| cap.proud.0);
        let (across, beside) = match slab {
            Some(_) => ((0.0, thick), TileKey::spacing(0).0),
            None => (
                (-proud - thick, -proud),
                proud + thick + TileKey::spacing(0).0,
            ),
        };
        let line = LaidLine::of(ring);
        // Side by side: a long edge runs over many tiles of the ground, and a tile nothing read
        // before is worked out as its first point is measured.
        let measured: Vec<(f64, Pos<Meters>, f64)> = line
            .measured(0.0, line.length())
            .into_par_iter()
            .map(|along| {
                let (at, way) = line.at(along);
                // Where what is stood on of its storey meets the edge within a step of it, the
                // edge stands open to it: a deck by the ground's, another floor (a building's
                // room a balcony is laid against) by one over it.
                let outside = at - inward(way) * MEETS_WITHIN;
                let met = if self.storey.is_ground() {
                    on.stood
                        .deck_at(outside)
                        .map(|(_, deck)| deck.height_at(at).0)
                } else {
                    on.stood
                        .floor_at(outside, self.storey)
                        .map(|(_, floor)| floor.height.0)
                }
                .filter(|met| (met - height).abs() <= on.step());
                let lies = met.map_or_else(|| on.stood(at - inward(way) * beside), |_| height);
                (along, at, lies)
            })
            .collect();
        let dropped = |least: f64| -> Vec<Vec<(f64, Pos<Meters>, f64)>> {
            let mut stretches: Vec<Vec<(f64, Pos<Meters>, f64)>> = Vec::new();
            let mut open = false;
            for measure in &measured {
                if height - measure.2 > least {
                    if !open {
                        stretches.push(Vec::new());
                    }
                    stretches
                        .last_mut()
                        .expect("a stretch begun")
                        .push(*measure);
                    open = true;
                } else {
                    open = false;
                }
            }
            stretches.retain(|stretch| stretch.len() > 1);
            stretches
        };
        let held = dropped(LEAST_DROP);
        let walled = wall.is_some()
            || (def.along.iter()).any(|along| matches!(along.stands, StandsAlong::Wall(_)));
        let pieces: Vec<LaidAutomatic> = held
            .iter()
            .map(|stretch| LaidAutomatic {
                piece: AutomaticPiece::Wall,
                line: stretch.iter().map(|(_, at, _)| *at).collect(),
                prop: None,
            })
            .collect();
        let left_out = if walled {
            hidden(
                &self.left_out,
                AutomaticPiece::Wall,
                pieces.iter().map(LaidAutomatic::middle),
            )
        } else {
            Vec::new()
        };
        let open: Vec<(f64, f64)> = left_out
            .iter()
            .map(|&index| (held[index][0].0, held[index].last().expect("a stretch").0))
            .collect();
        let kept = |stretch: &[(f64, Pos<Meters>, f64)]| {
            !(open.iter()).any(|(from, to)| (*from..=*to).contains(&stretch[0].0))
        };
        if walled {
            work.automatic.extend(
                (pieces.into_iter().enumerate())
                    .filter(|(index, _)| !left_out.contains(index))
                    .map(|(_, piece)| piece),
            );
        }
        if let Some(faced) = wall.and_then(|wall| wall.faced(content)) {
            for stretch in held.iter().filter(|stretch| kept(stretch)) {
                let stations: Vec<WallStation> = stretch
                    .iter()
                    .map(|(_, at, beside)| WallStation {
                        at: *at,
                        foot: beside - SUNK,
                        top: height - slab.unwrap_or(0.0),
                    })
                    .collect();
                builder.wall(&faced, across, &stations);
            }
        }
        let toward = if slab.is_some() { 1.0 } else { -1.0 };
        for stretch in dropped(on.step()).iter().filter(|stretch| kept(stretch)) {
            let points: Vec<Pos<Meters>> = stretch.iter().map(|(_, at, _)| *at).collect();
            stand_along(
                on,
                (&mut *builder, &mut *work),
                &def.along,
                &points,
                toward,
                &|_| Some(height),
            );
        }
    }

    /// The outline going round to the left with its first corner again at its end, so what lies
    /// inside lies to the left of each edge.
    fn ring(&self) -> Vec<Pos<Meters>> {
        let mut ring = self.outline.clone();
        let turns: f64 = (0..ring.len())
            .map(|at| {
                ring[at]
                    .to_vector()
                    .cross(ring[(at + 1) % ring.len()].to_vector())
            })
            .sum();
        if turns < 0.0 {
            ring.reverse();
        }
        ring.extend(ring.first().copied());
        ring
    }
}

/// A floor that is the ground levels it inside its outline: ground that lay higher beside it
/// comes back over the floor's skirt, and ground that lay lower is left as it lay.
impl LaysGroundwork for Floor {
    fn groundwork(&self, content: &Content, _floored: HeightReads<'_>) -> Vec<Groundwork> {
        let def = self.floor.get(content);
        if def.is_slab() || !self.storey.is_ground() {
            return Vec::new();
        }
        vec![Groundwork::Level {
            outline: self.outline.clone(),
            height: self.height,
            skirt: def.skirt,
            drops: true,
        }]
    }
}

/// How near a floor's edge a deck lies to meet it.
const MEETS_WITHIN: f64 = 0.05;

/// The least the ground beside a floor lies under it for the floor's edge to be held there.
const LEAST_DROP: f64 = 0.02;

/// The way into what an edge running along `way` goes round to the left.
fn inward(way: Offset<Meters>) -> Offset<Meters> {
    Offset::new(-way.y, way.x)
}

fn snapped(at: Pos<Meters>) -> Pos<Meters> {
    Pos::new(sixteenth(at.x), sixteenth(at.y))
}

/// How far along `line` something stands that stands at each of its corners and between them no
/// farther apart than `every`.
fn spaced_corners(line: &LaidLine, every: f64) -> Vec<f64> {
    let whole = line.stretch(0.0, line.length());
    let mut along = Vec::new();
    let mut walked = 0.0;
    for ends in whole.windows(2) {
        let run = ends[0].distance_to(ends[1]);
        let steps = (run / every).ceil().max(1.0) as usize;
        along.extend((0..steps).map(|step| walked + run * step as f64 / steps as f64));
        walked += run;
    }
    along
}

//! Landforms past what weather alone makes, as magic would raise them: stepped tablelands, craters,
//! rifts, fields of needle spires and ranges that run round in rings. Each kind shapes the share of
//! the land its design gives it, in wonders of the sizes it gives, set down where the land stands
//! over the sea. They are raised before weather wears the land, so rain gullies them and rivers
//! find their way off them as off any land, and magic holds their walls: frost never slumps them.
//! A wonder may carry a climate of its own round it, a frozen crater or a rift steaming warm.

use noise::{Fbm, MultiFractal, NoiseFn, Perlin};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Field, SeededLand};
use crate::core::math::{Rng, smoothstep};
use crate::core::units::{Celsius, Meters};

/// A kind of wonder the land holds: how much of the land it shapes, 0 to 1, how large each one is,
/// its shape, and the climate it carries round it, none where it lies in the land's own.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wonder {
    pub share: f32,
    pub across: Sizes,
    pub shape: WonderShape,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub climate: Option<Aura>,
}

/// The shape of a wonder.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WonderShape {
    /// A tableland standing `rise` over the land on sheer walls, climbing to its top in `steps`
    /// terraces.
    Mesa { rise: Meters, steps: u8 },
    /// A round bowl sunk `depth` into the land, ringed by a rim raised `rim` over it.
    Crater { depth: Meters, rim: Meters },
    /// A long tear in the land, `width` across and `depth` deep, as long as the wonder is across.
    Rift { width: Meters, depth: Meters },
    /// A field of needle towers, each `spire` wide at its foot and up to `rise` tall.
    Spires { spire: Meters, rise: Meters },
    /// A range running round in a ring, `width` across and `rise` high.
    Ring { width: Meters, rise: Meters },
}

/// The climate a wonder carries round it: warmer by `warmth` and wetter by `wetness` than the
/// land's own over the wonder itself, fading to the land's own over `reach` out from it, along its
/// own shape: a rift's runs the length of the rift, a ring's round the ring.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aura {
    pub warmth: Celsius,
    pub wetness: f32,
    pub reach: Meters,
}

/// How large something is drawn, somewhere between `least` and `most`.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sizes {
    pub least: Meters,
    pub most: Meters,
}

impl Sizes {
    /// Refuses sizes that aren't sizes, or whose least passes their most.
    pub fn check(&self, pointer: &str, cx: &mut crate::core::content::RowCheck) {
        cx.at_least(format!("{pointer}/least"), self.least.0, 1.0, "m");
        if self.most.0 < self.least.0 {
            cx.error(
                pointer,
                "empty range",
                format!("{} to {} m", self.least.0, self.most.0),
                "a least size at most the most",
            );
        }
    }

    /// A size drawn between the least and the most.
    pub(super) fn drawn(&self, rng: &mut Rng) -> f64 {
        self.least.0 + f64::from(rng.rand_float()) * (self.most.0 - self.least.0)
    }

    pub(super) fn typical(&self) -> f64 {
        (self.least.0 + self.most.0) / 2.0
    }
}

impl WonderShape {
    /// How much of the land one wonder of this shape `across` wide shapes.
    fn footprint(&self, across: f64) -> f64 {
        match *self {
            WonderShape::Rift { width, .. } => across * width.0 * RIFT_REACH,
            WonderShape::Ring { width, .. } => std::f64::consts::PI * across * width.0 * RING_REACH,
            _ => std::f64::consts::PI * (across / 2.0).powi(2),
        }
    }
}

/// The wonders as they stand on the land: the samples whose walls magic holds, and how much warmer
/// and wetter than the land's own climate the wonders' climates have each sample lie.
pub(super) struct Raised {
    pub held: Vec<bool>,
    pub warmer: Vec<f32>,
    pub wetter: Vec<f32>,
}

impl Raised {
    /// How much warmer and wetter the wonders have sample `at` lie.
    pub fn leaning(&self, at: usize) -> (f64, f64) {
        (f64::from(self.warmer[at]), f64::from(self.wetter[at]))
    }
}

/// Raises `design`'s wonders on `land`, each where the land stands over `sea_level`.
pub(super) fn raise(land: &mut Field, design: &SeededLand, sea_level: f64) -> Raised {
    let land_area = land
        .values
        .iter()
        .filter(|&&height| height > sea_level)
        .count() as f64
        * land.spacing
        * land.spacing;
    let mut raised = Raised {
        held: vec![false; land.len()],
        warmer: vec![0.0; land.len()],
        wetter: vec![0.0; land.len()],
    };
    for (index, wonder) in design.wonders.iter().enumerate() {
        let mut rng = Rng::new(u64::from(design.seed).wrapping_mul(WONDER_SEEDS) + index as u64);
        let outline = Fbm::<Perlin>::new(design.seed.wrapping_add(WONDER_NOISE + index as u32))
            .set_octaves(4);
        let footprint = wonder.shape.footprint(wonder.across.typical());
        let count = (f64::from(wonder.share) * land_area / footprint).round();
        for _ in 0..count as usize {
            let across = wonder.across.drawn(&mut rng);
            let Some(middle) = site(land, &mut rng, sea_level) else {
                break;
            };
            let standing = Standing {
                middle,
                across,
                turn: f64::from(rng.rand_float()) * std::f64::consts::TAU,
                seed: rng.rand_range(0..u32::MAX),
                outline: outline.clone().set_frequency(OUTLINE_WAVES / across),
            };
            shape(land, &mut raised, wonder, &standing);
        }
    }
    raised
}

/// A place on land for a wonder to stand, drawn at random: none where the land holds no place over
/// the sea within a few draws.
fn site(land: &Field, rng: &mut Rng, sea_level: f64) -> Option<[f64; 2]> {
    (0..SITE_DRAWS).find_map(|_| {
        let at = rng.rand_range(0..land.len() as u32) as usize;
        (land.values[at] > sea_level).then(|| {
            [
                (at % land.columns) as f64 * land.spacing,
                (at / land.columns) as f64 * land.spacing,
            ]
        })
    })
}

/// Where and how one wonder stands: round `middle`, `across` wide, turned by `turn`, drawing what
/// it draws at random from `seed`, its outline wandering as `outline` draws it.
struct Standing {
    middle: [f64; 2],
    across: f64,
    turn: f64,
    seed: u32,
    outline: Fbm<Perlin>,
}

/// Raises one `wonder` as `standing` stands it: marks in `raised` the samples it raises a wall on,
/// and lays the climate it carries round it.
fn shape(land: &mut Field, raised: &mut Raised, wonder: &Wonder, standing: &Standing) {
    let Standing {
        middle,
        across,
        turn,
        seed,
        ref outline,
    } = *standing;
    let radius = across / 2.0;
    let aura_reach = wonder.climate.map_or(0.0, |aura| aura.reach.0);
    let reach = radius * REACH_PAST + aura_reach;
    let spacing = land.spacing;
    let first = |along: f64| ((along - reach) / spacing).floor().max(0.0) as usize;
    let last = |along: f64, samples: usize| {
        (((along + reach) / spacing).ceil().max(0.0) as usize).min(samples - 1)
    };
    let (columns, rows) = (land.columns, land.rows);
    for row in first(middle[1])..=last(middle[1], rows) {
        for column in first(middle[0])..=last(middle[0], columns) {
            let place = [column as f64 * spacing, row as f64 * spacing];
            let (dx, dy) = (place[0] - middle[0], place[1] - middle[1]);
            let wander = 1.0 + OUTLINE_WANDER * outline.get(place);
            let off = dx.hypot(dy) / radius / wander;
            let (lift, away) = match wonder.shape {
                WonderShape::Mesa { rise, steps } => {
                    let inward = (1.0 - off).max(0.0);
                    let steps = f64::from(steps.max(1));
                    let terrace = (inward / TERRACE_WIDTH).ceil().min(steps);
                    (rise.0 * terrace / steps, (off - 1.0).max(0.0) * radius)
                }
                WonderShape::Crater { depth, rim } => {
                    let bowl = (1.0 - (off / CRATER_BOWL).powi(2)).max(0.0);
                    let ridge = (-((off - CRATER_RIM) / CRATER_RIM_WIDTH).powi(2)).exp();
                    (
                        rim.0 * ridge - depth.0 * bowl,
                        (off - 1.0).max(0.0) * radius,
                    )
                }
                WonderShape::Rift { width, depth } => {
                    let (along, aside) = (
                        dx * turn.cos() + dy * turn.sin(),
                        -dx * turn.sin() + dy * turn.cos(),
                    );
                    let length = along.abs() / radius;
                    let aside = (aside + across * RIFT_BEND * outline.get([along, 0.0])).abs();
                    let ends = f64::from(smoothstep(1.0, RIFT_TAPER, length as f32));
                    let walls = f64::from(smoothstep(
                        width.0 as f32 * RIFT_LIP,
                        width.0 as f32 / 2.0,
                        aside as f32,
                    ));
                    let away = (aside - width.0 / 2.0)
                        .max((length - 1.0) * radius)
                        .max(0.0);
                    (-depth.0 * ends * walls, away)
                }
                WonderShape::Spires { spire, rise } => {
                    let field = f64::from(smoothstep(1.0, SPIRE_FIELD_EDGE, off as f32));
                    (
                        field * needles(place, spire.0, rise.0, seed),
                        (off - 1.0).max(0.0) * radius,
                    )
                }
                WonderShape::Ring { width, rise } => {
                    let width = width.0 * (1.0 + RING_WIDENS * outline.get([place[0], -place[1]]));
                    let from_crest = (off - 1.0).abs() * radius;
                    let band = from_crest / width * 2.0;
                    let unbroken = smoothstep(
                        RING_GAPS,
                        RING_GAPS + 0.3,
                        outline.get([place[1], place[0]]) as f32,
                    );
                    let lift = rise.0 * (-band * band).exp() * f64::from(unbroken);
                    (lift, (from_crest - width / 2.0).max(0.0))
                }
            };
            let at = row * columns + column;
            land.values[at] += lift;
            if lift.abs() > HELD_LEAST {
                raised.held[at] = true;
            }
            if let Some(aura) = wonder.climate {
                let share = smoothstep(aura.reach.0 as f32, 0.0, away as f32);
                let warmer = aura.warmth.0 * share;
                if warmer.abs() > raised.warmer[at].abs() {
                    raised.warmer[at] = warmer;
                }
                let wetter = aura.wetness * share;
                if wetter.abs() > raised.wetter[at].abs() {
                    raised.wetter[at] = wetter;
                }
            }
        }
    }
}

/// How high the spires of a field stand at `place`: one spire in each cell of a grid three spires
/// wide, set down somewhere in its cell and drawn its own height, rising to a needle.
fn needles(place: [f64; 2], spire: f64, rise: f64, seed: u32) -> f64 {
    let cell = spire * SPIRE_CELLS;
    let (column, row) = (
        (place[0] / cell).floor() as i64,
        (place[1] / cell).floor() as i64,
    );
    let mut highest = 0.0f64;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (x, y) = (column + dx, row + dy);
            let drawn = |salt: u64| {
                let mut rng = Rng::new(
                    u64::from(seed)
                        ^ (x as u64).wrapping_mul(SPIRE_X)
                        ^ (y as u64).wrapping_mul(SPIRE_Y)
                        ^ salt,
                );
                f64::from(rng.rand_float())
            };
            let foot = [(x as f64 + drawn(1)) * cell, (y as f64 + drawn(2)) * cell];
            let off = (place[0] - foot[0]).hypot(place[1] - foot[1]) / (spire / 2.0);
            let tall = rise * (SPIRE_SHORTEST + (1.0 - SPIRE_SHORTEST) * drawn(3));
            highest = highest.max(tall * (1.0 - off).max(0.0).powf(SPIRE_TAPER));
        }
    }
    highest
}

/// How far a wonder must raise or sink a sample for magic to hold the wall there.
const HELD_LEAST: f64 = 1.0;
/// How far past its radius a wonder reaches, in radii, and how far its outline wanders from round,
/// in radii, in waves this many to its width.
const REACH_PAST: f64 = 1.5;
const OUTLINE_WANDER: f64 = 0.25;
const OUTLINE_WAVES: f64 = 3.0;
/// How many places a wonder tries before it gives up on finding land.
const SITE_DRAWS: usize = 64;
/// Where the wonders' draws and noise take their seeds from, apart from the land's shapes.
const WONDER_SEEDS: u64 = 0x9E37_79B9;
const WONDER_NOISE: u32 = 32;
/// How wide a mesa's terraces are, in radii.
const TERRACE_WIDTH: f64 = 0.12;
/// Where a crater's bowl ends and its rim crests, and how wide the rim is, in radii.
const CRATER_BOWL: f64 = 0.8;
const CRATER_RIM: f64 = 0.85;
const CRATER_RIM_WIDTH: f64 = 0.15;
/// How much of the land along it a rift shapes, in its widths; how far it bends side to side, in
/// its lengths; where along it, in half lengths, it starts to taper to its ends; and how far out its lip
/// reaches, in widths.
const RIFT_REACH: f64 = 2.0;
const RIFT_BEND: f64 = 0.08;
const RIFT_TAPER: f32 = 0.8;
const RIFT_LIP: f32 = 0.7;
/// Where a spire field thins out, in radii; how wide each spire's cell is, in spires; how tall its
/// shortest spires are, against its tallest; and how sharply they taper.
const SPIRE_FIELD_EDGE: f32 = 0.6;
const SPIRE_CELLS: f64 = 3.0;
const SPIRE_SHORTEST: f64 = 0.4;
const SPIRE_TAPER: f64 = 0.6;
const SPIRE_X: u64 = 0x85EB_CA6B;
const SPIRE_Y: u64 = 0xC2B2_AE35;
/// How much of the land a ring range shapes, in its widths round its length; how much wider and
/// narrower than its width it runs; and past what in its outline's noise, -1 to 1, it stands
/// unbroken, so it breaks into arcs where the noise runs lower.
const RING_REACH: f64 = 2.0;
const RING_WIDENS: f64 = 0.4;
const RING_GAPS: f32 = -0.35;

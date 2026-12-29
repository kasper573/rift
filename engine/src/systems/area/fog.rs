//! Fog as it lies in an area: banks of thicker air placed over the ground, each fogging what is
//! seen through it by how much of it the eye looks through, and lit by the sky over it.

use bevy::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{ContentProblem, Loading};
use crate::core::geometry::GroundPiece;
use crate::core::ground::{FINEST_STEP, HeightReads, LiquidReads};
use crate::core::math::{Pos, Rect, Rgb};
use crate::core::render::RenderOrigin;
use crate::core::render::world::SIGHT_LENGTHS;
use crate::core::render::world::haze::{HazeBank, HazeBox, HazeShape};
use crate::core::units::Meters;
use crate::systems::GameSettings;
use crate::systems::area::group::SceneOf;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::{AreaDef, LaidModule, placed};

/// A bank of fog lying over the ground of `over`: thickest at the lowest ground it lies over,
/// thinning upward until `depth` over that ground little of it is left, and thinning out over
/// `edge` metres in from its sides.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FogBank {
    pub over: GroundPiece,
    /// How far something still shows through its thickest air, looking level.
    pub sight: Meters,
    pub depth: Meters,
    pub edge: Meters,
    /// How much nearer saturated air and a cloudburst round the eye close its sight in, each a
    /// share of the way.
    pub moist_closer: f32,
    pub rain_closer: f32,
    pub shafts: FogShafts,
    /// The light the fog sheds under a dark sky, which has none to give it. Unused under the
    /// air, whose sky lights the fog.
    pub glow: Option<Rgb>,
    /// How thick it lies under the sky, of how thick it gets; as thick as it gets without one.
    pub when: Option<SkyCondition>,
}

/// How thick the low air the sun's shafts show in stands in a bank round the eye, in dry air and
/// in saturated: dry air thin, so the shafts show only where the light breaks through.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f32; 2]", into = "[f32; 2]")]
#[schemars(with = "[f32; 2]")]
pub struct FogShafts {
    /// How thick it stands in dry air.
    pub dry: f32,
    /// How thick it stands in saturated air.
    pub moist: f32,
}

crate::two_ends!(FogShafts { dry, moist }: f32);

impl FogShafts {
    /// How thick the shafts' air stands in air as moist as `humidity`.
    pub fn air(&self, humidity: f32) -> f32 {
        self.dry + (self.moist - self.dry) * humidity.clamp(0.0, 1.0)
    }
}

/// A bank as it lies in an area: over ground and liquid that lie nowhere lower than `floor` within it.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidFog {
    pub bank: FogBank,
    pub floor: Meters,
    shape: HazeShape,
}

impl FogBank {
    /// The bank as it lies over the ground and the liquid of an area.
    pub(super) fn laid(self, heights: HeightReads<'_>, liquid: LiquidReads<'_>) -> LaidFog {
        LaidFog {
            floor: self.floor(heights, liquid),
            shape: HazeShape::of(&self.over),
            bank: self,
        }
    }

    /// The ground that how the bank lies is worked out of.
    pub(super) fn reads(&self) -> Rect<Meters> {
        let past = self.floor_step().0.max(FINEST_STEP.0);
        self.over.bounds().inflate(past, past)
    }

    fn floor_step(&self) -> Meters {
        let size = self.over.bounds().size;
        Meters(size.width.min(size.height) / f64::from(FLOOR_STEPS))
    }

    /// How far something still shows through the bank's thickest air in air as moist as
    /// `humidity` while it `rains` round the eye (0 none to 1 a cloudburst): the moister and
    /// the harder it rains, the nearer.
    pub fn sight_in(&self, humidity: f32, rains: f32) -> Meters {
        let closer = (1.0 - self.moist_closer * humidity.clamp(0.0, 1.0))
            * (1.0 - self.rain_closer * rains.clamp(0.0, 1.0));
        Meters(self.sight.0 * f64::from(closer))
    }

    /// How far from `at` the bank lies over the ground, none inside it.
    pub fn distance(&self, at: Pos<Meters>) -> Meters {
        Meters((-self.over.inward(at).0).max(0.0))
    }

    /// The lowest that `ground` and `liquid` lie within the bank, as near as a walk along its edge
    /// and across it at every `FLOOR_STEPS`th of its width and its length finds, read no finer
    /// than the walk's step.
    pub fn floor(&self, ground: HeightReads<'_>, liquid: LiquidReads<'_>) -> Meters {
        let bounds = self.over.bounds();
        let (low, size) = (bounds.min(), bounds.size);
        let step = self.floor_step();
        let floor = (0..=FLOOR_STEPS)
            .flat_map(|row| (0..=FLOOR_STEPS).map(move |column| (column, row)))
            .map(|(column, row)| {
                Pos::new(
                    low.x + size.width * f64::from(column) / f64::from(FLOOR_STEPS),
                    low.y + size.height * f64::from(row) / f64::from(FLOOR_STEPS),
                )
            })
            .filter(|at| self.over.holds(*at))
            .chain(self.over.rings().iter().flatten().copied())
            .map(|at| {
                let height = ground.height_at_spacing(at, step).0;
                height.max(liquid.height_at_spacing(at, step).0)
            })
            .fold(f64::INFINITY, f64::min);
        Meters(floor)
    }
}

impl LaidFog {
    /// The bank as it fogs what is seen through it in air as moist as `humidity` while it
    /// `rains` round the eye, lying `share` as thick as it gets, a glow of full strength
    /// shining `white` candela per square metre, told from `origin`.
    pub fn seen(
        &self,
        humidity: f32,
        rains: f32,
        share: f32,
        white: f32,
        origin: &RenderOrigin,
    ) -> HazeBank {
        let bank = &self.bank;
        let bounds = bank.over.bounds();
        let glow = bank.glow.map_or(Vec3::ZERO, |glow| {
            glow.color().to_linear().to_vec3() * white
        });
        HazeBank {
            within: HazeBox {
                low: origin.ground_point(bounds.min()),
                high: origin.ground_point(bounds.max()),
                floor: self.floor.0 as f32,
                fall: bank.depth.0 as f32 / SIGHT_LENGTHS,
                thickest: SIGHT_LENGTHS / bank.sight_in(humidity, rains).0 as f32 * share,
                edge: bank.edge.0 as f32,
                glow,
            },
            shape: self.shape.clone(),
        }
    }
}

/// Fog never hides what the game lets a player act on: a bank whose sight is shorter than the
/// game's own is refused. A bank under a dark sky that sheds no glow only dims what is seen
/// through it, which is rarely what was meant, and is warned of.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let sight = content.built::<GameSettings>().sight;
    for (id, area) in loading.rows::<AreaDef>(&content) {
        let placed = placed(&content, id);
        for module in placed {
            let LaidModule::Fog(bank) = &module.module else {
                continue;
            };
            let (file, pointer) = placed.site_of(module, &content, SceneOf::Area(id));
            if bank.sight.0 < sight.0 {
                loading.json_error(
                    &file,
                    &format!("{pointer}/fog/sight"),
                    ContentProblem::new(
                        "fog thicker than the game's sight",
                        format!("{} metres", bank.sight.0),
                        format!("Players must see at least {} m.", sight.0),
                    ),
                );
            }
            if !area.light.over().is_air() && bank.glow.is_none() {
                loading.json_warning(
                    &file,
                    &format!("{pointer}/fog/glow"),
                    ContentProblem::new(
                        "fog without light",
                        "no glow under a dark sky",
                        "Fog without light only dims what is behind it.",
                    ),
                );
            }
        }
    }
}

/// How finely a bank is walked across for its floor, each way.
const FLOOR_STEPS: u32 = 48;

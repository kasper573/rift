//! Roads, lanes and paths: a way is a line and a kind. The kind says what the ground under it
//! becomes and what stands along it, so a lane is drawn once and never dressed.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    ContentFile, ContentId, ContentRegistry, LoadStep, Loading, NamedContent, Nearby, RowCheck,
    serial,
};
use crate::core::ground::GROUNDWORK_REACH;
use crate::core::math::Pos;
use crate::core::units::{Degrees, Meters};
use crate::systems::area::automatic::Skip;
use crate::systems::area::terrain::TerrainId;
use crate::systems::build::{Alongside, ClimbId, ClimbLook, FloorId, FloorLook, check_along};

mod laid;

pub use laid::{WayDeck, WaySection};

pub type WayId = ContentId<WayDef>;

pub fn content(registry: &mut ContentRegistry) {
    registry
        .file::<WayDef>()
        .named::<WayDef>()
        .hook(LoadStep::Across, check_kinds);
}

/// The narrowest and the widest a way is.
pub const NARROWEST_WAY: Meters = Meters(0.5);
pub const WIDEST_WAY: Meters = Meters(64.0);
/// How many points a way's line has at the most.
pub const MAX_WAY_POINTS: usize = 512;

/// A kind of way: how wide it is drawn, the ground laid under it, the grade it holds, what
/// stands along it, and how it gets up what is too steep for it and across liquid.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WayDef {
    pub name: String,
    /// How wide it is, where a way of it doesn't say.
    pub width: Meters,
    /// The terrain laid under it.
    pub terrain: TerrainId,
    /// The steepest the ground runs along it.
    pub steepest: Degrees,
    /// How far out from it its banks come back to the ground as it lay.
    pub shoulder: Meters,
    /// What stands along each of its sides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<Alongside>,
    /// The climb it lays, as wide as itself, where the ground rises more steeply than it holds.
    /// The ground is left that steep without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<ClimbId>,
    /// The floor it lays over liquid deeper than its `ford`. It is refused such liquid without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck: Option<FloorId>,
    /// The deepest liquid it runs through, over the ground as it lies there.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub ford: Meters,
}

impl ContentFile for WayDef {
    const TABLE: &'static str = "way";

    fn fresh(near: &Nearby) -> Result<WayDef, String> {
        Ok(WayDef {
            name: near.name(),
            width: Meters(3.0),
            terrain: near.file()?,
            steepest: Degrees(8.0),
            shoulder: Meters(2.0),
            edges: Vec::new(),
            steps: None,
            deck: None,
            ford: Meters(0.0),
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        check_width("/width", self.width, cx);
        cx.range("/steepest", self.steepest.0, 0.5, 60.0, "degrees of slope");
        cx.range(
            "/shoulder",
            self.shoulder.0,
            0.0,
            GROUNDWORK_REACH.0,
            "m out from it",
        );
        cx.range("/ford", self.ford.0, 0.0, 16.0, "m of liquid");
        check_along("/edges", &self.edges, cx);
    }
}

impl NamedContent for WayDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// Every way kind's deck is a slab, since a floor that is the ground lies over no liquid, and
/// its steps are steps walked, since a way is walked from end to end.
fn check_kinds(loading: &mut Loading) {
    let content = loading.content();
    for (id, way) in loading.rows::<WayDef>(&content) {
        let mut check = RowCheck::default();
        if let Some(steps) = way.steps {
            let climb = steps.get(&content);
            if !climb.walked() || !matches!(climb.look, ClimbLook::Steps { .. }) {
                check.error(
                    "/steps",
                    "steps that are not walked",
                    steps.path(&content),
                    "a climb that is walked and looks as steps",
                );
            }
        }
        if let Some(deck) = way.deck
            && matches!(deck.get(&content).look, FloorLook::Ground { .. })
        {
            check.error(
                "/deck",
                "a deck that is the ground",
                deck.path(&content),
                "a floor whose look is a slab",
            );
        }
        loading.row_errors(id, check);
    }
}

/// A way of a kind drawn on an area along the line through `points`.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Way {
    pub way: WayId,
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from"
    )]
    pub points: Vec<Pos<Meters>>,
    /// How wide it is, in place of its kind's width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<Meters>,
    /// The places it leaves out a piece it works out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skips: Vec<Skip>,
}

impl Way {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.count(
            format!("{pointer}/points"),
            self.points.len(),
            2,
            MAX_WAY_POINTS,
            "points",
        );
        if let Some(width) = self.width {
            check_width(&format!("{pointer}/width"), width, cx);
        }
    }
}

fn check_width(pointer: &str, width: Meters, cx: &mut RowCheck) {
    cx.range(pointer, width.0, NARROWEST_WAY.0, WIDEST_WAY.0, "m wide");
}

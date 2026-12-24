//! Roads, lanes and paths, and steps standing by themselves: a way is a line and a kind. The kind
//! says what the ground under it becomes and what stands along it, so a lane is drawn once and
//! never dressed.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    Content, ContentFile, ContentId, ContentRegistry, LoadStep, Loading, RowCheck, SchemaMark,
    serial,
};
use crate::core::ground::GROUNDWORK_REACH;
use crate::core::math::Pos;
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::area::automatic::LeftOut;
use crate::systems::area::terrain::TerrainId;
use crate::systems::build::{
    Along, Climb, FloorId, LONGEST_CLIMB, MadeOf, SHORTEST_CLIMB, StepsOf, check_along,
};

mod laid;

pub use laid::{WayDeck, WaySection};

pub type WayId = ContentId<WayDef>;

pub fn content(registry: &mut ContentRegistry) {
    registry
        .file::<WayDef>()
        .hook(LoadStep::Across, check_kinds);
}

/// The narrowest and the widest a way is.
pub const NARROWEST_WAY: Meters = Meters(0.5);
pub const WIDEST_WAY: Meters = Meters(64.0);
/// How many points a way's line has at the most.
pub const MAX_WAY_POINTS: usize = 512;

/// A road along a line, or steps standing by themselves: how wide it is, the ground laid under it
/// and the grade it holds, how it gets up what is too steep for it and across liquid, and what
/// stands along it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WayDef {
    /// The terrain laid under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("it is only its steps"))]
    pub terrain: Option<TerrainId>,
    /// How wide it is, where a way of it doesn't say.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub width: Meters,
    /// The steepest the ground runs along it. Where the ground rises more steeply come its steps.
    pub steepest: Degrees,
    /// How far out from it its banks come back to the ground as it lay.
    pub shoulder: Meters,
    /// The steps it lays, as wide as itself, where the ground rises more steeply than it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("ground left steep"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub steps: Option<StepsOf>,
    /// The floor laid over liquid too deep to run through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("cannot cross"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub deck: Option<FloorId>,
    /// The deepest liquid it runs through, over the ground as it lies there.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(0.5))]
    pub ford: Meters,
    /// What stands along each of its sides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("bare sides"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub along: Vec<Along>,
}

impl WayDef {
    /// Whether it lays no ground: a straight run of steps from one point to another.
    pub fn is_steps(&self) -> bool {
        self.terrain.is_none()
    }
}

impl ContentFile for WayDef {
    const TABLE: &'static str = "way";
    const BASED: bool = true;
    const DEFAULTED: bool = true;
    const ROW_ALONE: bool = true;

    fn check(&self, cx: &mut RowCheck) {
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
        check_along("/along", &self.along, cx);
        if let Some(steps) = &self.steps {
            steps.check("/steps", cx);
        }
        if self.terrain.is_none() {
            if self.steps.is_none() {
                cx.gap("/terrain", "a way of nothing", "ground or steps");
            }
            let of_ground = [
                ("/deck", self.deck.is_some()),
                ("/along", !self.along.is_empty()),
                ("/ford", !self.ford.is_zero()),
            ];
            for (pointer, _) in of_ground.into_iter().filter(|(_, stated)| *stated) {
                cx.error(
                    pointer,
                    "not of this way",
                    "a way with no ground of its own",
                    "none here: a way that is only its steps lies on no ground",
                );
            }
        } else if let Some(steps) = &self.steps {
            let walked = steps.climbed.is_none() && matches!(steps.made_of, MadeOf::Material(_));
            if !walked {
                cx.error(
                    "/steps",
                    "steps that are not walked",
                    "a road up lengths of a prop, or up steps that are climbed",
                    "steps made of a material and walked",
                );
            }
        }
    }
}

/// Every way kind's deck is a slab, since a floor that is the ground lies over no liquid.
fn check_kinds(loading: &mut Loading) {
    let content = loading.content();
    for (id, way) in loading.rows::<WayDef>(&content) {
        let mut check = RowCheck::default();
        if let Some(deck) = way.deck
            && !deck.get(&content).is_slab()
        {
            check.error(
                "/deck",
                "a deck that is the ground",
                deck.path(&content),
                "a floor made of a material",
            );
        }
        loading.row_errors(id, check);
    }
}

/// A way of a kind drawn on an area along the line through `points`.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Way {
    /// What it is called in the scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("called by its kind"))]
    pub name: Option<String>,
    /// The kind of way it is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub way: WayId,
    /// The points its line runs through.
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from"
    )]
    pub points: Vec<Pos<Meters>>,
    /// How wide this one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("as wide as its kind"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub width: Option<Meters>,
    /// The storeys its first and its last point stand on.
    #[schemars(extend("default" = [0, 0]))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub storeys: [Storey; 2],
    /// The pieces it works out by itself that were deleted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub left_out: Vec<LeftOut>,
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

    /// What is wrong with the way by the kind it names: steps that bend or stand nowhere, or a road
    /// from one storey to another.
    pub fn check_made(&self, content: &Content, pointer: &str, cx: &mut RowCheck) {
        let def = self.way.get(content);
        if !def.is_steps() {
            if self.storeys != [Storey::GROUND; 2] {
                cx.error(
                    format!("{pointer}/storeys"),
                    "a road between storeys",
                    format!(
                        "storeys {} and {}",
                        self.storeys[0].number(),
                        self.storeys[1].number()
                    ),
                    "a road stays on one storey, the ground's",
                );
            }
            return;
        }
        if self.points.len() > 2 {
            cx.error(
                format!("{pointer}/points"),
                "steps with a bend",
                format!("{} points", self.points.len()),
                "steps run straight, from one point to another",
            );
        }
        if let [foot, top] = self.points[..] {
            cx.range(
                format!("{pointer}/points"),
                foot.distance_to(top),
                SHORTEST_CLIMB.0,
                LONGEST_CLIMB.0,
                "m over the ground",
            );
        }
    }

    /// The steps it is, where its kind lays no ground.
    pub fn climb(&self, content: &Content) -> Option<Climb> {
        let def = self.way.get(content);
        let steps = def.steps.clone().filter(|_| def.is_steps())?;
        let [first, .., last] = self.points[..] else {
            return None;
        };
        let [from, to] = self.storeys;
        // The higher of its ends is its top, whichever way it was drawn.
        let rises = to >= from;
        let ((foot, from), (top, to)) = if rises {
            ((first, from), (last, to))
        } else {
            ((last, to), (first, from))
        };
        Some(Climb {
            width: self.width.or(steps.width).unwrap_or(def.width),
            steps,
            foot,
            top,
            from,
            to,
        })
    }
}

fn check_width(pointer: &str, width: Meters, cx: &mut RowCheck) {
    cx.range(pointer, width.0, NARROWEST_WAY.0, WIDEST_WAY.0, "m wide");
}

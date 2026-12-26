//! What a game builds from: walls, floors and buildings as files of their own, each saying what
//! it is made of and how it is shaped, and the steps, the roofs and the posts they have. The
//! engine builds the meshes from them, so a house needs no model of its own, and a wall or a
//! floor is laid on an area as a line or an outline.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    Content, ContentFile, ContentId, ContentRegistry, LoadStep, Loading, RowCheck, SchemaMark,
    serial,
};
use crate::core::ground::GROUNDWORK_REACH;
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::actor::model::Declared;
use crate::systems::actor::skeleton::MoveName;
use crate::systems::area::material::{MaterialDef, MaterialId};
use crate::systems::area::prop::{PropDef, PropId};
use crate::systems::area::terrain::{TerrainDef, TerrainId};
use crate::systems::way::WayDef;

pub mod building;
mod climb;
mod floor;
mod frame;
pub mod laid;
mod look;
pub mod mesh;
mod outline;
pub mod pieces;
mod pointed;
mod roof;
mod rooms;
mod run;
pub mod stood;
mod storey;

pub use building::MAX_STOREYS;
pub use building::{
    Building, BuildingDef, BuildingId, BuildingOpening, BuildingPartition, BuildingStairs,
    BuildingStorey, Indoors, Lattice, LatticeSteps, RisesTo, RoomFloor, SpacedWindows,
};
pub use climb::{
    Climb, LONGEST_CLIMB, LaidClimb, SHORTEST_CLIMB, clear_of_wall, lead as climb_lead,
};
pub use floor::Floor;
pub use laid::{LaidFault, LaidOn, LaidProp, LaidShape, LaidWork};
pub use look::{FacedWall, FloorLook, PostsLook, StepsLook, WallLook};
pub use mesh::{BuiltModel, BuiltPart};
pub use pieces::BuiltPieces;
pub use pointed::{BuildingPart, TurnedBox, part_pointed_at};
pub use run::{WallGap, WallRun};
pub use stood::{
    BuiltKey, BuiltPiece, BuiltShape, DoorLeaf, LaidBuilding, LaidRoom, StoodBuilding, StoreySight,
    TimedDoor,
};

pub type WallId = ContentId<WallDef>;
pub type FloorId = ContentId<FloorDef>;

pub fn content(registry: &mut ContentRegistry) {
    registry
        .file::<WallDef>()
        .file::<FloorDef>()
        .file::<BuildingDef>()
        .hook(LoadStep::Across, check_pieces)
        .hook(LoadStep::Across, building::check_all)
        .hook(LoadStep::Across, check_climbed);
}

/// The highest storey anything is laid on: an area's storeys are counted in a byte.
pub const HIGHEST_STOREY: Storey = Storey(u8::MAX);

/// The thinnest and the thickest a wall may be.
pub const THINNEST_WALL: Meters = Meters(0.05);
pub const THICKEST_WALL: Meters = Meters(4.0);
/// The highest a wall may stand.
pub const HIGHEST_WALL: Meters = Meters(32.0);

/// The closest and the farthest apart the pieces of a wall, the props along an edge and the
/// posts under a floor stand.
pub const CLOSEST_SPACING: Meters = Meters(0.1);
pub const FARTHEST_SPACING: Meters = Meters(256.0);

crate::named_by_kind! {
    /// What something is made of: a material the engine builds it in, or a prop stood over and
    /// over.
    pub enum MadeOf { Material(MaterialDef), Prop(PropDef) }
}

crate::named_by_kind! {
    /// What a floor is made of: the ground, levelled and laid with a terrain, or a slab of a
    /// material.
    pub enum FloorMadeOf { Terrain(TerrainDef), Material(MaterialDef) }
}

crate::named_by_kind! {
    /// What stands along a line: a wall all along it, or a prop every so many metres.
    pub enum StandsAlong { Wall(WallDef), Prop(PropDef) }
}

/// What stands along a line: a house wall, a fence, a hedge.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallDef {
    /// What it is made of: a material the engine builds its faces in, or a prop stood over and
    /// over.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("something to be made of"))]
    pub made_of: MadeOf,
    /// How high it stands, and how high it blocks where it is made of a prop.
    pub height: Meters,
    /// How thick it is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a thickness"))]
    pub thick: Meters,
    /// Whom and what it stops.
    pub stops: WallStops,
    /// How far it is from one piece to the next, where it is made of a prop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("as long as the prop"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    pub apart: Option<Meters>,
    /// The coping along its top, where it is made of a material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub cap: Option<WallCap>,
    /// The timber standing out of its face, where it is made of a material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub frame: Option<WallFrame>,
    /// The prop it stands where a way goes through it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("just a gap"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub gate: Option<PropId>,
    /// How its top runs over ground that rises and falls.
    #[schemars(extend("default" = WallCrest::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with("level"))]
    pub top: WallCrest,
    /// The prop stood at each corner and end, where it is made of a prop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no posts"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub post: Option<PropId>,
}

/// What a wall stops: a house wall everything, a fence everyone on foot, a kerb nobody.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallStops {
    Everything,
    OnFoot,
    Nobody,
}

impl WallStops {
    /// Whether a body on foot is kept from crossing it.
    pub fn stops_feet(self) -> bool {
        self != WallStops::Nobody
    }
}

/// How the top of a wall standing along a line runs: as high over the ground all along, or level
/// from where the wall starts.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallCrest {
    #[default]
    FollowsGround,
    Level,
}

/// Whether the model of `prop` is ever cut: a prop gates stand in, or the piece of a wall, the
/// last of which along a line is cut to fit.
pub fn cut_ever(content: &Content, prop: PropId) -> bool {
    prop.get(content).carvable
        || content
            .table::<WallDef>()
            .rows()
            .any(|wall| wall.made_of == MadeOf::Prop(prop))
}

/// A coping along the top of a wall: the ledge of a footing, the stones along a parapet.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct WallCap {
    /// What the coping is made of.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub material: MaterialId,
    /// How high the coping is.
    pub thick: Meters,
    /// How far it stands out from the wall's faces.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a depth"))]
    pub proud: Meters,
}

/// Beams standing out of a wall's face, as a timber frame does. A gable under a roof is framed
/// with it too, and a wall drawn along a line in an area is built without it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct WallFrame {
    /// What the beams are made of.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub material: MaterialId,
    /// How wide each beam is.
    pub beam: Meters,
    /// How far the beams stand out from the wall's face.
    pub proud: Meters,
    /// How far apart two upright posts stand at the most.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a distance between posts"))]
    #[schemars(transform = SchemaMark::Start.with(2.0))]
    pub posts: Meters,
    /// Whether a beam runs along the wall's foot and head.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub rails: bool,
    /// Whether a slanting beam runs from each end post up to the head.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub braces: bool,
}

impl WallDef {
    /// Whether the engine builds it of a material, as it does a building's, rather than standing
    /// pieces of a prop along it.
    pub fn is_built(&self) -> bool {
        matches!(self.made_of, MadeOf::Material(_))
    }
}

impl ContentFile for WallDef {
    const TABLE: &'static str = "wall";
    const BASED: bool = true;
    const DEFAULTED: bool = true;
    const ROW_ALONE: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.range("/height", self.height.0, 0.05, HIGHEST_WALL.0, "m high");
        cx.range(
            "/thick",
            self.thick.0,
            THINNEST_WALL.0,
            THICKEST_WALL.0,
            "m thick",
        );
        let misplaced = match self.made_of {
            MadeOf::Material(_) => [
                ("/apart", self.apart.is_some(), "pieces stand apart"),
                ("/post", self.post.is_some(), "a post stands between pieces"),
            ],
            MadeOf::Prop(_) => [
                ("/cap", self.cap.is_some(), "a coping lies"),
                ("/frame", self.frame.is_some(), "a timber frame stands"),
            ],
        };
        for (pointer, _, what) in misplaced.into_iter().filter(|(_, stated, _)| *stated) {
            let (of, other) = match self.made_of {
                MadeOf::Material(_) => ("a prop", "a material"),
                MadeOf::Prop(_) => ("a material", "a prop"),
            };
            cx.error(
                pointer,
                "not of this wall",
                format!("a wall made of {other}"),
                format!("none here: {what} on a wall made of {of}"),
            );
        }
        if let Some(apart) = self.apart {
            check_spacing("/apart", apart, cx);
        }
        if let Some(cap) = &self.cap {
            cx.range("/cap/thick", cap.thick.0, 0.01, 2.0, "m high");
            cx.range("/cap/proud", cap.proud.0, 0.0, 2.0, "m out of the faces");
        }
        if let Some(frame) = &self.frame {
            cx.range(
                "/frame/beam",
                frame.beam.0,
                0.02,
                self.height.0 / 2.0,
                "m across, no more than half the wall's height,",
            );
            cx.range("/frame/proud", frame.proud.0, 0.0, 1.0, "m out of the face");
            cx.at_least(
                "/frame/posts",
                frame.posts.0,
                frame.beam.0 * 2.0,
                "m between posts, at least two beams,",
            );
        }
    }
}

/// Ground levelled inside an outline, or a slab over it: a terrace, a pier, a house's floor.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloorDef {
    /// What it is made of: a terrain laid on the ground it levels, or a material for a slab over
    /// what lies there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the ground, levelled as it is painted"))]
    pub made_of: Option<FloorMadeOf>,
    /// How thick a slab is.
    pub thick: Meters,
    /// The terrain laid on the ground under a slab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Ground under it")]
    #[schemars(transform = SchemaMark::Blank.with("the ground as it is painted"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub ground: Option<TerrainId>,
    /// The posts a slab stands on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub posts: Option<Posts>,
    /// The wall built from its edge down to lower ground.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("an open edge"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub edge: Option<WallId>,
    /// What stands on its rim wherever the drop is too high to step down.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(title = "Along the edge")]
    #[schemars(transform = SchemaMark::Blank.with("a bare rim"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub along: Vec<Along>,
    /// How far out from it the ground it levels comes back to the ground as it lay.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    #[schemars(title = "Slope back to the ground")]
    #[schemars(transform = SchemaMark::Blank.with("cut sheer"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(2.0))]
    pub skirt: Meters,
}

/// The posts something stands on, one at each corner and more along each side.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Posts {
    /// What the posts are made of.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub material: MaterialId,
    /// How thick each post is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a thickness"))]
    #[schemars(transform = SchemaMark::Start.with(0.2))]
    pub thick: Meters,
    /// How far apart two posts stand at the most.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a distance between posts"))]
    #[schemars(transform = SchemaMark::Start.with(3.0))]
    pub apart: Meters,
}

impl Posts {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/thick"),
            self.thick.0,
            0.02,
            4.0,
            "m across",
        );
        check_spacing(&format!("{pointer}/apart"), self.apart, cx);
    }
}

/// One row of what stands along a way or on a floor's rim: a parapet, a kerb, lamp posts.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Along {
    /// The wall that runs all along it, or the prop stood over and over.
    pub stands: StandsAlong,
    /// How far apart the props stand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("a wall runs on"))]
    pub apart: Option<Meters>,
}

/// Holds each of `along`, written at `pointer`, to its rules.
pub fn check_along(pointer: &str, along: &[Along], cx: &mut RowCheck) {
    for (index, along) in along.iter().enumerate() {
        let at = format!("{pointer}/{index}/apart");
        match (along.stands, along.apart) {
            (StandsAlong::Prop(_), None) => {
                cx.gap(
                    at,
                    "props with nothing between them",
                    "how far apart they stand",
                );
            }
            (StandsAlong::Prop(_), Some(apart)) => check_spacing(&at, apart, cx),
            (StandsAlong::Wall(_), Some(apart)) => cx.error(
                at,
                "a wall with gaps",
                format!("{} m apart", apart.0),
                "nothing: a wall runs on without a gap",
            ),
            (StandsAlong::Wall(_), None) => {}
        }
    }
}

impl FloorDef {
    /// Whether it lies over the ground rather than being the ground levelled.
    pub fn is_slab(&self) -> bool {
        matches!(self.made_of, Some(FloorMadeOf::Material(_)))
    }

    /// The terrain the ground under it is laid with on the ground's storey.
    pub fn terrain(&self) -> Option<TerrainId> {
        match self.made_of {
            Some(FloorMadeOf::Terrain(terrain)) => Some(terrain),
            Some(FloorMadeOf::Material(_)) => self.ground,
            None => None,
        }
    }

    /// How deep it is: nothing for the ground itself.
    pub fn depth(&self) -> Meters {
        if self.is_slab() {
            self.thick
        } else {
            Meters(0.0)
        }
    }
}

impl ContentFile for FloorDef {
    const TABLE: &'static str = "floor";
    const BASED: bool = true;
    const DEFAULTED: bool = true;
    const ROW_ALONE: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.range("/thick", self.thick.0, 0.01, 2.0, "m deep");
        let of_a_slab = [
            ("/ground", self.ground.is_some(), "ground under it"),
            ("/posts", self.posts.is_some(), "posts"),
        ];
        for (pointer, _, what) in of_a_slab
            .into_iter()
            .filter(|(_, stated, _)| *stated && !self.is_slab())
        {
            cx.error(
                pointer,
                "not of this floor",
                "a floor that is the ground itself",
                format!("none here: only a slab has {what}"),
            );
        }
        if let Some(posts) = &self.posts {
            posts.check("/posts", cx);
        }
        cx.range(
            "/skirt",
            self.skirt.0,
            0.0,
            GROUNDWORK_REACH.0,
            "m out from its edge",
        );
        check_along("/along", &self.along, cx);
    }
}

/// The steps of a way or a building: a stair the engine builds, or lengths of a ladder, a rope or
/// a vine, one over the other.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct StepsOf {
    /// What they are made of: a material the engine builds steps in, or a prop stood one length
    /// over the other.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("something to be made of"))]
    pub made_of: MadeOf,
    /// How high each step is, of steps made of a material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("lengths of a prop have none"))]
    pub rise: Option<Meters>,
    /// How deep each step is, of steps made of a material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("lengths of a prop have none"))]
    pub going: Option<Meters>,
    /// How far up it is from one length of a prop to the next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("as high as the prop"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    pub apart: Option<Meters>,
    /// How wide they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("as wide as the way"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    pub width: Option<Meters>,
    /// How they are climbed, as a ladder is, doing nothing else until one steps off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("walked, as stairs are"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub climbed: Option<Climbed>,
}

/// How steps are climbed rather than walked.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(inline)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Climbed {
    /// The move a body makes over and over on them.
    #[serde(rename = "move")]
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub cue: MoveName,
    /// The share of their pace a climber keeps.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Start.with(0.5))]
    pub pace: f32,
}

impl StepsOf {
    /// How many treads steps of `rise` and `going` take up a rise of `height`, and how far
    /// they run to do it: one riser more than treads, none of them higher than `rise`.
    pub fn flight_of(rise: Meters, going: Meters, height: f64) -> (u32, f64) {
        let risers = (height / rise.0 - 1e-6).ceil().max(1.0) as u32;
        let treads = risers.saturating_sub(1).max(1);
        (treads, f64::from(treads) * going.0)
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match self.made_of {
            MadeOf::Material(_) => {
                for (field, value, how) in
                    [("rise", self.rise, "high"), ("going", self.going, "deep")]
                {
                    if value.is_none() {
                        cx.gap(
                            format!("{pointer}/{field}"),
                            "steps of a material without it",
                            format!("how {how} a step is"),
                        );
                    }
                }
                if self.apart.is_some() {
                    cx.error(
                        format!("{pointer}/apart"),
                        "not of these steps",
                        "steps made of a material",
                        "none here: only lengths of a prop stand apart",
                    );
                }
            }
            MadeOf::Prop(_) => {
                for (field, stated) in [
                    ("rise", self.rise.is_some()),
                    ("going", self.going.is_some()),
                ] {
                    if stated {
                        cx.error(
                            format!("{pointer}/{field}"),
                            "not of these steps",
                            "lengths of a prop",
                            "none here: only steps made of a material have one",
                        );
                    }
                }
            }
        }
        if let Some(rise) = self.rise {
            cx.range(format!("{pointer}/rise"), rise.0, 0.02, 1.0, "m up a step");
        }
        if let Some(going) = self.going {
            cx.range(
                format!("{pointer}/going"),
                going.0,
                0.05,
                4.0,
                "m deep a step",
            );
        }
        if let Some(apart) = self.apart {
            check_spacing(&format!("{pointer}/apart"), apart, cx);
        }
        if let Some(width) = self.width {
            cx.range(format!("{pointer}/width"), width.0, 0.2, 64.0, "m across");
        }
        if let Some(climbed) = &self.climbed {
            cx.above_up_to(
                format!("{pointer}/climbed/pace"),
                climbed.pace,
                0.0,
                1.0,
                "of one's pace",
            );
        }
    }

    /// Holds what the steps name in `content` to what some body and a model can do.
    pub fn check_made(&self, content: &Content, pointer: &str, cx: &mut RowCheck) {
        if let MadeOf::Prop(piece) = self.made_of {
            check_piece(content, piece, &format!("{pointer}/made_of"), cx);
        }
        if let Some(climbed) = &self.climbed
            && let Some(problem) = Declared::problem(content, &(&climbed.cue).into())
        {
            cx.problem(format!("{pointer}/climbed/move"), problem);
        }
    }
}

/// Every wall and every wall's gate, post and length is a prop with a model.
fn check_pieces(loading: &mut Loading) {
    let content = loading.content();
    for (id, wall) in loading.rows::<WallDef>(&content) {
        let mut check = RowCheck::default();
        if let MadeOf::Prop(piece) = wall.made_of {
            check_piece(&content, piece, "/made_of", &mut check);
        }
        loading.row_errors(id, check);
    }
}

/// A prop stood over and over is as long and as high as its model, so it has one.
fn check_piece(content: &Content, piece: PropId, pointer: &str, cx: &mut RowCheck) {
    if piece.get(content).model.is_none() {
        cx.error(
            pointer,
            "a piece with no model",
            piece.path(content),
            "a prop with a model",
        );
    }
}

/// Every way's and every building's steps are climbed with a move some body plays.
fn check_climbed(loading: &mut Loading) {
    let content = loading.content();
    for (id, way) in loading.rows::<WayDef>(&content) {
        if let Some(steps) = &way.steps {
            let mut check = RowCheck::default();
            steps.check_made(&content, "/steps", &mut check);
            loading.row_errors(id, check);
        }
    }
    for (id, building) in loading.rows::<BuildingDef>(&content) {
        if let Some(stairs) = &building.stairs {
            let mut check = RowCheck::default();
            stairs.check_made(&content, "/stairs", &mut check);
            loading.row_errors(id, check);
        }
    }
}

/// A roof over a building: its shape, how far it hangs over the walls, what covers it, the
/// boards along its edges, and the wall its gables are built as.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Roof {
    /// How the roof rises over the walls.
    pub shape: RoofShape,
    /// How high it rises over the walls. A flat roof has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("it lies flat"))]
    pub height: Option<Meters>,
    /// The widest ground one ridge spans.
    ///
    /// A second is set beside it over wider ground.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("one row of roof, however wide"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(8.0))]
    pub span: Option<Meters>,
    /// How far it hangs out past the walls at the foot of its slopes.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub eaves: Meters,
    /// How far it hangs out past the gables.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub verge: Meters,
    /// What it is covered with: rows of tiles in a material rolled as tiles, else a sheet.
    pub material: MaterialId,
    /// How thick a sheet is.
    pub thick: Meters,
    /// How the foot of its slopes lies flatter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("straight slopes"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub flare: Option<RoofFlare>,
    /// The timber it lies on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no boards"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub trim: Option<RoofTrim>,
    /// The wall that fills its gables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the wall below goes on up"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub gable: Option<WallId>,
}

/// The shape of a roof, worked out from the rooms it lies over.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoofShape {
    /// Two slopes meeting at a ridge, with a wall under each end.
    Gable,
    /// A slope on every side, meeting at the top.
    Hip,
    /// One slope over the whole roof, one side higher than the other.
    LeanTo,
    /// A level roof.
    Flat,
}

/// The foot of a roof lying flatter than the rest of it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(inline)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct RoofFlare {
    /// How much of the foot of each slope lies flatter, measured level.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a width"))]
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    pub over: Meters,
    /// How much flatter than the roof the slope is at its very edge.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("an angle"))]
    #[schemars(transform = SchemaMark::Start.with(20.0))]
    pub flatter: Degrees,
}

/// The timber of a roof: the boards closing its edges and the beams it lies on.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(inline)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct RoofTrim {
    /// What the timber is made of.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub material: MaterialId,
    /// How wide the boards closing the roof's edges are.
    pub board: Meters,
    /// How far apart the beams whose ends show under the gables lie, up each slope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no beam ends"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    pub purlins: Option<Meters>,
}

/// The steepest a roof is built: over ground too narrow to lift it to its height that steeply,
/// it rises less.
pub const STEEPEST_ROOF: Degrees = Degrees(75.0);
/// The least and the most a roof that rises may be set to rise.
pub const LOWEST_ROOF: Meters = Meters(0.1);
pub const HIGHEST_ROOF: Meters = Meters(32.0);

impl Roof {
    /// Every material the roof is drawn in.
    pub fn materials(&self) -> impl Iterator<Item = MaterialId> + use<> {
        [Some(self.material), self.trim.map(|trim| trim.material)]
            .into_iter()
            .flatten()
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match (self.shape, self.height) {
            (RoofShape::Flat, Some(height)) => cx.error(
                format!("{pointer}/height"),
                "a height for a roof that lies flat",
                format!("{} m", height.0),
                "a roof that rises, or no height",
            ),
            (RoofShape::Flat, None) => {}
            (_, None) => cx.gap(
                format!("{pointer}/height"),
                "a roof that rises",
                "how high it rises",
            ),
            (_, Some(height)) => cx.range(
                format!("{pointer}/height"),
                height.0,
                LOWEST_ROOF.0,
                HIGHEST_ROOF.0,
                "m over the walls",
            ),
        }
        if let Some(span) = self.span {
            if self.shape == RoofShape::Gable {
                cx.range(
                    format!("{pointer}/span"),
                    span.0,
                    2.0,
                    64.0,
                    "m across under one ridge",
                );
            } else {
                cx.error(
                    format!("{pointer}/span"),
                    "not of this roof",
                    "a roof with no ridge between gables",
                    "none here: only a gable has a span",
                );
            }
        }
        cx.range(
            format!("{pointer}/eaves"),
            self.eaves.0,
            0.0,
            4.0,
            "m over the walls",
        );
        cx.range(
            format!("{pointer}/verge"),
            self.verge.0,
            0.0,
            4.0,
            "m past the gables",
        );
        cx.range(
            format!("{pointer}/thick"),
            self.thick.0,
            0.01,
            2.0,
            "m deep",
        );
        if let Some(flare) = &self.flare {
            cx.range(
                format!("{pointer}/flare/over"),
                flare.over.0,
                0.05,
                8.0,
                "m",
            );
            cx.range(
                format!("{pointer}/flare/flatter"),
                flare.flatter.0,
                0.0,
                STEEPEST_ROOF.0,
                "° flatter than the roof",
            );
        }
        if let Some(trim) = &self.trim {
            cx.range(
                format!("{pointer}/trim/board"),
                trim.board.0,
                0.01,
                2.0,
                "m deep",
            );
            if let Some(purlins) = trim.purlins {
                cx.range(
                    format!("{pointer}/trim/purlins"),
                    purlins.0,
                    trim.board.0 * 2.0,
                    16.0,
                    "m between beams, at least two boards,",
                );
            }
        }
    }
}

fn check_spacing(pointer: &str, apart: Meters, cx: &mut RowCheck) {
    cx.range(
        pointer,
        apart.0,
        CLOSEST_SPACING.0,
        FARTHEST_SPACING.0,
        "m apart",
    );
}

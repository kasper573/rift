//! What a game builds from: walls, floors, roofs and climbs as files of their own, each saying
//! what it is made of and how it is shaped, and the styles that put them together into
//! buildings. The engine builds the meshes from them, so a house needs no model of its own, and
//! a wall or a floor is laid on an area as a line or an outline.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use std::collections::BTreeSet;

use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, ContentRegistry, LoadStep, Loading,
    NamedContent, Nearby, RowCheck, serial,
};
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::actor::skeleton::{Declared, MoveName};
use crate::systems::area::prop::PropId;
use crate::systems::area::prop_material::PropMaterialId;
use crate::systems::area::terrain::{SurfaceId, TerrainId};

pub mod building;
mod canopy;
mod climb;
mod floor;
mod frame;
pub mod laid;
pub mod mesh;
mod outline;
pub mod pieces;
mod roof;
mod rooms;
mod run;
mod storey;

pub use building::{
    Building, BuildingFlight, BuildingOpening, BuildingRoom, BuildingStorey, BuildingStyleDef,
    BuildingStyleId, BuiltKey, BuiltPiece, BuiltShape, FlightHeading, Indoors, Lattice,
    SpacedOpenings, StoodBuilding, StoreySight, TimedDoor,
};
pub use canopy::Roof;
pub use climb::{Climb, LaidClimb, clear_of_wall, lead as climb_lead};
pub use floor::Floor;
pub use laid::{LaidFault, LaidOn, LaidProp, LaidShape, LaidWork};
pub use mesh::{BuiltModel, BuiltPart};
pub use pieces::BuiltPieces;
pub use run::{WallGap, WallRun};

pub type WallId = ContentId<WallDef>;
pub type FloorId = ContentId<FloorDef>;
pub type RoofId = ContentId<RoofDef>;
pub type ClimbId = ContentId<ClimbDef>;

pub fn content(registry: &mut ContentRegistry) {
    registry
        .file::<WallDef>()
        .named::<WallDef>()
        .file::<FloorDef>()
        .named::<FloorDef>()
        .file::<RoofDef>()
        .named::<RoofDef>()
        .file::<ClimbDef>()
        .named::<ClimbDef>()
        .file::<BuildingStyleDef>()
        .named::<BuildingStyleDef>()
        .hook(LoadStep::Across, building::check_styles)
        .hook(LoadStep::Across, check_climbs);
}

/// The moves `climbs` have a body make over and over for as long as it is on one that is
/// climbed, where any other move is made once and lands.
pub fn climbed_moves<'a>(climbs: impl IntoIterator<Item = &'a ClimbDef>) -> BTreeSet<MoveName> {
    climbs
        .into_iter()
        .filter_map(|climb| match &climb.gait {
            ClimbGait::Climbed { cue, .. } => Some(cue.clone()),
            ClimbGait::Walked => None,
        })
        .collect()
}

/// Every climb that is climbed is gone up with a move some skeleton declares.
fn check_climbs(loading: &mut Loading) {
    let content = loading.content();
    let declared = content.built::<Declared>();
    for (id, climb) in loading.rows::<ClimbDef>(&content) {
        if let ClimbGait::Climbed { cue, .. } = &climb.gait
            && !declared.moves.contains(cue)
        {
            loading.row_error(
                id,
                "/gait/cue",
                ContentProblem::new(
                    "undeclared move",
                    cue.as_str(),
                    "a move some skeleton's set declares",
                ),
            );
        }
    }
}

/// The highest storey anything is laid on: an area's storeys are counted in a byte.
pub const HIGHEST_STOREY: Storey = Storey(u8::MAX);

/// The thinnest and the thickest a wall may be.
pub const THINNEST_WALL: Meters = Meters(0.05);
pub const THICKEST_WALL: Meters = Meters(4.0);
/// The highest a wall may stand.
pub const HIGHEST_WALL: Meters = Meters(32.0);
/// The finest and the coarsest a picture may repeat over what is built.
pub const FINEST_TILE: Meters = Meters(0.05);
pub const COARSEST_TILE: Meters = Meters(64.0);

/// The closest and the farthest apart the pieces of a wall, the props along an edge and the
/// posts under a floor stand.
pub const CLOSEST_SPACING: Meters = Meters(0.1);
pub const FARTHEST_SPACING: Meters = Meters(256.0);

/// A wall an area or a building stands: how high and thick it is, what it looks like, and what
/// it stops.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallDef {
    pub name: String,
    pub height: Meters,
    pub thick: Meters,
    pub look: WallLook,
    #[schemars(extend("default" = WallStops::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub stops: WallStops,
    /// The prop it stands where a way passes through it. It just opens there without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<PropId>,
    #[schemars(extend("default" = WallCrest::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub top: WallCrest,
}

/// What a wall stops: a kerb nobody, a fence everyone on foot, a house wall everything.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallStops {
    Nobody,
    OnFoot,
    #[default]
    Everything,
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

/// What a wall looks like.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WallLook {
    Faced(FacedWall),
    Pieces(WallPieces),
}

/// Faces the engine builds and draws in a material, its picture repeating every `tile`: under a
/// coping along its top with a `cap`, and behind beams standing proud of it with a `frame`. A
/// wall standing along a line in an area is built without its frame.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FacedWall {
    pub material: PropMaterialId,
    pub tile: Meters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<WallCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<WallFrame>,
}

/// A model repeated along the wall's line, one every `every`, its length along its own x and
/// the last cut to fit, with a `post` at each corner and end: a fence, a drystone wall.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallPieces {
    pub piece: PropId,
    pub every: Meters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<PropId>,
}

/// Whether the model of `prop` is ever cut: a prop gates stand in, or the piece of a wall kind,
/// the last of which along a run is cut to fit.
pub fn cut_ever(content: &Content, prop: PropId) -> bool {
    prop.get(content).carvable
        || content
            .table::<WallDef>()
            .rows()
            .any(|wall| matches!(&wall.look, WallLook::Pieces(pieces) if pieces.piece == prop))
}

/// A coping along the top of a wall, `thick` high and standing `proud` of its faces: the ledge
/// of a footing, the stones along a parapet.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallCap {
    pub material: PropMaterialId,
    pub tile: Meters,
    pub thick: Meters,
    pub proud: Meters,
}

/// Beams standing `proud` of a wall's outer face, each `beam` across, as a timber frame does: a
/// post at each of its corners and ends and between them no farther apart than `posts`, a rail
/// along its foot and its head when it has `rails`, and a brace from each end post up to the
/// head when it `braces`. A gable under a roof is framed with it too: a beam under each slope,
/// a post under the ridge and a collar across.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallFrame {
    pub material: PropMaterialId,
    pub tile: Meters,
    pub beam: Meters,
    pub proud: Meters,
    pub posts: Meters,
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub rails: bool,
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub braces: bool,
}

impl WallLook {
    /// Every material the wall is drawn in.
    pub fn materials(&self) -> impl Iterator<Item = PropMaterialId> + use<> {
        let faced = self.faced();
        [
            faced.map(|faced| faced.material),
            faced.and_then(|faced| faced.cap.map(|cap| cap.material)),
            faced.and_then(|faced| faced.frame.map(|frame| frame.material)),
        ]
        .into_iter()
        .flatten()
    }

    /// The faces the engine builds of it: none for a wall of pieces.
    pub fn faced(&self) -> Option<&FacedWall> {
        match self {
            WallLook::Faced(faced) => Some(faced),
            WallLook::Pieces(_) => None,
        }
    }
}

impl ContentFile for WallDef {
    const TABLE: &'static str = "wall";

    fn fresh(near: &Nearby) -> Result<WallDef, String> {
        Ok(WallDef {
            name: near.name(),
            height: Meters(3.0),
            thick: Meters(0.3),
            look: WallLook::Faced(FacedWall {
                material: near.file()?,
                tile: Meters(2.0),
                cap: None,
                frame: None,
            }),
            stops: WallStops::default(),
            gate: None,
            top: WallCrest::default(),
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        cx.range("/height", self.height.0, 0.05, HIGHEST_WALL.0, "m high");
        cx.range(
            "/thick",
            self.thick.0,
            THINNEST_WALL.0,
            THICKEST_WALL.0,
            "m thick",
        );
        let FacedWall {
            tile, cap, frame, ..
        } = match &self.look {
            WallLook::Faced(faced) => faced,
            WallLook::Pieces(pieces) => {
                check_spacing("/look/every", pieces.every, cx);
                return;
            }
        };
        check_tile("/look/tile", *tile, cx);
        if let Some(cap) = cap {
            check_tile("/look/cap/tile", cap.tile, cx);
            cx.range("/look/cap/thick", cap.thick.0, 0.01, 2.0, "m high");
            cx.range(
                "/look/cap/proud",
                cap.proud.0,
                0.0,
                2.0,
                "m out of the faces",
            );
        }
        if let Some(frame) = frame {
            check_tile("/look/frame/tile", frame.tile, cx);
            cx.range(
                "/look/frame/beam",
                frame.beam.0,
                0.02,
                self.height.0 / 2.0,
                "m across, no more than half the wall's height,",
            );
            cx.range(
                "/look/frame/proud",
                frame.proud.0,
                0.0,
                1.0,
                "m out of the face",
            );
            cx.at_least(
                "/look/frame/posts",
                frame.posts.0,
                frame.beam.0 * 2.0,
                "m between posts, at least two beams,",
            );
        }
    }
}

impl NamedContent for WallDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// A floor laid on an area or in a building: what it looks like, what stands along its edge
/// where the ground beside it lies lower, and how the ground it levels comes back to the ground
/// as it lay.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloorDef {
    pub name: String,
    pub look: FloorLook,
    /// What holds its edge. The edge hangs free without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<FloorEdge>,
    /// How far out from it the ground it levels comes back to the ground as it lay, where that
    /// lay higher. The ground is cut sheer at its edge without.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub skirt: Meters,
}

/// What a floor looks like.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FloorLook {
    /// The ground itself, levelled and laid with a terrain: a terrace, a market place, the
    /// earth floor of a barn. Without a terrain it keeps what is painted on the ground it
    /// levels: a terrace whose lanes and worn patches are painted on it.
    Ground {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terrain: Option<TerrainId>,
    },
    /// A slab `thick` deep, drawn in a material above and below, its picture repeating every
    /// `tile`, sounding underfoot as `surface` does. Laid on an area it stands over whatever
    /// lies under it, on its `posts` where it has any: a pier, a deck. On the ground's storey
    /// the ground under it is laid with `ground`, so nothing that terrain doesn't grow comes up
    /// through it, or left as it is where it names none.
    Slab {
        material: PropMaterialId,
        tile: Meters,
        thick: Meters,
        surface: SurfaceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        posts: Option<FloorPosts>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ground: Option<TerrainId>,
    },
}

/// The posts a slab stands on, each `thick` across and reaching down to the ground, one under
/// each corner of the slab and along its edges no farther apart than `every`.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloorPosts {
    pub material: PropMaterialId,
    pub tile: Meters,
    pub thick: Meters,
    pub every: Meters,
}

/// What holds the edge of a floor wherever the ground beside it lies lower: a `wall` built down
/// from the edge to that ground, as deep as the drop is at each point, and what stands `along`
/// the edge where the drop is too high to step down.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloorEdge {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall: Option<WallId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub along: Vec<Alongside>,
}

/// What stands along a line: a wall, or a prop every so many metres.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Alongside {
    /// A wall all along it: a parapet, a kerb, a fence.
    Wall { wall: WallId },
    /// A prop every `every` along it, the first half as far from its start: bollards, lamp posts.
    Props { prop: PropId, every: Meters },
}

impl Alongside {
    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        if let Alongside::Props { every, .. } = self {
            check_spacing(&format!("{pointer}/every"), *every, cx);
        }
    }
}

/// Holds each of `along`, written at `pointer`, to its rules.
pub fn check_along(pointer: &str, along: &[Alongside], cx: &mut RowCheck) {
    for (index, along) in along.iter().enumerate() {
        along.check(&format!("{pointer}/{index}"), cx);
    }
}

impl FloorLook {
    /// The material the floor is drawn in: none for the ground itself.
    pub fn material(&self) -> Option<PropMaterialId> {
        match self {
            FloorLook::Slab { material, .. } => Some(*material),
            FloorLook::Ground { .. } => None,
        }
    }

    /// The terrain the ground under the floor is laid with on the ground's storey.
    pub fn ground(&self) -> Option<TerrainId> {
        match self {
            FloorLook::Ground { terrain } => *terrain,
            FloorLook::Slab { ground, .. } => *ground,
        }
    }

    /// How deep the floor is: nothing for the ground itself.
    pub fn thick(&self) -> Meters {
        match self {
            FloorLook::Slab { thick, .. } => *thick,
            FloorLook::Ground { .. } => Meters(0.0),
        }
    }
}

impl FloorDef {
    /// The wall built down from its edge.
    pub fn edge_wall(&self) -> Option<WallId> {
        self.edge.as_ref()?.wall
    }
}

impl ContentFile for FloorDef {
    const TABLE: &'static str = "floor";

    fn fresh(near: &Nearby) -> Result<FloorDef, String> {
        Ok(FloorDef {
            name: near.name(),
            look: FloorLook::Slab {
                material: near.file()?,
                tile: Meters(2.0),
                thick: Meters(0.2),
                surface: near.file()?,
                posts: None,
                ground: None,
            },
            edge: None,
            skirt: Meters(0.0),
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        if let FloorLook::Slab {
            tile, thick, posts, ..
        } = &self.look
        {
            check_tile("/look/tile", *tile, cx);
            cx.range("/look/thick", thick.0, 0.01, 2.0, "m deep");
            if let Some(posts) = posts {
                check_tile("/look/posts/tile", posts.tile, cx);
                cx.range("/look/posts/thick", posts.thick.0, 0.02, 4.0, "m across");
                check_spacing("/look/posts/every", posts.every, cx);
            }
        }
        cx.range(
            "/skirt",
            self.skirt.0,
            0.0,
            crate::core::ground::GROUNDWORK_REACH.0,
            "m out from its edge",
        );
        if let Some(edge) = &self.edge {
            check_along("/edge/along", &edge.along, cx);
            if edge.wall.is_none() && edge.along.is_empty() {
                cx.error(
                    "/edge",
                    "an edge held by nothing",
                    "neither a wall nor anything along it",
                    "a wall built down from the edge, something standing along it, or no edge",
                );
            }
        }
    }
}

impl NamedContent for FloorDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// A way up: what it is to go up it and what it looks like.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClimbDef {
    pub name: String,
    pub gait: ClimbGait,
    pub look: ClimbLook,
}

/// How a climb is gone up.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClimbGait {
    /// Walked, as stairs are: whoever is on it does as they would on a floor, at their pace
    /// over the ground.
    Walked,
    /// Climbed, as a ladder, a rope and a vine are: whoever is on it makes its `cue` over and
    /// over and does nothing else until they step off, keeping `pace`, a share of their pace,
    /// along its rise, and nobody takes it mounted.
    Climbed { cue: MoveName, pace: f32 },
}

/// What a climb looks like.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClimbLook {
    /// Steps built in a material, its picture repeating every `tile`, each rising `rise` and
    /// `going` deep, `width` across where nothing else says how wide.
    Steps {
        material: PropMaterialId,
        tile: Meters,
        rise: Meters,
        going: Meters,
        width: Meters,
    },
    /// A model stood one over the other every `every` it rises, `width` across: the lengths of
    /// a ladder, a rope, a vine.
    Pieces {
        piece: PropId,
        every: Meters,
        width: Meters,
    },
}

impl ClimbDef {
    /// Whether it is walked, as a floor is.
    pub fn walked(&self) -> bool {
        self.gait == ClimbGait::Walked
    }

    /// The share of one's pace kept along its rise where it is climbed, none where it is walked.
    pub fn climbed_pace(&self) -> Option<f32> {
        match self.gait {
            ClimbGait::Walked => None,
            ClimbGait::Climbed { pace, .. } => Some(pace),
        }
    }

    /// How wide it is.
    pub fn width(&self) -> Meters {
        match self.look {
            ClimbLook::Steps { width, .. } | ClimbLook::Pieces { width, .. } => width,
        }
    }

    /// How many treads steps of `rise` and `going` take up a rise of `height`, and how far
    /// they run to do it: one riser more than treads, none of them higher than `rise`.
    pub fn flight_of(rise: Meters, going: Meters, height: f64) -> (u32, f64) {
        let risers = (height / rise.0 - 1e-6).ceil().max(1.0) as u32;
        let treads = risers.saturating_sub(1).max(1);
        (treads, f64::from(treads) * going.0)
    }
}

impl ContentFile for ClimbDef {
    const TABLE: &'static str = "climb";

    fn fresh(near: &Nearby) -> Result<ClimbDef, String> {
        Ok(ClimbDef {
            name: near.name(),
            gait: ClimbGait::Walked,
            look: ClimbLook::Steps {
                material: near.file()?,
                tile: Meters(2.0),
                rise: Meters(0.18),
                going: Meters(0.3),
                width: Meters(1.2),
            },
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        if let ClimbGait::Climbed { pace, .. } = self.gait {
            cx.above_up_to("/gait/pace", pace, 0.0, 1.0, "of one's pace");
        }
        match &self.look {
            ClimbLook::Steps {
                tile, rise, going, ..
            } => {
                check_tile("/look/tile", *tile, cx);
                cx.range("/look/rise", rise.0, 0.02, 1.0, "m up a step");
                cx.range("/look/going", going.0, 0.05, 4.0, "m deep a step");
            }
            ClimbLook::Pieces { every, .. } => check_spacing("/look/every", *every, cx),
        }
        cx.range("/look/width", self.width().0, 0.2, 64.0, "m across");
    }
}

impl NamedContent for ClimbDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// A roof over an outline: its shape, how far it hangs over the walls under its `eaves` and
/// past its gables' at its `verge`, what covers it, the boards along its edges, and the wall
/// its gables are built as.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoofDef {
    pub name: String,
    pub shape: RoofShape,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub eaves: Meters,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub verge: Meters,
    pub cover: RoofCover,
    /// How its foot kicks out. Its slopes run straight to the eaves without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flare: Option<RoofFlare>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim: Option<RoofTrim>,
    /// The wall under each end of its ridge, as thick and framed as that wall is. The wall of
    /// the storey under it carries on up without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gable: Option<WallId>,
    /// What it stands on, laid by itself, where no wall runs under its edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posts: Option<RoofPosts>,
}

/// The posts a roof laid by itself stands on wherever no wall runs under its edge, each `thick`
/// across, one under each corner and along its edges no farther apart than `every`, its eaves
/// resting `height` over the ground unless the roof says otherwise.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoofPosts {
    pub material: PropMaterialId,
    pub tile: Meters,
    pub thick: Meters,
    pub every: Meters,
    pub height: Meters,
}

/// The shape of a roof, worked out from the outline it lies over. One that rises does so by
/// its `height` over the widest part of the building's top storey, and as steeply over the rest
/// of the building, so the height sets how steep the roof is.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoofShape {
    /// Two slopes meeting at a ridge `height` over the walls, a gable wall under each end of
    /// it. Ground wider than `span` is roofed in rows side by side, each under a ridge of its
    /// own with a valley between it and the next; one ridge over ground however wide without.
    Gable {
        height: Meters,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        span: Option<Meters>,
    },
    /// A slope on every side, meeting `height` over the walls.
    Hip {
        height: Meters,
    },
    /// One slope over all of the outline, its high side `height` over its low one.
    MonoPitch {
        height: Meters,
    },
    Flat,
}

impl RoofShape {
    /// How high the roof rises, none for one that lies flat.
    pub fn height(self) -> Option<Meters> {
        match self {
            RoofShape::Gable { height, .. }
            | RoofShape::Hip { height }
            | RoofShape::MonoPitch { height } => Some(height),
            RoofShape::Flat => None,
        }
    }
}

/// What covers a roof.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoofCover {
    /// Flat faces `thick` deep in a material, its picture repeating every `tile`: thatch, lead,
    /// boards.
    Sheet {
        material: PropMaterialId,
        tile: Meters,
        thick: Meters,
    },
    /// Rows of tiles running down the slope, each row rounded and standing `proud` of the roof,
    /// every course lapping over the one below. The material's picture repeats every `tile` and
    /// shows `rolls` rows across and `courses` courses down, which the tiles are built to.
    Rolls {
        material: PropMaterialId,
        tile: Meters,
        rolls: u32,
        courses: u32,
        proud: Meters,
    },
}

impl RoofCover {
    pub fn material(&self) -> PropMaterialId {
        match self {
            RoofCover::Sheet { material, .. } | RoofCover::Rolls { material, .. } => *material,
        }
    }
}

/// The foot of a roof kicking out: the lowest `over` of each slope, measured level, eases from
/// `flatter` than the roof by so much to as steep as the roof is.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoofFlare {
    pub over: Meters,
    pub flatter: Degrees,
}

/// The timber of a roof, in a material whose picture repeats every `tile`: the roof is `board`
/// deep, lined below, with a board closing each of its edges, and the ends of the beams it lies
/// on show under its verges, one every `purlins` up each slope, when that is given.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoofTrim {
    pub material: PropMaterialId,
    pub tile: Meters,
    pub board: Meters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purlins: Option<Meters>,
}

/// The steepest a roof is built: over ground too narrow to lift it to its height that steeply,
/// it rises less.
pub const STEEPEST_ROOF: Degrees = Degrees(75.0);
/// The least and the most a roof that rises may be set to rise.
pub const LOWEST_ROOF: Meters = Meters(0.1);
pub const HIGHEST_ROOF: Meters = Meters(32.0);

impl RoofDef {
    /// Every material the roof is drawn in.
    pub fn materials(&self) -> impl Iterator<Item = PropMaterialId> {
        let (RoofCover::Sheet { material, .. } | RoofCover::Rolls { material, .. }) = self.cover;
        [
            Some(material),
            self.trim.map(|trim| trim.material),
            self.posts.map(|posts| posts.material),
        ]
        .into_iter()
        .flatten()
    }
}

impl ContentFile for RoofDef {
    const TABLE: &'static str = "roof";

    fn fresh(near: &Nearby) -> Result<RoofDef, String> {
        Ok(RoofDef {
            name: near.name(),
            shape: RoofShape::Gable {
                height: Meters(2.5),
                span: None,
            },
            eaves: Meters(0.4),
            verge: Meters(0.2),
            cover: RoofCover::Sheet {
                material: near.file()?,
                tile: Meters(2.0),
                thick: Meters(0.1),
            },
            flare: None,
            trim: None,
            gable: None,
            posts: None,
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        if let Some(height) = self.shape.height() {
            cx.range(
                "/shape/height",
                height.0,
                LOWEST_ROOF.0,
                HIGHEST_ROOF.0,
                "m over the walls",
            );
        }
        if let RoofShape::Gable {
            span: Some(span), ..
        } = self.shape
        {
            cx.range("/shape/span", span.0, 2.0, 64.0, "m across under one ridge");
        }
        if let Some(posts) = &self.posts {
            check_tile("/posts/tile", posts.tile, cx);
            cx.range("/posts/thick", posts.thick.0, 0.02, 4.0, "m across");
            check_spacing("/posts/every", posts.every, cx);
            cx.range(
                "/posts/height",
                posts.height.0,
                LOWEST_ROOF.0,
                HIGHEST_ROOF.0,
                "m over the ground",
            );
        }
        cx.range("/eaves", self.eaves.0, 0.0, 4.0, "m over the walls");
        cx.range("/verge", self.verge.0, 0.0, 4.0, "m past the gables");
        match &self.cover {
            RoofCover::Sheet { tile, thick, .. } => {
                check_tile("/cover/tile", *tile, cx);
                cx.range("/cover/thick", thick.0, 0.01, 2.0, "m deep");
            }
            RoofCover::Rolls {
                tile,
                rolls,
                courses,
                proud,
                ..
            } => {
                check_tile("/cover/tile", *tile, cx);
                cx.range(
                    "/cover/rolls",
                    *rolls,
                    1,
                    64,
                    "rows of tiles in the picture",
                );
                cx.range("/cover/courses", *courses, 1, 64, "courses in the picture");
                cx.range(
                    "/cover/proud",
                    proud.0,
                    0.0,
                    tile.0 / f64::from((*rolls).max(1)),
                    "m, no more than a row is wide,",
                );
            }
        }
        if let Some(flare) = &self.flare {
            cx.range("/flare/over", flare.over.0, 0.05, 8.0, "m");
            cx.range(
                "/flare/flatter",
                flare.flatter.0,
                0.0,
                STEEPEST_ROOF.0,
                "° flatter than the roof",
            );
        }
        if let Some(trim) = &self.trim {
            check_tile("/trim/tile", trim.tile, cx);
            cx.range("/trim/board", trim.board.0, 0.01, 2.0, "m deep");
            if let Some(purlins) = trim.purlins {
                cx.range(
                    "/trim/purlins",
                    purlins.0,
                    trim.board.0 * 2.0,
                    16.0,
                    "m between beams, at least two boards,",
                );
            }
        }
    }
}

impl NamedContent for RoofDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

fn check_spacing(pointer: &str, every: Meters, cx: &mut RowCheck) {
    cx.range(
        pointer,
        every.0,
        CLOSEST_SPACING.0,
        FARTHEST_SPACING.0,
        "m apart",
    );
}

fn check_tile(pointer: &str, tile: Meters, cx: &mut RowCheck) {
    cx.range(
        pointer,
        tile.0,
        FINEST_TILE.0,
        COARSEST_TILE.0,
        "m between repeats",
    );
}

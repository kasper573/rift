//! What a game builds from: walls, floors and roofs as files of their own, each saying what it
//! is made of and how it is shaped, and the styles that put them together into buildings. The
//! engine builds the meshes from them, so a house needs no model of its own.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    ContentFile, ContentId, ContentRegistry, LoadStep, NamedContent, Nearby, RowCheck, serial,
};
use crate::core::units::{Degrees, Meters};
use crate::systems::area::prop_material::PropMaterialId;

pub mod building;
mod frame;
pub mod mesh;
mod outline;
pub mod pieces;
mod roof;
mod storey;

pub use building::{
    Building, BuildingOpening, BuildingRoom, BuildingStorey, BuildingStyleDef, BuildingStyleId,
    BuiltPiece, BuiltShape, Lattice, SpacedOpenings, StoodBuilding,
};
pub use mesh::{BuiltModel, BuiltPart};
pub use pieces::BuiltPieces;

pub type WallId = ContentId<WallDef>;
pub type FloorId = ContentId<FloorDef>;
pub type RoofId = ContentId<RoofDef>;

pub fn content(registry: &mut ContentRegistry) {
    registry
        .file::<WallDef>()
        .named::<WallDef>()
        .file::<FloorDef>()
        .named::<FloorDef>()
        .file::<RoofDef>()
        .named::<RoofDef>()
        .file::<BuildingStyleDef>()
        .named::<BuildingStyleDef>()
        .hook(LoadStep::Across, building::check_styles);
}

/// The thinnest and the thickest a wall may be.
pub const THINNEST_WALL: Meters = Meters(0.05);
pub const THICKEST_WALL: Meters = Meters(4.0);
/// The highest a wall may stand.
pub const HIGHEST_WALL: Meters = Meters(32.0);
/// The finest and the coarsest a picture may repeat over what is built.
pub const FINEST_TILE: Meters = Meters(0.05);
pub const COARSEST_TILE: Meters = Meters(64.0);

/// A wall a building stands: how high and thick it is, and what it looks like.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallDef {
    pub name: String,
    pub height: Meters,
    pub thick: Meters,
    pub look: WallLook,
}

/// What a wall looks like.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WallLook {
    /// Faces the engine builds and draws in a material, its picture repeating every `tile`:
    /// under a coping along its top with a `cap`, and behind beams standing proud of it with a
    /// `frame`.
    Faced {
        material: PropMaterialId,
        tile: Meters,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cap: Option<WallCap>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<WallFrame>,
    },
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
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub rails: bool,
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub braces: bool,
}

impl WallLook {
    /// Every material the wall is drawn in.
    pub fn materials(&self) -> impl Iterator<Item = PropMaterialId> {
        let WallLook::Faced {
            material,
            cap,
            frame,
            ..
        } = self;
        [
            Some(*material),
            cap.map(|cap| cap.material),
            frame.map(|frame| frame.material),
        ]
        .into_iter()
        .flatten()
    }
}

impl ContentFile for WallDef {
    const TABLE: &'static str = "wall";

    fn fresh(near: &Nearby) -> Result<WallDef, String> {
        Ok(WallDef {
            name: near.name(),
            height: Meters(3.0),
            thick: Meters(0.3),
            look: WallLook::Faced {
                material: near.file()?,
                tile: Meters(2.0),
                cap: None,
                frame: None,
            },
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        cx.range("/height", self.height.0, 0.25, HIGHEST_WALL.0, "m high");
        cx.range(
            "/thick",
            self.thick.0,
            THINNEST_WALL.0,
            THICKEST_WALL.0,
            "m thick",
        );
        let WallLook::Faced {
            tile, cap, frame, ..
        } = &self.look;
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

/// A floor of a building: what it looks like, and what holds its edge where the ground beside
/// it lies lower.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloorDef {
    pub name: String,
    pub look: FloorLook,
    /// The wall built down from its edge, as deep as that wall is high, which a building on a
    /// slope stands on. Its edge hangs free without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<WallId>,
    /// How far out from it the ground it levels comes back to the ground as it lay. The ground
    /// drops sheer at its edge without.
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub skirt: Meters,
}

/// What a floor looks like.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FloorLook {
    /// A slab `thick` deep, drawn in a material above and below, its picture repeating every
    /// `tile`.
    Slab {
        material: PropMaterialId,
        tile: Meters,
        thick: Meters,
    },
}

impl FloorLook {
    /// The material the floor is drawn in.
    pub fn material(&self) -> PropMaterialId {
        let FloorLook::Slab { material, .. } = self;
        *material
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
            },
            edge: None,
            skirt: Meters(0.0),
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        let FloorLook::Slab { tile, thick, .. } = &self.look;
        check_tile("/look/tile", *tile, cx);
        cx.range("/look/thick", thick.0, 0.01, 2.0, "m deep");
    }
}

impl NamedContent for FloorDef {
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
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub eaves: Meters,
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
        [Some(material), self.trim.map(|trim| trim.material)]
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

fn check_tile(pointer: &str, tile: Meters, cx: &mut RowCheck) {
    cx.range(
        pointer,
        tile.0,
        FINEST_TILE.0,
        COARSEST_TILE.0,
        "m between repeats",
    );
}

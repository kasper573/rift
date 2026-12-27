//! What walls, floors, steps, posts and roofs come to once what they are made of is read: the
//! faces the engine builds in a material, as far as its picture covers, or the models it stands.

use serde::Serialize;

use super::{
    CLOSEST_SPACING, FloorDef, FloorMadeOf, MadeOf, Posts, Roof, RoofFlare, RoofShape, StepsOf,
    WallDef,
};
use crate::core::audio::playback::SfxId;
use crate::core::content::Content;
use crate::core::content::gltf::MeshBounds;
use crate::core::units::Meters;
use crate::systems::area::material::MaterialId;
use crate::systems::area::prop::PropId;
use crate::systems::area::terrain::TerrainId;

/// What a wall looks like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WallLook {
    /// Faces the engine builds.
    Faced(FacedWall),
    /// A model repeated along the wall's line.
    Pieces(WallPieces),
}

/// Faces the engine builds and draws in a material, its picture repeating every `tile`: under a
/// coping along its top with a `cap`, and behind beams standing proud of it with a `frame`. A
/// wall standing along a line in an area is built without its frame.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct FacedWall {
    pub material: MaterialId,
    pub tile: Meters,
    pub cap: Option<CapLook>,
    pub frame: Option<FrameLook>,
}

/// A wall the engine builds: what its faces look like, and how high and thick it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuiltWall {
    pub faced: FacedWall,
    pub height: Meters,
    pub thick: Meters,
}

/// A coping along the top of a wall, `thick` high and standing `proud` of its faces.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct CapLook {
    pub material: MaterialId,
    pub tile: Meters,
    pub thick: Meters,
    pub proud: Meters,
}

/// Beams standing `proud` of a wall's outer face, each `beam` across: a post at each of its
/// corners and ends and between them no farther apart than `posts`, a rail along its foot and its
/// head when it has `rails`, and a brace from each end post up to the head when it `braces`. A
/// gable under a roof is framed with it too: a beam under each slope, a post under the ridge and
/// a collar across.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct FrameLook {
    pub material: MaterialId,
    pub tile: Meters,
    pub beam: Meters,
    pub proud: Meters,
    pub posts: Meters,
    pub rails: bool,
    pub braces: bool,
}

/// A model repeated along a wall's line, one every `every`, its length along its own x and the
/// last cut to fit, with a `post` at each corner and end: a fence, a drystone wall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallPieces {
    pub piece: PropId,
    pub every: Meters,
    pub post: Option<PropId>,
}

impl FacedWall {
    /// Every material its faces are drawn in.
    pub(super) fn materials(&self) -> impl Iterator<Item = MaterialId> + use<> {
        [
            Some(self.material),
            self.cap.map(|cap| cap.material),
            self.frame.map(|frame| frame.material),
        ]
        .into_iter()
        .flatten()
    }
}

impl WallDef {
    pub fn look(&self, content: &Content) -> WallLook {
        let tile = |material: MaterialId| material.get(content).tile;
        match self.made_of {
            MadeOf::Material(material) => WallLook::Faced(FacedWall {
                material,
                tile: tile(material),
                cap: self.cap.map(|cap| CapLook {
                    material: cap.material,
                    tile: tile(cap.material),
                    thick: cap.thick,
                    proud: cap.proud,
                }),
                frame: self.frame.map(|frame| FrameLook {
                    material: frame.material,
                    tile: tile(frame.material),
                    beam: frame.beam,
                    proud: frame.proud,
                    posts: frame.posts,
                    rails: frame.rails,
                    braces: frame.braces,
                }),
            }),
            MadeOf::Prop(piece) => WallLook::Pieces(WallPieces {
                piece,
                every: self.apart.unwrap_or_else(|| {
                    spacing_of(content, piece, |bounds| bounds.max.x - bounds.min.x)
                }),
                post: self.post,
            }),
        }
    }

    /// The faces the engine builds of it: none for a wall made of a prop.
    pub fn faced(&self, content: &Content) -> Option<FacedWall> {
        match self.look(content) {
            WallLook::Faced(faced) => Some(faced),
            WallLook::Pieces(_) => None,
        }
    }

    /// The wall as the engine builds it: none for a wall made of a prop.
    pub fn built(&self, content: &Content) -> Option<BuiltWall> {
        Some(BuiltWall {
            faced: self.faced(content)?,
            height: self.height,
            thick: self.thick,
        })
    }

    /// Every material the wall is drawn in.
    pub fn materials(&self) -> impl Iterator<Item = MaterialId> + use<> {
        let face = match self.made_of {
            MadeOf::Material(material) => Some(material),
            MadeOf::Prop(_) => None,
        };
        [
            face,
            self.cap.map(|cap| cap.material),
            self.frame.map(|frame| frame.material),
        ]
        .into_iter()
        .flatten()
    }
}

/// How far the model of `prop` measures as `across` tells of its bounds, and no less than two
/// pieces stand apart.
fn spacing_of(content: &Content, prop: PropId, across: impl Fn(&MeshBounds) -> f32) -> Meters {
    let info = prop.get(content).info(content);
    let length = info.map_or(0.0, |info| f64::from(across(&info.bounds)));
    Meters(length.max(CLOSEST_SPACING.0))
}

/// What a floor looks like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FloorLook {
    /// The ground itself, levelled, laid with `terrain` where it has one.
    Ground { terrain: Option<TerrainId> },
    /// A slab of a material over what lies there.
    Slab(SlabLook),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlabLook {
    pub material: MaterialId,
    pub tile: Meters,
    pub thick: Meters,
    /// What a step on it sounds like: what lies under it where its material makes no sound.
    pub footstep: Option<SfxId>,
    pub posts: Option<PostsLook>,
}

/// Posts each `thick` across, one under each corner of what stands on them and along its edges no
/// farther apart than `every`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostsLook {
    pub material: MaterialId,
    pub tile: Meters,
    pub thick: Meters,
    pub every: Meters,
}

impl FloorDef {
    pub fn look(&self, content: &Content) -> FloorLook {
        let material = match self.made_of {
            None => return FloorLook::Ground { terrain: None },
            Some(FloorMadeOf::Terrain(terrain)) => {
                return FloorLook::Ground {
                    terrain: Some(terrain),
                };
            }
            Some(FloorMadeOf::Material(material)) => material,
        };
        let def = material.get(content);
        FloorLook::Slab(SlabLook {
            material,
            tile: def.tile,
            thick: self.thick,
            footstep: def.footstep,
            posts: self.posts.map(|posts| posts.look(content)),
        })
    }

    /// The slab it lays: none for a floor that is the ground.
    pub fn slab(&self, content: &Content) -> Option<SlabLook> {
        match self.look(content) {
            FloorLook::Slab(slab) => Some(slab),
            FloorLook::Ground { .. } => None,
        }
    }

    /// Every material the floor is drawn in.
    pub fn materials(&self) -> impl Iterator<Item = MaterialId> + use<> {
        let slab = match self.made_of {
            Some(FloorMadeOf::Material(material)) => Some(material),
            _ => None,
        };
        [slab, self.posts.map(|posts| posts.material)]
            .into_iter()
            .flatten()
    }
}

impl Posts {
    pub fn look(&self, content: &Content) -> PostsLook {
        PostsLook {
            material: self.material,
            tile: self.material.get(content).tile,
            thick: self.thick,
            every: self.apart,
        }
    }
}

/// What steps look like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StepsLook {
    /// Steps built in a material.
    Built {
        material: MaterialId,
        tile: Meters,
        rise: Meters,
        going: Meters,
    },
    /// A model stood one over the other, one every `every` up: a ladder, a rope, a vine.
    Lengths { piece: PropId, every: Meters },
}

impl StepsLook {
    /// How high a step is, of steps the engine builds.
    pub fn rise(self) -> Option<Meters> {
        match self {
            StepsLook::Built { rise, .. } => Some(rise),
            StepsLook::Lengths { .. } => None,
        }
    }
}

impl StepsOf {
    /// What the steps look like: none while they lack how high or how deep a step is.
    pub fn look(&self, content: &Content) -> Option<StepsLook> {
        Some(match self.made_of {
            MadeOf::Material(material) => StepsLook::Built {
                material,
                tile: material.get(content).tile,
                rise: self.rise?,
                going: self.going?,
            },
            MadeOf::Prop(piece) => StepsLook::Lengths {
                piece,
                every: self.apart.unwrap_or_else(|| {
                    spacing_of(content, piece, |bounds| bounds.max.y - bounds.min.y)
                }),
            },
        })
    }
}

/// A roof as it is built over whatever it covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoofLook {
    pub shape: RoofShape,
    /// The widest ground one ridge covers.
    pub span: Option<Meters>,
    pub eaves: Meters,
    pub verge: Meters,
    pub cover: RoofCover,
    pub flare: Option<RoofFlare>,
    pub trim: Option<TrimLook>,
}

/// What covers a roof.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RoofCover {
    /// Smooth slopes of one material: thatch, lead, boards.
    Sheet {
        material: MaterialId,
        tile: Meters,
        thick: Meters,
    },
    /// Rows of rounded tiles running down the slope, each course lapping the one below: as many
    /// `rolls` across the material's picture and `courses` down it, each row standing `proud`.
    Rolls {
        material: MaterialId,
        tile: Meters,
        rolls: u32,
        courses: u32,
        proud: Meters,
    },
}

/// The timber of a roof: the roof is `board` deep, lined below, with a board closing each of its
/// edges, and the ends of the beams it lies on show under its verges, one every `purlins` up each
/// slope, when that is given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrimLook {
    pub material: MaterialId,
    pub tile: Meters,
    pub board: Meters,
    pub purlins: Option<Meters>,
}

impl Roof {
    pub fn look(&self, content: &Content) -> RoofLook {
        let cover = self.material.get(content);
        RoofLook {
            shape: self.shape,
            span: self.span,
            eaves: self.eaves,
            verge: self.verge,
            cover: match cover.rolled {
                Some(rolled) => RoofCover::Rolls {
                    material: self.material,
                    tile: cover.tile,
                    rolls: rolled.rows,
                    courses: rolled.courses,
                    proud: rolled.proud,
                },
                None => RoofCover::Sheet {
                    material: self.material,
                    tile: cover.tile,
                    thick: self.thick,
                },
            },
            flare: self.flare,
            trim: self.trim.map(|trim| TrimLook {
                material: trim.material,
                tile: trim.material.get(content).tile,
                board: trim.board,
                purlins: trim.purlins,
            }),
        }
    }
}

use crate::core::content::SchemaMark;
use std::collections::{BTreeMap, HashMap};

use noise::{Fbm, MultiFractal, NoiseFn, Perlin};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use bevy::math::{DVec2, DVec3};

use crate::core::carve::{self, CarveAxis};
use crate::core::content::gltf::{self, GltfInfo, Triangle};
use crate::core::content::media::GltfInfos;
use crate::core::content::{AssetKind, AudioRef, FileSize, ModelRef};
use crate::core::content::{
    Bundle, Content, ContentFile, ContentId, FileHashes, FileShape, FileWriter, Loading,
    NamedContent, PartSpec, Parts, RowCheck, serial,
};
use crate::core::geometry::{Capsule, inside_outline};
use crate::core::ground::{Heightfield, LiquidSurface};
use crate::core::math::{Offset, Pos, Rect, Rgb, Rng, Size, smoothstep};
use crate::core::render::world::gpu::arena::ColorVariety;
use crate::core::spatial::SpatialIndex;
use crate::core::units::{Degrees, Meters};
use crate::core::vfx::VfxPlay;
use crate::systems::area::automatic::{AutomaticPiece, SKIP_REACH, Skip, hidden};
use crate::systems::area::lighting::{self, PointLightDef};
use crate::systems::area::prop_material::PropMaterialId;
use crate::systems::area::sky::{SkyCondition, SkyNow};
use crate::systems::area::soundscape;
use crate::systems::liquid::ripples::RippleSource;

pub type PropId = ContentId<PropDef>;

pub const MAX_PROP_BYTES: FileSize = FileSize::kib(4 * 1024);
pub const MAX_PROP_TRIANGLES: usize = 96_000;
pub const MAX_PROP_MATERIALS: usize = 8;
/// How many vfx a prop or a body plays of its own accord at most.
pub const MAX_EFFECTS: usize = 4;
/// The most a prop's instances may vary in brightness, as a share of its own either way: past it
/// the darkest would be black.
pub const MAX_BRIGHTNESS_VARIETY: f32 = 0.9;
pub const MIN_POLYGON_POINTS: usize = 3;
pub const MAX_POLYGON_POINTS: usize = 64;
pub const MAX_POLYGON_PARTS: usize = 32;
/// How many props an area stands at most on a tile of its ground, strewn ones included, on
/// average over each block of tiles its budgets hold over: a draw budget.
pub const MAX_PROPS: usize = 2000;
pub const MAX_STREWN: u32 = 500;
/// How wide the cells are that the ground props take is filed under: a few props across, so
/// asking what stands at a place passes over what stands there and beside it alone, however
/// much stands on the tile.
pub const FOOTPRINT_CELL: Meters = Meters(8.0);
pub const MAX_DENSITY: f32 = 2.0;
pub const MIN_SCALE: f32 = 0.25;
pub const MAX_SCALE: f32 = 8.0;
/// How far a prop's foot may stand from the ground under it, below it or above.
pub const MAX_RISE: Meters = Meters(8.0);

pub const PROP_GLB: PartSpec = PartSpec::File {
    name: "model",
    exts: AssetKind::Model.extensions(),
};

/// The images the model draws with, each a PNG the model names by its path from the bundle.
pub const PROP_TEXTURES: PartSpec = PartSpec::Keyed {
    folder: "textures",
    exts: AssetKind::Image.extensions(),
};

/// A thing standing in the world: a glTF model, the ground it takes up, how it is drawn when it
/// comes between the camera and a player, and the game's own materials drawing those of its
/// model's materials it names.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropDef {
    #[serde(skip)]
    pub model: ModelRef,
    /// The ground it takes up, where nobody walks.
    pub footprint: Footprint,
    /// Whether it turns see-through when it hides a player from the camera.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub fade: bool,
    /// Whether it casts a shadow.
    #[schemars(extend("default" = true))]
    #[serde(default = "serial::yes", skip_serializing_if = "serial::is_true")]
    pub shadow: bool,
    /// Whether it keeps the rain off the ground under it, as a roof or a dense canopy does.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub shelter: bool,
    /// What its foot rests on.
    #[schemars(extend("default" = PropStance::default()))]
    #[serde(default, skip_serializing_if = "PropStance::is_ground")]
    pub stands: PropStance,
    /// Keyed by the name of a material of the model.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = crate::core::content::laid_as_group)]
    pub materials: BTreeMap<String, PropMaterialId>,
    /// The vfx it plays over and over wherever it is seen, standing in an area, lying on the
    /// ground or held in a hand: the flame of a lantern, the glow of a crystal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<PropEffect>,
    /// How it breaks the liquid it stands in, as a shoal of fish or a spring does. Without it,
    /// it leaves the liquid as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ripples: Option<RippleSource>,
    /// Whether it is an opening, set into the walls it stands in as a mason sets a gate: each
    /// wall that takes it is cut to its outline round it, seen along the axis one passes through
    /// it by, and open where its outline is, so it stands in the wall with nothing open round it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening: Option<PropOpening>,
    /// Whether an opening may be set into it, as into a wall.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub carvable: bool,
    /// How far its instances vary in colour from one to the next, so no two stand alike.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub varies: Option<ColorVariety>,
    /// The light it shines wherever an area's scene places it, a way lays it or a building sets
    /// it in a wall: a lamp post's lantern, a window's glow. One a patch strews or a terrain
    /// grows shines none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<PropLight>,
    /// What is heard round it wherever it stands as one that shines would: a forge, a mill
    /// wheel, an oven.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<PropSound>,
}

/// The light a prop carries: a point at `at` of its footprint, in its own metres about its
/// origin as it faces, `height` above its foot, reaching `radius` around and flickering
/// `flicker` of the way between dark and full.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct PropLight {
    /// The colour of the light.
    pub color: Rgb,
    /// How bright it shines.
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    pub intensity: f32,
    /// How far round it the light reaches.
    #[schemars(transform = SchemaMark::Start.with(6.0))]
    pub radius: Meters,
    /// Where on the prop the light sits, seen from above.
    #[schemars(with = "serial::PosRow")]
    #[serde(
        default,
        serialize_with = "serial::pos",
        deserialize_with = "serial::pos_from"
    )]
    #[schemars(transform = SchemaMark::Blank.with("in the middle"))]
    pub at: Pos<Meters>,
    /// How high above the prop's foot the light sits.
    pub height: Meters,
    /// How far it wavers between full and dark, from 0 to 1.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub flicker: f32,
    /// How much of its brightness it shines with under the sky; all of it without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("always"))]
    pub when: Option<SkyCondition>,
}

impl PropLight {
    /// The light as `placed` carries it in an area, its foot `over` the ground under it.
    pub fn carried(&self, placed: &PropPlacement, over: Meters) -> PointLightDef {
        let scale = f64::from(placed.scale);
        let aside = placed.yaw.rotate(self.at - Pos::origin()) * scale;
        PointLightDef {
            at: placed.at + aside,
            color: self.color,
            intensity: self.intensity,
            radius: self.radius,
            height: Meters(over.0 + self.height.0 * scale),
            flicker: self.flicker,
            when: self.when.clone(),
        }
    }
}

/// What is heard round a prop: `file` playing over and over, as loud as `volume` at the prop
/// and fading out over `reach` from it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct PropSound {
    /// The loop heard round the prop.
    pub file: AudioRef,
    /// How loud it is right at the prop.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub volume: f32,
    /// How far from the prop it fades out.
    pub reach: Meters,
    /// How much of it is there under the sky; all of it without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("always"))]
    pub when: Option<SkyCondition>,
}

/// What a prop's foot stands on.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropStance {
    /// The ground under its middle.
    #[default]
    Ground,
    /// What lies under it, as a rug, a doormat or the shine marking a warp does: lifted out of a
    /// floor placed where it stands onto the floor's top, let down onto the floor or ground under
    /// it, and tilted along a slope, its shape as it is.
    Snap,
    /// The liquid's surface where liquid lies over the ground under its middle, as ice, a buoy or
    /// a raft does; the ground where it is dry.
    Afloat,
}

impl PropStance {
    pub fn is_ground(&self) -> bool {
        *self == PropStance::Ground
    }
}

/// How a prop is set into a wall as a door or a window: the axis of its model one passes along
/// to go through it, and what passes.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct PropOpening {
    pub through: CarveAxis,
    /// What passes through it, wherever what sets it in a wall says nothing else.
    #[schemars(extend("default" = OpeningPasses::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub passes: OpeningPasses,
    /// The node of its model that is the door's leaf, with the nodes under it: what turns out of
    /// the way of bodies going through, while the rest of the model, a frame round it, a sill
    /// under it, stands as it stood. The whole model is the leaf when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("whole model"))]
    pub leaf: Option<String>,
    /// Its model's outline seen along `through`, across and up the model, how far its model
    /// runs along `through` either way, and the line its leaf turns about, upright through this
    /// point: the leaf's edge on its low side across, halfway through its depth. Read from the
    /// model as the prop loads.
    #[serde(skip)]
    pub outline: Vec<DVec2>,
    #[serde(skip)]
    pub deep: f64,
    #[serde(skip)]
    pub hinge: DVec3,
}

/// What passes through an opening set in a wall.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpeningPasses {
    /// Nothing: it looks like a door and is a wall.
    #[default]
    Shut,
    /// Everything: a gap anyone walks through.
    Open,
    /// A line of reach and no body: a window.
    Sight,
    /// Everything while the sky holds more than half of the condition, and nothing while it
    /// doesn't: a shop that keeps its hours.
    When(SkyCondition),
}

impl OpeningPasses {
    /// Whether a body goes through it under any sky.
    pub fn bodies(&self) -> bool {
        *self == OpeningPasses::Open
    }

    /// Whether a line of reach goes through it under any sky.
    pub fn lines(&self) -> bool {
        matches!(self, OpeningPasses::Open | OpeningPasses::Sight)
    }

    /// The condition of the sky it stands open under, for one that is shut without it.
    pub fn when(&self) -> Option<&SkyCondition> {
        match self {
            OpeningPasses::When(when) => Some(when),
            _ => None,
        }
    }
}

/// A vfx a prop plays over and over, under the sky its condition holds in or always: a fire's
/// flames by night, butterflies over a bush by day.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropEffect {
    pub play: VfxPlay,
    /// Played while the sky holds more than half of it, so one following the night and one
    /// following the day take turns at the middle of the dusk and the dawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("always"))]
    pub when: Option<SkyCondition>,
}

impl PropEffect {
    /// The vfx of `effects` that play under the sky `now` holds.
    pub fn playing(effects: &[PropEffect], now: &SkyNow) -> Vec<VfxPlay> {
        effects
            .iter()
            .filter(|effect| now.share(effect.when.as_ref()) > 0.5)
            .map(|effect| effect.play.clone())
            .collect()
    }
}

/// The ground a prop takes up, in its own metres around its origin; nobody walks there.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Footprint {
    /// Takes up no ground: it can be walked through.
    None,
    /// A round patch of ground.
    Circle {
        /// How far out from its middle the circle reaches.
        radius: Meters,
    },
    /// A rectangle of ground.
    Box {
        /// How wide the rectangle is.
        width: Meters,
        /// How deep the rectangle is.
        depth: Meters,
    },
    /// One or more outlines drawn corner by corner.
    Polygon {
        /// The simple polygons that together are the footprint, each going round its corners:
        /// an arch takes the ground under each leg and not between them.
        #[schemars(with = "Vec<Vec<serial::PosRow>>")]
        #[serde(
            serialize_with = "serial::parts",
            deserialize_with = "serial::parts_from"
        )]
        parts: Vec<Vec<Pos<Meters>>>,
        /// The hash of the model the parts were fitted to, when the editor fitted them: a model
        /// changed since is reported, so a footprint never silently stops matching its mesh.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(transform = SchemaMark::Blank.with("drawn by hand"))]
        fitted_to: Option<ModelHash>,
    },
}

/// A model file's hash as the loader hashes every file.
#[derive(JsonSchema, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModelHash(pub String);

impl PropDef {
    /// The room it takes standing: as tall as its model, and as wide as the ground it takes up,
    /// so a tree is its trunk rather than its crown. One taking no ground is as wide as its model.
    pub fn body(&self, content: &Content) -> Capsule {
        let bounds = content
            .built::<GltfInfos>()
            .0
            .get(&self.model.path())
            .map(|model| model.bounds);
        let model_width = bounds.map_or(0.0, |bounds| {
            [bounds.min.x, bounds.max.x, bounds.min.z, bounds.max.z]
                .into_iter()
                .map(|axis| f64::from(axis).abs())
                .fold(0.0, f64::max)
        });
        Capsule {
            radius: self.footprint.reach().unwrap_or(Meters(model_width)),
            height: Meters(bounds.map_or(0.0, |bounds| f64::from(bounds.max.y))),
        }
    }
}

impl Bundle for PropDef {
    const PARTS: &'static [PartSpec] = &[PROP_GLB, PROP_TEXTURES];

    fn read_parts(&mut self, parts: &mut Parts) {
        if let Some(glb) = parts.required(PROP_GLB) {
            self.model = ModelRef::new(parts.path(glb));
            if let Some(carving) = &mut self.opening
                && let Some(triangles) = parts
                    .bytes(glb)
                    .and_then(|bytes| gltf::triangles(&bytes).ok())
            {
                carving.outline =
                    carve::outline_of(&triangles, carving.through).unwrap_or_default();
                let through = carving.through.way();
                carving.deep = triangles
                    .iter()
                    .flat_map(|triangle| triangle.corners)
                    .map(|corner| corner.as_dvec3().dot(through).abs())
                    .fold(0.0, f64::max);
                let leaf = match &carving.leaf {
                    Some(node) => parts
                        .bytes(glb)
                        .and_then(|bytes| gltf::triangles_under(&bytes, node).ok())
                        .unwrap_or_default(),
                    None => triangles,
                };
                carving.hinge = hinge_of(&leaf, carving.through);
            }
            if let Some(info) = parts.gltf_info(glb) {
                let mut cx = RowCheck::default();
                check_mesh(&info, parts.weight(glb), &mut cx);
                if let Some(leaf) = self
                    .opening
                    .as_ref()
                    .and_then(|opening| opening.leaf.as_ref())
                    && info.tree.named(leaf).is_none()
                {
                    cx.error(
                        "/opening/leaf",
                        "no such node",
                        leaf,
                        "the name of a node of the model",
                    );
                }
                for name in self.materials.keys() {
                    if !info.materials.contains(name) {
                        cx.error(
                            format!("/materials/{name}"),
                            "no such material",
                            name,
                            format!("one of the model's: {}", info.materials.join(", ")),
                        );
                    }
                }
                parts.config_errors(cx);
            }
        }
    }

    fn write_parts(&self, _: &str, _: &mut FileWriter) -> std::io::Result<()> {
        Ok(())
    }
}

impl ContentFile for PropDef {
    const TABLE: &'static str = "prop";
    const SHAPE: FileShape = FileShape::Bundle;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.count("/effects", self.effects.len(), 0, MAX_EFFECTS, "vfx");
        if let Some(light) = &self.light {
            lighting::check_point(
                "/light",
                cx,
                (light.intensity, light.radius, light.height, light.flicker),
            );
        }
        if let Some(sound) = &self.sound {
            cx.range("/sound/volume", sound.volume, 0.0, 4.0, "volume");
            cx.range(
                "/sound/reach",
                sound.reach.0,
                soundscape::NEAREST_HEARD.0,
                soundscape::FARTHEST_HEARD.0,
                "m",
            );
        }
        if let Some(ripples) = &self.ripples {
            ripples.check("/ripples", cx);
        }
        if let Some(varies) = &self.varies {
            cx.range(
                "/varies/brightness",
                varies.brightness,
                0.0,
                MAX_BRIGHTNESS_VARIETY,
                "of its own brightness",
            );
            cx.range("/varies/hue", varies.hue.0, 0.0, 180.0, "°");
        }
        match &self.footprint {
            Footprint::None => {}
            Footprint::Circle { radius } => {
                cx.range("/footprint/radius", radius.0, 0.05, 32.0, "m");
            }
            Footprint::Box { width, depth } => {
                cx.range("/footprint/width", width.0, 0.05, 64.0, "m");
                cx.range("/footprint/depth", depth.0, 0.05, 64.0, "m");
            }
            Footprint::Polygon { parts, .. } => {
                cx.count(
                    "/footprint/parts",
                    parts.len(),
                    1,
                    MAX_POLYGON_PARTS,
                    "parts",
                );
                for (index, points) in parts.iter().enumerate() {
                    let pointer = format!("/footprint/parts/{index}");
                    cx.count(
                        &pointer,
                        points.len(),
                        MIN_POLYGON_POINTS,
                        MAX_POLYGON_POINTS,
                        "points",
                    );
                    if points.len() >= MIN_POLYGON_POINTS && !is_simple(points) {
                        cx.error(
                            pointer,
                            "polygon crosses itself",
                            "edges that cross",
                            "a simple polygon, its edges meeting only at their ends",
                        );
                    }
                }
            }
        }
    }
}

impl Footprint {
    pub fn is_none(&self) -> bool {
        matches!(self, Footprint::None)
    }

    /// The ground a model of `triangles` takes from a walker who stands `tall`: a polygon round
    /// every connected piece of it the walker would meet, however little of it touches the ground,
    /// that remembers the model it was `fitted_to`. A model of more pieces than a footprint holds
    /// keeps the widest. None for a model with no ground to stand on.
    pub fn fitted(triangles: &[Triangle], tall: Meters, fitted_to: ModelHash) -> Option<Footprint> {
        let mut parts: Vec<Vec<Pos<Meters>>> = gltf::footing(triangles, tall)
            .into_iter()
            .map(|points| {
                let step = points.len().div_ceil(MAX_POLYGON_POINTS);
                points.into_iter().step_by(step).collect()
            })
            .collect();
        parts.sort_by(|a, b| area_of(b).total_cmp(&area_of(a)));
        parts.truncate(MAX_POLYGON_PARTS);
        (!parts.is_empty()).then_some(Footprint::Polygon {
            parts,
            fitted_to: Some(fitted_to),
        })
    }

    /// Whether `point` lies on the footprint of a prop standing at `at`, turned by `yaw` and
    /// `scale` times its size.
    pub fn covers(&self, at: Pos<Meters>, yaw: Degrees, scale: f32, point: Pos<Meters>) -> bool {
        let local = Degrees(-yaw.0).rotate(point - at) / f64::from(scale).max(f64::EPSILON);
        match self {
            Footprint::None => false,
            Footprint::Circle { radius } => local.length() <= radius.0,
            Footprint::Box { width, depth } => {
                local.x.abs() <= width.0 / 2.0 && local.y.abs() <= depth.0 / 2.0
            }
            Footprint::Polygon { parts, .. } => parts
                .iter()
                .any(|points| inside_outline(points, Pos::origin() + local)),
        }
    }

    /// The corners of each part of the footprint as placed, going round it; none for a prop taking
    /// no ground.
    pub fn outlines(&self, at: Pos<Meters>, yaw: Degrees, scale: f32) -> Vec<Vec<Pos<Meters>>> {
        let place = |local: Pos<Meters>| at + yaw.rotate(local.to_vector() * f64::from(scale));
        match self {
            Footprint::None => Vec::new(),
            Footprint::Circle { radius } => vec![
                (0..24)
                    .map(|step| {
                        let angle = std::f64::consts::TAU * f64::from(step) / 24.0;
                        place(Pos::new(angle.cos() * radius.0, angle.sin() * radius.0))
                    })
                    .collect(),
            ],
            Footprint::Box { width, depth } => {
                let (w, d) = (width.0 / 2.0, depth.0 / 2.0);
                vec![
                    [(-w, -d), (w, -d), (w, d), (-w, d)]
                        .into_iter()
                        .map(|(x, y)| place(Pos::new(x, y)))
                        .collect(),
                ]
            }
            Footprint::Polygon { parts, .. } => parts
                .iter()
                .map(|points| points.iter().map(|point| place(*point)).collect())
                .collect(),
        }
    }

    /// How far the footprint reaches from the prop's origin; none for a prop taking no ground.
    pub fn reach(&self) -> Option<Meters> {
        self.outlines(Pos::origin(), Degrees(0.0), 1.0)
            .into_iter()
            .flatten()
            .map(|corner| corner.to_vector().length())
            .reduce(f64::max)
            .map(Meters)
    }

    /// The box around the footprint as placed; none for a prop taking no ground.
    pub fn bounds(&self, at: Pos<Meters>, yaw: Degrees, scale: f32) -> Option<Rect<Meters>> {
        let outline: Vec<Pos<Meters>> = self
            .outlines(at, yaw, scale)
            .into_iter()
            .flatten()
            .collect();
        let first = *outline.first()?;
        Some(
            outline
                .iter()
                .fold(Rect::new(first, euclid::Size2D::zero()), |bounds, point| {
                    let min = bounds.min().min(*point);
                    let max = bounds.max().max(*point);
                    Rect::from_points([min, max])
                }),
        )
    }
}

/// A prop standing in an area, its foot `rise` above the ground under its middle: below it where
/// that is less than nothing, as a boulder bedded in a hillside is, or a wall built level along a
/// rising slope; above it, as the coping of a retaining wall stands level with the terrace it
/// holds.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropPlacement {
    pub prop: PropId,
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    pub at: Pos<Meters>,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub yaw: Degrees,
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub scale: f32,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub rise: Meters,
}

impl PropPlacement {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/scale"),
            self.scale,
            MIN_SCALE,
            MAX_SCALE,
            "times the model's size,",
        );
        cx.range(
            format!("{pointer}/rise"),
            self.rise.0,
            -MAX_RISE.0,
            MAX_RISE.0,
            "m from the ground",
        );
    }
}

pub type StrewId = ContentId<StrewDef>;

/// A mix of props a game strews alike wherever its areas name it: the clutter of every harbour,
/// the greenery of every yard.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrewDef {
    /// What the mix is called.
    pub name: String,
    /// What is strewn and how thickly.
    pub mix: StrewMix,
}

/// What is strewn and how thickly: `per_square_meter` props, each one of `props`, turned any way
/// and sized within `scale`.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(title = "A mix of its own")]
pub struct StrewMix {
    /// The props strewn, picked among at random.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub props: Vec<PropId>,
    /// How thickly they are strewn.
    pub per_square_meter: f32,
    /// The range of sizes they are strewn at, 1 the model's own.
    #[schemars(extend("default" = ScaleRange::default()))]
    #[serde(default, skip_serializing_if = "ScaleRange::is_default")]
    pub scale: ScaleRange,
    /// How it grows where liquid lies over the ground: without it, it grows on dry ground alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wading: Option<Wading>,
}

/// What a patch of an area is strewn with: a strew file, or a mix of the patch's own.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StrewOf {
    #[schemars(title = "A strew")]
    File(StrewId),
    Mix(StrewMix),
}

/// Props strewn over a patch of an area: its mix within `outline`, laid out the same from
/// `seed` on every machine.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strewn {
    pub strew: StrewOf,
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from"
    )]
    pub outline: Vec<Pos<Meters>>,
    pub seed: u64,
    /// How thickly it is strewn, as a share of its mix's own thickness.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub thick: f32,
    /// The mix it is strewn with, read off the strew it names as its scene is flattened: what
    /// strews it works from this alone, wherever it has no game at hand to look the file up in.
    #[serde(skip)]
    pub mix: StrewMix,
    /// The places it leaves out a piece it works out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skips: Vec<Skip>,
}

impl NamedContent for StrewDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl ContentFile for StrewDef {
    const TABLE: &'static str = "strew";

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        self.mix.check("/mix", cx);
    }
}

/// How a strewn kind grows where liquid lies over the ground, as reeds and rushes do: in clumps
/// about `clumps` wide, dense within them and none between, fewer and smaller as the liquid
/// deepens, until none grow where it lies `deepest` deep; and on the dry ground beside the liquid
/// in its clumps, as thickly as `ashore` of how thickly it grows in them.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wading {
    /// How wide the clumps are that grow in and beside liquid.
    pub clumps: Meters,
    /// The depth of liquid at which they stop growing.
    pub deepest: Meters,
    /// How thickly the clumps grow on dry ground, against how thickly they grow in liquid.
    pub ashore: f32,
}

impl Wading {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.at_least(format!("{pointer}/clumps"), self.clumps.0, 1.0, "metres");
        cx.range(
            format!("{pointer}/deepest"),
            self.deepest.0,
            0.05,
            100.0,
            "metres deep",
        );
        cx.range(
            format!("{pointer}/ashore"),
            self.ashore,
            0.0,
            1.0,
            "of its clumps",
        );
    }
}

/// Whether what a strewn patch or a stand strews grows where it would stand, by the liquid over
/// the ground there, as its wading has it. Its clumps lie by place alone, so the patches a stretch
/// of liquid is split into join up, and kinds that wade alike share their shallows; which of the
/// places in them it fills it draws from its seed, the same on every machine.
pub struct Wades {
    wading: Option<(Wading, Fbm<Perlin>)>,
    seed: u64,
}

impl Wades {
    pub fn new(wading: Option<Wading>, seed: u64) -> Wades {
        Wades {
            wading: wading.map(|wading| {
                let noise = Fbm::<Perlin>::new(CLUMP_SEED)
                    .set_octaves(CLUMP_OCTAVES)
                    .set_persistence(CLUMP_PERSISTENCE)
                    .set_frequency(1.0 / wading.clumps.0);
                (wading, noise)
            }),
            seed,
        }
    }

    /// Whether it grows at `at`, under `depth` of liquid there, none on dry ground.
    pub fn grows(&self, at: Pos<Meters>, depth: Option<Meters>) -> bool {
        let Some((wading, noise)) = &self.wading else {
            return depth.is_none();
        };
        let (deep, thickly) = match depth {
            None => (0.0, f64::from(wading.ashore)),
            Some(depth) if depth.0 >= wading.deepest.0 => return false,
            Some(depth) => (depth.0 / wading.deepest.0, 1.0),
        };
        let clumped = (noise.get([at.x, at.y]) + 1.0) / 2.0;
        let edge = CLUMP_EDGE + CLUMP_EDGE_RISE * deep;
        let within = f64::from(smoothstep(
            edge as f32,
            (edge + CLUMP_BORDER) as f32,
            clumped as f32,
        ));
        drawn_at(at, self.seed) < within * thickly
    }
}

/// A draw between 0 and 1 for the place `at`, the same on every machine for the same seed.
fn drawn_at(at: Pos<Meters>, seed: u64) -> f64 {
    let mut hash = at.x.to_bits() ^ at.y.to_bits().rotate_left(32) ^ seed;
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash ^= hash >> 27;
    hash = hash.wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^= hash >> 31;
    (hash >> 11) as f64 / (1u64 << 53) as f64
}

/// How a wading kind's clumps lie: noise from this seed, of so many octaves, each this much of the last; where in
/// it, from 0 to 1, a clump's edge lies in the shallowest liquid and how much higher in the
/// deepest it grows in, so its clumps grow fewer and smaller; and how far past its edge a clump
/// grows whole.
const CLUMP_SEED: u32 = 0x5EED_C1A5;
const CLUMP_OCTAVES: usize = 2;
const CLUMP_PERSISTENCE: f64 = 0.4;
const CLUMP_EDGE: f64 = 0.48;
const CLUMP_EDGE_RISE: f64 = 0.14;
const CLUMP_BORDER: f64 = 0.02;

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScaleRange {
    /// The smallest a copy is, as a share of the prop's own size.
    pub min: f32,
    /// The largest a copy is, as a share of the prop's own size.
    pub max: f32,
}

impl Default for ScaleRange {
    fn default() -> ScaleRange {
        ScaleRange { min: 1.0, max: 1.0 }
    }
}

impl ScaleRange {
    pub fn is_default(&self) -> bool {
        *self == ScaleRange::default()
    }
}

impl StrewMix {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.count(format!("{pointer}/props"), self.props.len(), 1, 16, "props");
        cx.above_up_to(
            format!("{pointer}/per_square_meter"),
            self.per_square_meter,
            0.0,
            MAX_DENSITY,
            "props per square metre,",
        );
        cx.range(
            format!("{pointer}/scale/min"),
            self.scale.min,
            MIN_SCALE,
            self.scale.max.min(MAX_SCALE),
            "times the model's size,",
        );
        cx.range(
            format!("{pointer}/scale/max"),
            self.scale.max,
            self.scale.min.max(MIN_SCALE),
            MAX_SCALE,
            "times the model's size,",
        );
        if let Some(wading) = &self.wading {
            wading.check(&format!("{pointer}/wading"), cx);
        }
    }
}

impl Strewn {
    /// Holds the patch to the rules it keeps alone: its outline, and its mix where that is its
    /// own.
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.count(
            format!("{pointer}/outline"),
            self.outline.len(),
            MIN_POLYGON_POINTS,
            MAX_POLYGON_POINTS,
            "corners",
        );
        if self.outline.len() >= MIN_POLYGON_POINTS && !is_simple(&self.outline) {
            cx.error(
                format!("{pointer}/outline"),
                "outline crosses itself",
                "edges that cross",
                "a simple outline, its edges meeting only at their ends",
            );
        }
        if let StrewOf::Mix(mix) = &self.strew {
            mix.check(&format!("{pointer}/strew"), cx);
        }
    }

    /// Holds the patch to strewing no more props than one patch may, by the mix it names.
    pub fn check_count(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/thick"),
            self.thick,
            0.05,
            8.0,
            "of its mix's thickness",
        );
        let count = self.count();
        if count > MAX_STREWN {
            cx.error(
                format!("{pointer}/outline"),
                "too many props",
                format!("{count} props over {:.0} m²", area_of(&self.outline)),
                format!("at most {MAX_STREWN} props from one patch"),
            );
        }
    }

    /// Reads the mix the patch is strewn with off the strew it names.
    pub fn resolve(&mut self, content: &Content) {
        self.mix = match &self.strew {
            StrewOf::File(strew) => strew.get(content).mix.clone(),
            StrewOf::Mix(mix) => mix.clone(),
        };
    }

    /// How far from `at` the nearest prop it draws stands, its skips leaving none out: none
    /// past the reach of a skip.
    pub fn nearest(&self, at: Pos<Meters>) -> Option<Meters> {
        self.drawn_whole()
            .map(|placed| (placed.at - at).length())
            .filter(|off| *off <= SKIP_REACH.0)
            .min_by(f64::total_cmp)
            .map(Meters)
    }

    /// The box round the patch.
    pub fn bounds(&self) -> Rect<Meters> {
        Rect::from_points(self.outline.iter().copied())
    }

    /// Whether the patch strews at `at`.
    pub fn holds(&self, at: Pos<Meters>) -> bool {
        inside_outline(&self.outline, at)
    }

    /// The share of its bounds the patch's outline fills.
    pub fn fills(&self) -> f32 {
        let bounds = self.bounds();
        let whole = bounds.size.width * bounds.size.height;
        if whole > 0.0 {
            (area_of(&self.outline) / whole) as f32
        } else {
            0.0
        }
    }

    /// The patch over the box `region`, strewn with a mix of its own.
    pub fn over(region: Rect<Meters>, mix: StrewMix, seed: u64) -> Strewn {
        Strewn {
            strew: StrewOf::Mix(mix.clone()),
            mix,
            outline: vec![
                region.min(),
                Pos::new(region.max_x(), region.min_y()),
                region.max(),
                Pos::new(region.min_x(), region.max_y()),
            ],
            seed,
            thick: 1.0,
            skips: Vec::new(),
        }
    }

    /// How many props the patch strews before any is left out.
    pub fn count(&self) -> u32 {
        (area_of(&self.outline) * self.per_square_meter())
            .ceil()
            .max(0.0) as u32
    }

    /// How many props it strews a square metre.
    fn per_square_meter(&self) -> f64 {
        f64::from(self.mix.per_square_meter * self.thick)
    }

    /// The props the patch strews, the same for the same seed on every machine, but for those
    /// `clearing` leaves out: each is drawn all the same, so leaving one out moves no other.
    pub fn expand<'a>(
        &'a self,
        clearing: &'a StrewClearing,
    ) -> impl Iterator<Item = PropPlacement> + 'a {
        let wades = Wades::new(self.mix.wading, self.seed);
        self.drawn()
            .filter(move |placed| clearing.lets_grow(placed, &wades))
    }

    /// The props of [`Strewn::expand`] that `shows` takes: by the liquid and the ground read no
    /// finer than `spacing`, or at their finest with none. A prop is asked about its ground only
    /// once `shows` takes it, so a view from far off, which takes few, reads little.
    pub fn expand_shown<'a>(
        &'a self,
        clearing: &'a StrewClearing,
        spacing: Option<Meters>,
        shows: impl Fn(&PropPlacement) -> bool + 'a,
    ) -> impl Iterator<Item = PropPlacement> + 'a {
        let wades = Wades::new(self.mix.wading, self.seed);
        self.drawn().filter(move |placed| {
            shows(placed)
                && match spacing {
                    Some(spacing) => clearing.lets_grow_from_afar(placed, &wades, spacing),
                    None => clearing.lets_grow(placed, &wades),
                }
        })
    }

    /// Where the patch strews otherwise by `now` than by `before`, among the props it draws
    /// `within`: each that one lets grow and the other doesn't, and whether it grows now.
    pub fn grows_otherwise<'a>(
        &'a self,
        within: impl Fn(Pos<Meters>) -> bool + 'a,
        now: &'a StrewClearing,
        before: &'a StrewClearing,
    ) -> impl Iterator<Item = (Pos<Meters>, bool)> + 'a {
        let wades = Wades::new(self.mix.wading, self.seed);
        self.drawn()
            .filter(move |placed| within(placed.at))
            .filter_map(move |placed| {
                let grows = now.lets_grow(&placed, &wades);
                (grows != before.lets_grow(&placed, &wades)).then_some((placed.at, grows))
            })
    }

    /// Every prop the patch draws, those the ground kept clear leaves out among them: drawn
    /// over the box round its outline as thickly as its mix says, and kept where they fall
    /// inside the outline, so every stretch of it is strewn alike.
    fn drawn(&self) -> impl Iterator<Item = PropPlacement> + '_ {
        let hidden = hidden(
            &self.skips,
            AutomaticPiece::Prop,
            self.drawn_whole().map(|placed| placed.at),
        );
        self.drawn_whole()
            .enumerate()
            .filter(move |(index, _)| !hidden.contains(index))
            .map(|(_, placed)| placed)
    }

    /// Every prop the patch draws, none of its skips leaving any out.
    fn drawn_whole(&self) -> impl Iterator<Item = PropPlacement> + '_ {
        let mix = &self.mix;
        let mut rng = Rng::new(self.seed);
        let bounds = self.bounds();
        let draws = (bounds.area() * self.per_square_meter()).ceil().max(0.0) as u32;
        (0..draws).filter_map(move |_| {
            let prop = *rng.choose(&mix.props)?;
            let at = bounds.origin
                + Offset::new(
                    f64::from(rng.rand_float()) * bounds.size.width,
                    f64::from(rng.rand_float()) * bounds.size.height,
                );
            let yaw = Degrees(rng.rand_float() * 360.0);
            let scale = mix.scale.min + rng.rand_float() * (mix.scale.max - mix.scale.min);
            inside_outline(&self.outline, at).then_some(PropPlacement {
                prop,
                at,
                yaw,
                scale,
                rise: Meters::default(),
            })
        })
    }
}

/// The ground an area's placed props and its objects stand on, which its strewn patches and its
/// terrains' stands strew nothing on: a strewn prop is left out where it would stand, or its own
/// footprint reach, within theirs.
#[derive(Clone)]
pub struct StrewClearing {
    taken: Vec<Vec<Pos<Meters>>>,
    index: SpatialIndex,
    strewn: HashMap<PropId, Footprint>,
    ground: Option<(Heightfield, LiquidSurface)>,
    /// Where a prop the ground grows is left out, each just where it would stand.
    left_out: Vec<Pos<Meters>>,
}

impl Default for StrewClearing {
    fn default() -> StrewClearing {
        StrewClearing {
            taken: Vec::new(),
            index: SpatialIndex::new(FOOTPRINT_CELL),
            strewn: HashMap::new(),
            ground: None,
            left_out: Vec::new(),
        }
    }
}

impl StrewClearing {
    /// The ground `placed` takes, and the outlines `laid` on it besides, clear of the props
    /// `strewn`, over a patch or grown by a stand, over `heights` under `liquid`, where only what
    /// wades grows.
    pub fn of<'a>(
        content: &Content,
        placed: impl IntoIterator<Item = &'a PropPlacement>,
        strewn: impl IntoIterator<Item = PropId>,
        (heights, liquid): (&Heightfield, &LiquidSurface),
        laid: Vec<Vec<Pos<Meters>>>,
    ) -> StrewClearing {
        let taken: Vec<Vec<Pos<Meters>>> = placed
            .into_iter()
            .flat_map(|placed| {
                let def = placed.prop.get(content);
                def.footprint.outlines(placed.at, placed.yaw, placed.scale)
            })
            .chain(laid)
            .collect();
        let mut index = SpatialIndex::new(FOOTPRINT_CELL);
        index.refile(
            taken
                .iter()
                .map(|outline| Rect::from_points(outline.iter().copied())),
        );
        let strewn = strewn
            .into_iter()
            .map(|prop| (prop, prop.get(content).footprint.clone()))
            .collect();
        StrewClearing {
            taken,
            index,
            strewn,
            ground: (!liquid.is_dry()).then(|| (heights.clone(), liquid.clone())),
            left_out: Vec::new(),
        }
    }

    /// Leaves out the prop the ground grows standing just at each of `left_out`.
    pub fn leave_out(&mut self, left_out: Vec<Pos<Meters>>) {
        self.left_out = left_out;
    }

    /// Whether a prop strewn at `placed` grows there: clear of the ground taken, and where liquid
    /// lies over the ground, only as `wades` lets it.
    pub fn lets_grow(&self, placed: &PropPlacement, wades: &Wades) -> bool {
        let depth = self.ground.as_ref().and_then(|(heights, liquid)| {
            liquid
                .surface_over(heights, placed.at)
                .map(|surface| Meters(surface.0 - heights.height_at(placed.at).0))
        });
        wades.grows(placed.at, depth) && self.keeps_clear(placed)
    }

    /// [`StrewClearing::lets_grow`] by the liquid and the ground read no finer than `spacing`,
    /// making no finer tile of either.
    pub fn lets_grow_from_afar(
        &self,
        placed: &PropPlacement,
        wades: &Wades,
        spacing: Meters,
    ) -> bool {
        let depth = self.ground.as_ref().and_then(|(heights, liquid)| {
            liquid
                .surface_over_spacing(heights, placed.at, spacing)
                .map(|surface| Meters(surface.0 - heights.height_at_spacing(placed.at, spacing).0))
        });
        wades.grows(placed.at, depth) && self.keeps_clear(placed)
    }

    /// The footprint of `prop`, where patches or stands strew it.
    pub fn strewn_footprint(&self, prop: PropId) -> Option<&Footprint> {
        self.strewn.get(&prop)
    }

    /// Whether a prop strewn at `placed` keeps clear of the ground taken: neither where
    /// it stands nor any of its own footprint lies within it.
    pub fn keeps_clear(&self, placed: &PropPlacement) -> bool {
        if self.left_out.contains(&placed.at) {
            return false;
        }
        let own = self
            .strewn
            .get(&placed.prop)
            .map_or_else(Vec::new, |footprint| {
                footprint.outlines(placed.at, placed.yaw, placed.scale)
            });
        let reach = Rect::from_points(own.iter().flatten().copied().chain([placed.at]));
        self.index.within(reach).all(|taken| {
            let taken = &self.taken[taken];
            !inside_outline(taken, placed.at) && own.iter().all(|part| !outlines_meet(part, taken))
        })
    }

    /// Where the ground taken differs from `before`'s: each outline one holds and the other
    /// doesn't, by the box around it.
    pub fn changes_from<'a>(
        &'a self,
        before: &'a StrewClearing,
    ) -> impl Iterator<Item = Rect<Meters>> + 'a {
        let gone = before
            .taken
            .iter()
            .filter(|outline| !self.taken.contains(outline));
        let come = self
            .taken
            .iter()
            .filter(|outline| !before.taken.contains(outline));
        let left_out = (self.left_out.iter())
            .filter(|at| !before.left_out.contains(at))
            .chain((before.left_out.iter()).filter(|at| !self.left_out.contains(at)))
            .map(|at| Rect::new(*at, Size::zero()));
        gone.chain(come)
            .map(|outline| Rect::from_points(outline.iter().copied()))
            .chain(left_out)
    }
}

/// A polygon fitted to a model that has changed since is reported at the prop: its parts no longer
/// follow the mesh.
pub fn check_fitted(loading: &mut Loading) {
    let content = loading.content();
    let hashes = content.built::<FileHashes>();
    for (id, def) in loading.rows::<PropDef>(&content) {
        let Footprint::Polygon {
            fitted_to: Some(fitted),
            ..
        } = &def.footprint
        else {
            continue;
        };
        let current = hashes
            .0
            .get(def.model.as_str())
            .map(|hash| hash.hash.as_str());
        if current != Some(fitted.0.as_str()) {
            let mut check = RowCheck::default();
            check.error(
                "/footprint/fitted_to",
                "stale footprint",
                "a footprint fitted to an older model",
                "a footprint fitted to the model as it is now: refit it in the editor",
            );
            loading.row_errors(id, check);
        }
    }
}

/// A material drawn in pictures of the game's lays them by its model's texture coordinates, its
/// wear by the second set, and turns a relief by its tangents: a model that draws the material
/// without them is reported at the prop.
pub fn check_pictured(loading: &mut Loading) {
    let content = loading.content();
    let infos = content.built::<GltfInfos>();
    for (id, def) in loading.rows::<PropDef>(&content) {
        let Some(info) = infos.0.get(def.model.as_str()) else {
            continue;
        };
        let mut check = RowCheck::default();
        for (name, material) in &def.materials {
            let material = material.get(&content);
            let pictured = material.color.is_some() || material.normal.is_some();
            if pictured && info.unmapped.contains(name) {
                check.error(
                    format!("/materials/{name}"),
                    "nothing to lay a picture by",
                    "a mesh drawn in the material without texture coordinates",
                    "a model whose meshes of the material all carry texture coordinates",
                );
            }
            if material.wear.is_some() && info.unworn.contains(name) {
                check.error(
                    format!("/materials/{name}"),
                    "nothing to lay wear by",
                    "a mesh drawn in the material without a second set of texture coordinates",
                    "a model whose meshes of the material all carry a second set",
                );
            }
            if material.normal.is_some() && info.untangented.contains(name) {
                check.error(
                    format!("/materials/{name}"),
                    "nothing to turn a relief by",
                    "a mesh drawn in the material without tangents",
                    "a model whose meshes of the material all carry tangents",
                );
            }
        }
        loading.row_errors(id, check);
    }
}

fn check_mesh(info: &GltfInfo, weight: Option<FileSize>, cx: &mut RowCheck) {
    if let Some(weight) = weight
        && weight > MAX_PROP_BYTES
    {
        cx.error(
            "",
            "model too heavy",
            weight,
            format!("at most {MAX_PROP_BYTES}"),
        );
    }
    cx.range("", info.triangles, 1, MAX_PROP_TRIANGLES, "triangles");
    cx.range("", info.materials.len(), 0, MAX_PROP_MATERIALS, "materials");
}

fn area_of(points: &[Pos<Meters>]) -> f64 {
    let count = points.len();
    (0..count)
        .map(|index| {
            let (a, b) = (points[index], points[(index + 1) % count]);
            a.x * b.y - b.x * a.y
        })
        .sum::<f64>()
        .abs()
        / 2.0
}

/// Whether no two edges of the polygon cross, edges meeting only where they share an end.
fn is_simple(points: &[Pos<Meters>]) -> bool {
    let count = points.len();
    let edge = |index: usize| (points[index], points[(index + 1) % count]);
    for a in 0..count {
        for b in a + 1..count {
            let adjacent = b == a + 1 || (a == 0 && b == count - 1);
            if adjacent {
                continue;
            }
            let (p1, p2) = edge(a);
            let (q1, q2) = edge(b);
            if segments_cross(p1, p2, q1, q2) {
                return false;
            }
        }
    }
    true
}

/// Whether two outlines share any ground: a corner of one lies within the other, or their edges
/// cross.
fn outlines_meet(a: &[Pos<Meters>], b: &[Pos<Meters>]) -> bool {
    a.iter().any(|&corner| inside_outline(b, corner))
        || b.iter().any(|&corner| inside_outline(a, corner))
        || edges(a).any(|(p1, p2)| edges(b).any(|(q1, q2)| segments_cross(p1, p2, q1, q2)))
}

/// Each edge of a polygon, from each corner to the next round it.
fn edges(points: &[Pos<Meters>]) -> impl Iterator<Item = (Pos<Meters>, Pos<Meters>)> + '_ {
    let count = points.len();
    (0..count).map(move |index| (points[index], points[(index + 1) % count]))
}

fn segments_cross(p1: Pos<Meters>, p2: Pos<Meters>, q1: Pos<Meters>, q2: Pos<Meters>) -> bool {
    let side = |a: Pos<Meters>, b: Pos<Meters>, c: Pos<Meters>| {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    };
    let (d1, d2) = (side(q1, q2, p1), side(q1, q2, p2));
    let (d3, d4) = (side(p1, p2, q1), side(p1, p2, q2));
    (d1 * d2 < 0.0) && (d3 * d4 < 0.0)
}

/// The point a leaf of `triangles` turns about, set in an opening passed through along `through`:
/// its edge on its low side across, halfway through its depth.
fn hinge_of(triangles: &[Triangle], through: CarveAxis) -> DVec3 {
    let (across, way) = (through.across(), through.way());
    let corners = triangles
        .iter()
        .flat_map(|triangle| triangle.corners)
        .map(|corner| corner.as_dvec3());
    let (low, near, far) = corners.fold(
        (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY),
        |(low, near, far), corner| {
            let along = corner.dot(way);
            (low.min(corner.dot(across)), near.min(along), far.max(along))
        },
    );
    if !low.is_finite() {
        return DVec3::ZERO;
    }
    across * low + way * ((near + far) / 2.0)
}

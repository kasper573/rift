use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use noise::{Fbm, MultiFractal, NoiseFn, Perlin};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use bevy::math::{DVec2, DVec3};

use crate::core::carve::{self, CarveAxis};
use crate::core::content::gltf::ModelTop;
use crate::core::content::gltf::{self, GltfInfo, MeshBounds, Triangle};
use crate::core::content::media::GltfInfos;
use crate::core::content::{
    AssetKind, Bundle, Content, ContentFile, ContentId, ContentProblem, DATA_PART, ErrorPlace,
    FileShape, FileSize, FileWriter, Loading, ModelRef, PartSpec, Parts, RowCheck, SchemaMark,
    fields_file, pieces_of, serial, without_extension,
};
use crate::core::geometry::{Capsule, corners, inside_outline};
use crate::core::ground::{HeightReads, Heightfield, LiquidReads, LiquidSurface};
use crate::core::math::{Offset, Pos, Rect, Rgb, Rng, Size, smoothstep};
use crate::core::render::world::gpu::arena::ColorVariety;
use crate::core::script::behaviour::behaving;
use crate::core::script::{Behaving, Bind, Facts, OwnerRow, ScriptSite, Vocabulary, owner_label};
use crate::core::spatial::SpatialIndex;
use crate::core::units::{Degrees, Meters, Seconds};
use crate::core::vfx::VfxPlay;
use crate::core::work::wait_for;
use crate::systems::area::automatic::{SKIP_REACH, nearest_pieces};
use crate::systems::area::lighting::{self, PointLightDef};
use crate::systems::area::material::MaterialId;
use crate::systems::area::script::OBJECT_RUNNER;
use crate::systems::area::sky::{SkyCondition, SkyNow};
use crate::systems::area::soundscape::SoundLoop;
use crate::systems::interact::ThingUse;
use crate::systems::liquid::ripples::RippleSource;
use crate::systems::resource::{Harvest, RESOURCE_RUNNER};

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
pub const MAX_DENSITY: f32 = 16.0;
pub const MIN_SCALE: f32 = 0.25;
pub const MAX_SCALE: f32 = 8.0;
/// How far a prop's foot may stand from the ground under it, below it or above.
pub const MAX_RISE: Meters = Meters(8.0);

/// The model a prop is, the file its path names.
pub const PROP_GLB: PartSpec = PartSpec::File {
    name: "",
    exts: AssetKind::Model.extensions(),
};

behaving! {
/// A thing that can stand in the world: a glTF model, the ground it takes up, the game's own
/// materials drawing those of its model's materials it names, and what it does for those round it.
/// One with no model of its own is seen as what it is based on, or is only a light or a sound.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropDef {
    #[serde(skip)]
    pub model: Option<ModelRef>,
    /// The game's material that draws each material of the model.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = crate::core::content::laid_as_group)]
    #[schemars(transform = SchemaMark::Blank.with("the model's own look"))]
    pub materials: BTreeMap<String, MaterialId>,
    /// The outlines on the ground nobody walks inside.
    #[schemars(title = "Outline")]
    #[serde(default, skip_serializing_if = "Footprint::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("nobody is stopped"))]
    pub footprint: Footprint,
    /// Whether it casts a shadow.
    pub shadow: bool,
    /// Whether it turns see-through when it hides a player from the camera.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub fade: bool,
    /// Whether it keeps the rain off the ground under it, as a roof or a dense canopy does.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub shelter: bool,
    /// What its foot rests on.
    pub stands: PropStance,
    /// The light it shines wherever it is placed, a way lays it or a building sets it in a wall:
    /// a lamp post's lantern, a window's glow. One scattered or grown shines none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub light: Option<PropLight>,
    /// The effects it plays over and over wherever it is seen, standing in an area, lying on the
    /// ground or held in a hand: the flame of a lantern, the glow of a crystal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub effects: Vec<PropEffect>,
    /// What is heard round it wherever it stands: a forge, a mill wheel, an oven.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub sound: Option<SoundLoop>,
    /// The rings it makes where it stands in liquid, as a shoal of fish or a spring does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("leaves water still"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub ripples: Option<RippleSource>,
    /// How far its instances vary in colour from one to the next, so no two stand alike.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("every one looks alike"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub varies: Option<ColorVariety>,
    /// How it goes into a wall as a door, a window or a gate: each wall that takes it is cut to
    /// its outline round it, so it stands in the wall with nothing open round it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub opening: Option<PropOpening>,
    /// Whether an opening may be cut into it, as into a wall.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    pub carvable: bool,
    /// How it is used: what is read over it and from how far.
    #[serde(default, rename = "use", skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub used: Option<ThingUse>,
    /// What it gives to whoever gathers from it. It is then laid as life, which brings it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub harvest: Option<Harvest>,
    /// How long one a step stands in the world stays there. One laid in an area stays for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("until a step removes it"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub lasts: Option<Seconds>,
}
}

/// The light a prop carries: a point at `at` of its footprint, in its own metres about its
/// origin as it faces, `height` above its foot, reaching `radius` around and flickering
/// `flicker` of the way between dark and full.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct PropLight {
    /// The colour of the light.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Start.with(Rgb::WHITE.0))]
    pub color: Rgb,
    /// How bright it shines.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Start.with(PropLight::BRIGHT))]
    pub brightness: f32,
    /// How far round it the light reaches.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Start.with(PropLight::REACHES))]
    pub radius: Meters,
    /// Where on the prop the light sits, seen from above.
    #[schemars(with = "serial::PosRow", extend("default" = serial::PosRow::ORIGIN))]
    #[serde(
        default,
        serialize_with = "serial::pos",
        deserialize_with = "serial::pos_from",
        skip_serializing_if = "is_foot"
    )]
    #[schemars(transform = SchemaMark::Blank.with("over its foot"))]
    pub at: Pos<Meters>,
    /// How high above the prop's foot the light sits.
    #[schemars(transform = SchemaMark::Essential.with(true))]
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
    /// How bright and how far a light shines while nobody has said.
    const BRIGHT: f32 = 1.0;
    const REACHES: f64 = 6.0;

    /// A light of `color`, `height` above `at` of its prop, that nobody has said more of.
    pub fn starting(color: Rgb, at: Pos<Meters>, height: Meters) -> PropLight {
        PropLight {
            color,
            brightness: PropLight::BRIGHT,
            radius: Meters(PropLight::REACHES),
            at,
            height,
            flicker: 0.0,
            when: None,
        }
    }

    /// The light as `placed` carries it in an area, its foot `over` the ground under it.
    pub fn carried(&self, placed: &PropPlacement, over: Meters) -> PointLightDef {
        let scale = f64::from(placed.scale);
        let aside = placed.yaw.rotate(self.at - Pos::origin()) * scale;
        PointLightDef {
            at: placed.at + aside,
            color: self.color,
            intensity: self.brightness,
            radius: self.radius,
            height: Meters(over.0 + self.height.0 * scale),
            flicker: self.flicker,
            when: self.when.clone(),
        }
    }
}

fn is_foot(at: &Pos<Meters>) -> bool {
    *at == Pos::origin()
}

/// What a prop's foot stands on.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropStance {
    /// The ground under its middle.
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

/// How a prop is set into a wall as a door or a window: what passes through it, which way, and
/// the part of it that swings.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct PropOpening {
    /// What it lets through, wherever the building that sets it in a wall says nothing else.
    #[schemars(extend("default" = LetsThrough::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub passes: LetsThrough,
    /// The sky it stands open under. It is shut while more than half of it doesn't hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("always"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub when: Option<SkyCondition>,
    /// The axis of its model one passes along to go through it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the way it is thinnest"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub through: Option<CarveAxis>,
    /// The node of its model that swings out of the way of bodies going through, while the rest of
    /// the model stands as it stood.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("whole model"))]
    pub leaf: Option<String>,
    /// The shape its model cuts, read from the model as the prop loads.
    #[serde(skip)]
    pub cut: OpeningCut,
}

/// The shape a prop set in a wall cuts through it, as its model gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct OpeningCut {
    /// The axis of the model one passes along to go through it.
    pub through: CarveAxis,
    /// Its model's outline seen along that axis, across and up the model: three corners or more in
    /// every prop that loads.
    pub outline: Vec<DVec2>,
    /// How far its model runs along that axis, either way.
    pub deep: f64,
    /// A point of the upright line its leaf turns about: the leaf's edge on its low side across,
    /// halfway through its depth.
    pub hinge: DVec3,
}

impl Default for OpeningCut {
    fn default() -> OpeningCut {
        OpeningCut {
            through: CarveAxis::Z,
            outline: Vec::new(),
            deep: 0.0,
            hinge: DVec3::ZERO,
        }
    }
}

impl PropOpening {
    /// What passes through it, and when.
    pub fn passes(&self) -> OpeningPasses {
        OpeningPasses {
            lets: self.passes,
            when: self.when.clone(),
        }
    }

    /// The shape a model of `triangles` within `bounds` cuts, its leaf made of `leaf`.
    fn cut_by(&self, bounds: MeshBounds, triangles: &[Triangle], leaf: &[Triangle]) -> OpeningCut {
        let axis = self.through.unwrap_or_else(|| thinnest(bounds));
        let way = axis.way();
        OpeningCut {
            through: axis,
            outline: carve::outline_of(triangles, axis).unwrap_or_default(),
            deep: triangles
                .iter()
                .flat_map(|triangle| triangle.corners)
                .map(|corner| corner.as_dvec3().dot(way).abs())
                .fold(0.0, f64::max),
            hinge: hinge_of(leaf, axis),
        }
    }
}

/// The level axis a model within `bounds` is thinnest along.
pub fn thinnest(bounds: MeshBounds) -> CarveAxis {
    let size = bounds.max - bounds.min;
    if size.x < size.z {
        CarveAxis::X
    } else {
        CarveAxis::Z
    }
}

/// What an opening set in a wall lets through.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LetsThrough {
    /// Everyone: a gap anyone walks through.
    #[default]
    Open,
    /// Only sight, and nobody: a window.
    Sight,
    /// Nobody and nothing: it looks like a door and is a wall.
    Shut,
}

/// What passes through an opening set in a wall, and the sky it passes under, for one that is
/// shut without it: a shop that keeps its hours.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct OpeningPasses {
    pub lets: LetsThrough,
    pub when: Option<SkyCondition>,
}

impl OpeningPasses {
    /// Whether a body goes through it under any sky.
    pub fn bodies(&self) -> bool {
        self.lets == LetsThrough::Open && self.when.is_none()
    }

    /// Whether a line of reach goes through it under any sky.
    pub fn lines(&self) -> bool {
        self.lets != LetsThrough::Shut && self.when.is_none()
    }

    /// The sky a body goes through it under, for one that is shut to bodies without it.
    pub fn bodies_when(&self) -> Option<&SkyCondition> {
        self.when
            .as_ref()
            .filter(|_| self.lets == LetsThrough::Open)
    }

    /// The sky a line of reach goes through it under, for one that is shut to it without.
    pub fn lines_when(&self) -> Option<&SkyCondition> {
        self.when
            .as_ref()
            .filter(|_| self.lets != LetsThrough::Shut)
    }
}

/// A vfx a prop plays over and over, under the sky its condition holds in or always: a fire's
/// flames by night, butterflies over a bush by day.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct PropEffect {
    /// The effect that plays, on what part of it, and the effect's own values.
    pub play: VfxPlay,
    /// The point of the model it plays at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("at the effect's own point of the model, else its foot"))]
    pub at: Option<EffectPoint>,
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

/// A point of a prop's model, in its own metres about its foot.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct EffectPoint {
    /// How far east of its foot.
    pub x: Meters,
    /// How far south of its foot.
    pub y: Meters,
    /// How high over its foot.
    pub height: Meters,
}

/// The ground a prop takes up, in its own metres around its origin; nobody walks there. Its simple
/// polygons together are the footprint, each going round its corners: an arch takes the ground
/// under each leg and not between them.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Footprint(
    #[schemars(with = "Vec<Vec<serial::PosRow>>")]
    #[serde(
        serialize_with = "serial::parts",
        deserialize_with = "serial::parts_from"
    )]
    pub Vec<Vec<Pos<Meters>>>,
);

impl PropDef {
    /// The room it takes standing: as tall as its model, and as wide as the ground it takes up,
    /// so a tree is its trunk rather than its crown. One taking no ground is as wide as its model.
    pub fn body(&self, content: &Content) -> Capsule {
        let bounds = self.info(content).map(|model| model.bounds);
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

    /// Whether a wall can be cut for it, as for a door or a window.
    pub fn goes_into_a_wall(&self) -> bool {
        self.opening.is_some()
    }

    /// Whether nothing of it is seen or heard but the light it shines.
    pub fn is_only_light(&self) -> bool {
        self.model.is_none()
            && self.light.is_some()
            && self.sound.is_none()
            && self.effects.is_empty()
            && self.ripples.is_none()
    }

    /// Its model seen from above, for one that snaps to what lies under it.
    pub(super) fn snapping(&self, content: &Content) -> Option<Arc<ModelTop>> {
        let info = (self.stands == PropStance::Snap).then(|| self.info(content))?;
        Some(info?.top.clone())
    }

    /// What its model holds: none for one that is only a light or a sound.
    pub fn info<'c>(&self, content: &'c Content) -> Option<&'c GltfInfo> {
        let model = self.model.as_ref()?;
        content.built::<GltfInfos>().0.get(model.as_str())
    }
}

impl Bundle for PropDef {
    const PARTS: &'static [PartSpec] = &[PROP_GLB];

    fn read_parts(&mut self, parts: &mut Parts) {
        let mut base = parts.of_base();
        let own = parts.file(PROP_GLB).is_some();
        let kept = match &mut base {
            Some(base) if !own => base,
            _ => &mut *parts,
        };
        let Some(glb) = kept.file(PROP_GLB) else {
            if self.light.is_none() && self.sound.is_none() {
                let last = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
                let (data, bundle) = (last(&parts.path(DATA_PART)), last(parts.bundle()));
                parts.error(
                    DATA_PART,
                    ErrorPlace::WholeFile,
                    ContentProblem::new(
                        "missing file",
                        format!("{data} has no {bundle}.glb beside it"),
                        "a model, a prop to be based on, a light or a sound",
                    )
                    .gap(),
                );
            } else if self.opening.is_some() {
                let mut cx = RowCheck::default();
                cx.error(
                    "/opening",
                    CUTS_NOTHING,
                    "no model to cut a wall to",
                    "a prop with a model",
                );
                parts.config_errors(cx);
            }
            return;
        };
        self.model = Some(ModelRef::new(kept.path(glb)));
        let read = kept.gltf_info(glb);
        if let Some(opening) = &mut self.opening
            && let Some((info, _)) = &read
            && let Some(bytes) = kept.bytes(glb)
            && let Ok(triangles) = gltf::triangles(&bytes)
        {
            let leaf = match &opening.leaf {
                Some(node) => gltf::triangles_under(&bytes, node).unwrap_or_default(),
                None => triangles.clone(),
            };
            opening.cut = opening.cut_by(info.bounds, &triangles, &leaf);
            if opening.cut.outline.is_empty() {
                let mut cx = RowCheck::default();
                cx.error(
                    "/opening",
                    CUTS_NOTHING,
                    "a model with no width or no height, seen the way one goes through it",
                    "a model that stands up and is wide that way, or another way through",
                );
                parts.config_errors(cx);
            }
        }
        let Some((info, weight)) = read else {
            return;
        };
        let mut cx = RowCheck::default();
        if own {
            check_mesh(&info, weight, &mut cx);
        }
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

    fn write_parts(&self, _: &str, _: &mut FileWriter) -> std::io::Result<()> {
        Ok(())
    }
}

impl ContentFile for PropDef {
    const TABLE: &'static str = "prop";
    const SHAPE: FileShape = FileShape::Media(AssetKind::Model);
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.count("/effects", self.effects.len(), 0, MAX_EFFECTS, "vfx");
        if let Some(light) = &self.light {
            lighting::check_point(
                "/light",
                cx,
                (light.brightness, light.radius, light.height, light.flicker),
            );
        }
        if let Some(sound) = &self.sound {
            sound.check(
                "/sound",
                (super::place::NEAREST_HEARD, super::place::FARTHEST_HEARD),
                cx,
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
        if let Some(used) = &self.used {
            used.check("/use", cx);
        }
        if let Some(harvest) = &self.harvest {
            harvest.check("/harvest", cx);
        }
        if let Some(lasts) = self.lasts {
            cx.at_least("/lasts", lasts.0, 1.0, "seconds");
        }
        let Footprint(outlines) = &self.footprint;
        cx.count(
            "/footprint",
            outlines.len(),
            0,
            MAX_POLYGON_PARTS,
            "outlines",
        );
        for (index, points) in outlines.iter().enumerate() {
            let pointer = format!("/footprint/{index}");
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

impl Footprint {
    pub fn is_none(&self) -> bool {
        self.0.is_empty()
    }

    /// The ground a model of `triangles` takes from a walker who stands `tall`: a polygon round
    /// every connected piece of it the walker would meet, however little of it touches the ground.
    /// A model of more pieces than a footprint holds keeps the widest. None for a model with no
    /// ground to stand on.
    pub fn fitted(triangles: &[Triangle], tall: Meters) -> Option<Footprint> {
        let mut parts: Vec<Vec<Pos<Meters>>> = gltf::footing(triangles, tall)
            .into_iter()
            .map(|points| {
                let step = points.len().div_ceil(MAX_POLYGON_POINTS);
                points.into_iter().step_by(step).collect()
            })
            .collect();
        parts.sort_by(|a, b| area_of(b).total_cmp(&area_of(a)));
        parts.truncate(MAX_POLYGON_PARTS);
        (!parts.is_empty()).then_some(Footprint(parts))
    }

    /// Whether `point` lies on the footprint of a prop standing at `at`, turned by `yaw` and
    /// `scale` times its size.
    pub fn covers(&self, at: Pos<Meters>, yaw: Degrees, scale: f32, point: Pos<Meters>) -> bool {
        let local = Degrees(-yaw.0).rotate(point - at) / f64::from(scale).max(f64::EPSILON);
        self.0
            .iter()
            .any(|points| inside_outline(points, Pos::origin() + local))
    }

    /// The corners of each part of the footprint as placed, going round it; none for a prop taking
    /// no ground.
    pub fn outlines(&self, at: Pos<Meters>, yaw: Degrees, scale: f32) -> Vec<Vec<Pos<Meters>>> {
        let place = |local: Pos<Meters>| at + yaw.rotate(local.to_vector() * f64::from(scale));
        self.0
            .iter()
            .map(|points| points.iter().map(|point| place(*point)).collect())
            .collect()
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
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PropPlacement {
    pub prop: PropId,
    #[serde(serialize_with = "serial::pos")]
    pub at: Pos<Meters>,
    #[serde(skip_serializing_if = "Degrees::is_zero")]
    pub yaw: Degrees,
    #[serde(skip_serializing_if = "serial::is_one_f32")]
    pub scale: f32,
    #[serde(skip_serializing_if = "Meters::is_zero")]
    pub rise: Meters,
}

/// Props strewn over ground, and how thickly: `per_square_meter` of them, each one of `props`,
/// turned any way and sized within `size`, laid out the same from `seed` on every machine.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Scatter {
    /// The props strewn, picked among at random.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Ready.with(true))]
    pub props: Vec<PropId>,
    /// How thickly they are strewn.
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    pub per_square_meter: f32,
    /// The range of sizes they are strewn at, 1 the model's own.
    #[schemars(extend("default" = SizeRange::default()))]
    #[serde(default, skip_serializing_if = "SizeRange::is_default")]
    pub size: SizeRange,
    /// How it grows where liquid lies over the ground: without it, it grows on dry ground alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wading: Option<Wading>,
    /// Changes where each one lies.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
}

/// A scatter over a patch of an area: strewn within `outline`, but for the pieces nearest the
/// places it leaves one out at.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Strewn {
    pub scatter: Scatter,
    #[serde(serialize_with = "serial::points")]
    pub outline: Vec<Pos<Meters>>,
    #[serde(serialize_with = "serial::points")]
    pub left_out: Vec<Pos<Meters>>,
}

/// How a strewn kind grows where liquid lies over the ground, as reeds and rushes do: in clumps
/// about `clumps` wide, dense within them and none between, fewer and smaller as the liquid
/// deepens, until none grow where it lies `deepest` deep; and on the dry ground beside the liquid
/// in its clumps, as thickly as `ashore` of how thickly it grows in them.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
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

/// The sizes copies of a prop are drawn between, as times its model's own: written as the two.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f32; 2]", into = "[f32; 2]")]
#[schemars(with = "[f32; 2]")]
pub struct SizeRange {
    /// The smallest a copy is, as a share of the prop's own size.
    pub min: f32,
    /// The largest a copy is, as a share of the prop's own size.
    pub max: f32,
}

crate::two_ends!(SizeRange { min, max }: f32);

impl Default for SizeRange {
    fn default() -> SizeRange {
        SizeRange { min: 1.0, max: 1.0 }
    }
}

impl SizeRange {
    pub fn is_default(&self) -> bool {
        *self == SizeRange::default()
    }

    /// Holds the range at `pointer` to lie within `least` and `most`, the smaller size first.
    pub fn check(&self, pointer: &str, (least, most): (f32, f32), cx: &mut RowCheck) {
        let what = "times the model's size,";
        cx.range(
            format!("{pointer}/0"),
            self.min,
            least,
            self.max.min(most),
            what,
        );
        cx.range(
            format!("{pointer}/1"),
            self.max,
            self.min.max(least),
            most,
            what,
        );
    }
}

impl Scatter {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match self.props.len() {
            0 => cx.gap(
                format!("{pointer}/props"),
                "a scatter of nothing",
                "a prop to strew",
            ),
            props => cx.count(format!("{pointer}/props"), props, 1, 16, "props"),
        }
        cx.above_up_to(
            format!("{pointer}/per_square_meter"),
            self.per_square_meter,
            0.0,
            MAX_DENSITY,
            "props per square metre,",
        );
        self.size
            .check(&format!("{pointer}/size"), (MIN_SCALE, MAX_SCALE), cx);
        if let Some(wading) = &self.wading {
            wading.check(&format!("{pointer}/wading"), cx);
        }
    }
}

impl Strewn {
    /// Holds the patch, whose outline is at `pointer`, to strewing no more props than one may.
    pub fn check_count(&self, pointer: &str, cx: &mut RowCheck) {
        let count = self.count();
        if count > MAX_STREWN {
            cx.error(
                pointer,
                "too many props",
                format!("{count} props over {:.0} m²", area_of(&self.outline)),
                format!("{count} props here. At most {MAX_STREWN} from one outline."),
            );
        }
    }

    /// How far from `at` the nearest prop it draws stands, leaving none out: none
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

    /// `scatter` over the box `region`.
    pub fn over(region: Rect<Meters>, scatter: Scatter) -> Strewn {
        Strewn {
            scatter,
            outline: corners(region).to_vec(),
            left_out: Vec::new(),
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
        f64::from(self.scatter.per_square_meter)
    }

    /// The props the patch strews, the same for the same seed on every machine, but for those
    /// `clearing` leaves out: each is drawn all the same, so leaving one out moves no other.
    pub fn expand<'a>(
        &'a self,
        clearing: &'a StrewClearing,
    ) -> impl Iterator<Item = PropPlacement> + 'a {
        let wades = Wades::new(self.scatter.wading, self.scatter.seed);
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
        let wades = Wades::new(self.scatter.wading, self.scatter.seed);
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
        let wades = Wades::new(self.scatter.wading, self.scatter.seed);
        self.drawn()
            .filter(move |placed| within(placed.at))
            .filter_map(move |placed| {
                let grows = now.lets_grow(&placed, &wades);
                (grows != before.lets_grow(&placed, &wades)).then_some((placed.at, grows))
            })
    }

    /// Every prop the patch draws, those the ground kept clear leaves out among them: drawn
    /// over the box round its outline as thickly as it says, and kept where they fall
    /// inside the outline, so every stretch of it is strewn alike.
    fn drawn(&self) -> impl Iterator<Item = PropPlacement> + '_ {
        let hidden = nearest_pieces(&self.left_out, self.drawn_whole().map(|placed| placed.at));
        self.drawn_whole()
            .enumerate()
            .filter(move |(index, _)| !hidden.contains(index))
            .map(|(_, placed)| placed)
    }

    /// Every prop the patch draws, leaving none out.
    fn drawn_whole(&self) -> impl Iterator<Item = PropPlacement> + '_ {
        let scatter = &self.scatter;
        let mut rng = Rng::new(scatter.seed);
        let bounds = self.bounds();
        let draws = (bounds.area() * self.per_square_meter()).ceil().max(0.0) as u32;
        (0..draws).filter_map(move |_| {
            let prop = *rng.choose(&scatter.props)?;
            let at = bounds.origin
                + Offset::new(
                    f64::from(rng.rand_float()) * bounds.size.width,
                    f64::from(rng.rand_float()) * bounds.size.height,
                );
            let yaw = Degrees(rng.rand_float() * 360.0);
            let scale = scatter.size.min + rng.rand_float() * (scatter.size.max - scatter.size.min);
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

impl StrewClearing {
    /// What it clears, told in an order of its own whatever ids its props go by.
    pub(super) fn told(&self) -> String {
        let StrewClearing {
            taken,
            index: _,
            strewn,
            // The area's own.
            ground: _,
            left_out,
        } = self;
        format!("{taken:?} {:?} {left_out:?}", pieces_of(strewn))
    }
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
        (heights, liquid): (HeightReads<'_>, LiquidReads<'_>),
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
            ground: (!liquid.grid().is_dry())
                .then(|| (heights.grid().clone(), liquid.grid().clone())),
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
        let depth = self.depth_at(|heights, liquid| {
            let surface = liquid.surface_over(heights, placed.at)?;
            Some(Meters(surface.0 - heights.height_at(placed.at).0))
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
        let depth = self.depth_at(|heights, liquid| {
            let surface = liquid.surface_over_spacing(heights, placed.at, spacing)?;
            Some(Meters(
                surface.0 - heights.height_at_spacing(placed.at, spacing).0,
            ))
        });
        wades.grows(placed.at, depth) && self.keeps_clear(placed)
    }

    /// How deep the liquid stands where something grows, as `read` reads it: whole, since what
    /// grows is worked out once and kept, whoever first asks for it.
    fn depth_at(
        &self,
        read: impl FnOnce(HeightReads<'_>, LiquidReads<'_>) -> Option<Meters>,
    ) -> Option<Meters> {
        let (heights, liquid) = self.ground.as_ref()?;
        wait_for(|off| read(heights.whole(off), liquid.whole(off)))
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
        let around = |outline: &[Pos<Meters>]| Rect::from_points(outline.iter().copied());
        let only_in = move |one: &'a StrewClearing, other: &'a StrewClearing| {
            one.taken
                .iter()
                .map(move |outline| (outline, around(outline)))
                .filter(|(outline, ground)| {
                    let mut near = other.index.within(*ground);
                    !near.any(|index| other.taken[index] == **outline)
                })
                .map(|(_, ground)| ground)
        };
        let left_out = (self.left_out.iter())
            .filter(|at| !before.left_out.contains(at))
            .chain((before.left_out.iter()).filter(|at| !self.left_out.contains(at)))
            .map(|at| Rect::new(*at, Size::zero()));
        only_in(before, self)
            .chain(only_in(self, before))
            .chain(left_out)
    }
}

/// A model saved by another program since it was last taken in is told of: its glow, its lift and
/// its outline may no longer be what they were.
pub fn check_taken_in(loading: &mut Loading) {
    let content = loading.content();
    for (id, def) in loading.rows::<PropDef>(&content) {
        let own = |model: &&ModelRef| without_extension(model.as_str()) == Some(id.path(&content));
        let Some(info) = (def.model.as_ref().filter(own)).and(def.info(&content)) else {
            continue;
        };
        if info.signed {
            continue;
        }
        let expected = if def.footprint.is_none() {
            "Open it in the editor."
        } else {
            "Open it in the editor. Its outline may not fit the model."
        };
        loading.row_warning(
            id,
            "",
            ContentProblem::new(
                "not taken in",
                "saved by another program and not taken in yet",
                expected,
            ),
        );
    }
}

/// A material drawn in pictures of the game's lays them by its model's texture coordinates, its
/// wear by the second set, and turns a relief by its tangents: a model that draws the material
/// without them is reported at the prop.
pub fn check_pictured(loading: &mut Loading) {
    let content = loading.content();
    for (id, def) in loading.rows::<PropDef>(&content) {
        let Some(info) = def.info(&content) else {
            continue;
        };
        let mut check = RowCheck::default();
        for (name, material) in &def.materials {
            let material = material.get(&content);
            let pictured = material.picture.is_some() || material.relief.is_some();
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
            if material.relief.is_some() && info.untangented.contains(name) {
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

/// The rule an opening breaks whose model leaves no hole in the wall that takes it.
const CUTS_NOTHING: &str = "an opening that cuts nothing";

fn check_mesh(info: &GltfInfo, weight: FileSize, cx: &mut RowCheck) {
    if weight > MAX_PROP_BYTES {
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

/// Holds the outline at `pointer`, drawn on the ground, to a polygon of at most `most` corners
/// whose edges never cross.
pub(super) fn check_outline(
    pointer: &str,
    outline: &[Pos<Meters>],
    most: usize,
    cx: &mut RowCheck,
) {
    cx.count(pointer, outline.len(), MIN_POLYGON_POINTS, most, "corners");
    if outline.len() >= MIN_POLYGON_POINTS && !is_simple(outline) {
        cx.error(
            pointer,
            "outline crosses itself",
            "edges that cross",
            "The outline crosses itself.",
        );
    }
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

impl PropDef {
    /// The file of its model, where it has one.
    pub fn model_file(&self) -> Option<&str> {
        self.model.as_ref().map(ModelRef::as_str)
    }

    /// What players read over it.
    pub fn title(&self) -> Option<&str> {
        self.used.as_ref()?.title.as_deref()
    }

    /// What `prop`, this prop, does as where one stands that an area doesn't place: as a resource,
    /// where it is gathered from.
    pub fn owner_row(&self, prop: PropId) -> OwnerRow {
        OwnerRow {
            kind: match self.harvest {
                Some(_) => RESOURCE_RUNNER,
                None => OBJECT_RUNNER,
            },
            table: PropDef::TABLE,
            row: prop.raw(),
            object: None,
        }
    }
}

/// Where a prop says what it does.
pub fn does_site(content: &Content, row: OwnerRow) -> ScriptSite {
    ScriptSite {
        file: fields_file(row.id::<PropDef>().path(content)),
        pointer: String::new(),
    }
}

pub(super) fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.binder(bind);
}

fn bind(loading: &mut Loading, content: &Content, bind: &mut Bind) {
    for (id, def) in loading.rows::<PropDef>(content) {
        let row = def.owner_row(id);
        let behaving = Behaving {
            content,
            row,
            site: does_site(content, row),
            label: owner_label(id.path(content), None),
            identity: id.identity(content).to_owned(),
            inputs: BTreeMap::new(),
            facts: Facts::default(),
        };
        if !bind.behave(&behaving, &def.behaviour()) {
            loading.fail(id);
        }
    }
}

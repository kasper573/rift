//! What a part is painted with: a base texture, and masks marking where each of its skeleton's
//! tints paints over it.

use std::collections::{BTreeSet, HashMap};

use bevy::math::Vec2;
use image::RgbaImage;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::part::{ModelPartDef, ModelPartId};
use super::skeleton::{Colours, SkeletonDef, SkeletonId, TintName};
use crate::core::content::ImageRef;
use crate::core::content::gltf;
use crate::core::content::media::ImageSizes;
use crate::core::content::{
    Content, ContentFile, ContentId, FileHashes, Loading, RowCheck, SchemaMark, serial,
};
use crate::core::render::world::paint::{Paint, PaintLayer};

pub type BodyMaterialId = ContentId<BodyMaterialDef>;

/// A base texture, and masks over it the size of the base: each channel of a mask marks where one
/// of `skeleton`'s tints paints over the base, and the tints paint in the order the skeleton lists
/// them.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyMaterialDef {
    /// The skeleton whose tints the masks paint.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub skeleton: SkeletonId,
    /// The picture everything else is painted over.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub base: ImageRef,
    /// Pictures marking where each tint paints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<MaterialMask>,
}

/// An image marking, in each of its channels, where one tint paints: in white, or in black when
/// it is `inverted`.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialMask {
    /// A picture the size of the base, its channels marking where tints paint.
    pub image: ImageRef,
    /// Whether the dark parts of the mask are painted instead of the bright ones.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub inverted: bool,
    /// The tint painted where the red channel marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("paints nothing"))]
    pub r: Option<TintName>,
    /// The tint painted where the green channel marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("paints nothing"))]
    pub g: Option<TintName>,
    /// The tint painted where the blue channel marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("paints nothing"))]
    pub b: Option<TintName>,
    /// The tint painted where the alpha channel marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("paints nothing"))]
    pub a: Option<TintName>,
}

const CHANNELS: [&str; 4] = ["r", "g", "b", "a"];

impl MaterialMask {
    /// Whether `channel` of this mask, as `picture`, paints at `spot` on the picture, as the
    /// texture coordinates of a mesh name it: past halfway.
    fn paints_at(&self, picture: &RgbaImage, channel: usize, spot: Vec2) -> bool {
        let (width, height) = picture.dimensions();
        let across = |at: f32, size: u32| ((at.rem_euclid(1.0) * size as f32) as u32).min(size - 1);
        let value = picture
            .get_pixel(across(spot.x, width), across(spot.y, height))
            .0[channel];
        (value >= 128) != self.inverted
    }

    /// Each channel that paints a tint, by its place in a pixel, red first.
    pub fn painting(&self) -> impl Iterator<Item = (usize, &TintName)> {
        [&self.r, &self.g, &self.b, &self.a]
            .into_iter()
            .enumerate()
            .filter_map(|(channel, tint)| Some((channel, tint.as_ref()?)))
    }
}

impl BodyMaterialDef {
    /// The material painted for a body of `skeleton` in `colours`: each tint the skeleton lists,
    /// in its order, laid in its colour wherever a mask's channel marks it.
    pub fn paint(&self, skeleton: &SkeletonDef, colours: &Colours) -> Paint {
        let colours = colours.over(&skeleton.tint_colours());
        let layers = skeleton
            .tints
            .iter()
            .flat_map(|tint| {
                self.masks
                    .iter()
                    .flat_map(move |mask| {
                        mask.painting()
                            .filter(move |(_, painted)| **painted == tint.name)
                            .map(move |(channel, _)| (mask, channel))
                    })
                    .map(|(mask, channel)| PaintLayer {
                        mask: mask.image.path(),
                        channel,
                        inverted: mask.inverted,
                        colour: colours.0.get(&tint.name).copied().unwrap_or(tint.colour),
                        metal: tint.metal,
                    })
            })
            .collect();
        Paint {
            base: self.base.path(),
            layers,
        }
    }
}

impl ContentFile for BodyMaterialDef {
    const TABLE: &'static str = "body_material";
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        let mut painted = BTreeSet::new();
        for (index, mask) in self.masks.iter().enumerate() {
            for (channel, tint) in mask.painting() {
                if !painted.insert(tint) {
                    cx.error(
                        format!("/masks/{index}/{}", CHANNELS[channel]),
                        "tint twice",
                        tint.as_str(),
                        "every tint painted by one channel",
                    );
                }
            }
        }
    }
}

/// The tints each part shows, by its id: those its material's masks paint under the middle of any
/// of its triangles, as its meshes lay them on the picture. Only parts that loaded show any.
pub struct ShownTints(Vec<BTreeSet<TintName>>);

impl ShownTints {
    /// The tints `part` shows.
    pub fn of(content: &Content, part: ModelPartId) -> &BTreeSet<TintName> {
        static NONE: BTreeSet<TintName> = BTreeSet::new();
        content
            .built::<ShownTints>()
            .0
            .get(part.index())
            .unwrap_or(&NONE)
    }
}

/// Finds the tints each part that loaded shows, reading its meshes and its material's masks: anew
/// only for the parts the earlier thorough load can't say of.
pub fn find_shown(loading: &mut Loading) {
    let content = loading.content();
    let folder = loading.folder();
    let before = ShownBefore::of(loading, &content);
    let (kept, anew): (Vec<_>, Vec<_>) = loading
        .rows::<ModelPartDef>(&content)
        .into_iter()
        .partition(|(id, part)| {
            before
                .as_ref()
                .is_some_and(|before| before.holds(loading, &content, *id, part))
        });
    let masks: Vec<String> = anew
        .iter()
        .filter_map(|(_, part)| part.material)
        .flat_map(|material| {
            material
                .get(&content)
                .masks
                .iter()
                .map(|mask| mask.image.path())
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let pictures: HashMap<String, RgbaImage> = loading
        .each(masks, |path| {
            let picture = folder
                .read(&path)
                .ok()
                .and_then(|bytes| image::load_from_memory(&bytes).ok())?
                .to_rgba8();
            Some((path, picture))
        })
        .into_iter()
        .flatten()
        .collect();
    let shown = loading.each(anew, |(id, part)| {
        let Some(material) = part.material else {
            return (id, BTreeSet::new());
        };
        let masks = &material.get(&content).masks;
        let meshes = part.meshes.iter().chain(part.builds.values().flatten());
        let spots: Vec<Vec2> = meshes
            .filter_map(|mesh| folder.read(mesh.as_str()).ok())
            .filter_map(|bytes| gltf::triangle_spots(&bytes).ok())
            .flatten()
            .collect();
        let tints = masks
            .iter()
            .filter_map(|mask| Some((mask, pictures.get(mask.image.as_str())?)))
            .flat_map(|(mask, picture)| {
                mask.painting()
                    .filter(|(channel, _)| {
                        spots
                            .iter()
                            .any(|spot| mask.paints_at(picture, *channel, *spot))
                    })
                    .map(|(_, tint)| tint.clone())
                    .collect::<Vec<_>>()
            })
            .collect();
        (id, tints)
    });
    let mut tints = vec![BTreeSet::new(); content.ids::<ModelPartDef>().count()];
    for (id, shown) in shown {
        tints[id.index()] = shown;
    }
    if let Some(before) = &before {
        for (id, _) in kept {
            tints[id.index()] = ShownTints::of(&before.earlier, id).clone();
        }
    }
    loading.built(ShownTints(tints));
}

/// Every tint a material's masks paint is one of its skeleton's, and every mask is the size of
/// its base.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let sizes = content.built::<ImageSizes>();
    for (id, material) in loading.rows::<BodyMaterialDef>(&content) {
        let skeleton = material.skeleton.get(&content);
        let mut check = RowCheck::default();
        let base = sizes.0.get(material.base.as_str()).copied();
        for (index, mask) in material.masks.iter().enumerate() {
            for (channel, tint) in mask.painting() {
                check_tint(
                    &content,
                    skeleton,
                    material.skeleton,
                    tint,
                    &format!("/masks/{index}/{}", CHANNELS[channel]),
                    &mut check,
                );
            }
            let size = sizes.0.get(mask.image.as_str()).copied();
            if let (Some(base), Some(size)) = (base, size)
                && size != base
            {
                check.error(
                    format!("/masks/{index}/image"),
                    "wrong size",
                    format!("{} × {} px", size.0, size.1),
                    format!("{} × {} px, the size of the base", base.0, base.1),
                );
            }
        }
        loading.row_errors(id, check);
    }
}

/// Every tint `colours` names is one of `skeleton`'s.
pub fn check_colours(
    content: &Content,
    skeleton: SkeletonId,
    colours: &Colours,
    pointer: &str,
    cx: &mut RowCheck,
) {
    let def = skeleton.get(content);
    for tint in colours.0.keys() {
        check_tint(
            content,
            def,
            skeleton,
            tint,
            &format!("{pointer}/{tint}"),
            cx,
        );
    }
}

fn check_tint(
    content: &Content,
    def: &SkeletonDef,
    skeleton: SkeletonId,
    tint: &TintName,
    pointer: &str,
    cx: &mut RowCheck,
) {
    if !def.tints.iter().any(|known| known.name == *tint) {
        let names: Vec<TintName> = def.tints.iter().map(|known| known.name.clone()).collect();
        cx.error(
            pointer,
            "unknown tint",
            tint.as_str(),
            super::model::expected_name("tints", &names, skeleton.path(content)),
        );
    }
}

/// The tints the earlier thorough load found each part shows, and the files both loads hashed.
struct ShownBefore {
    earlier: Content,
}

impl ShownBefore {
    fn of(loading: &Loading, content: &Content) -> Option<ShownBefore> {
        let earlier = loading.passed_earlier()?;
        (earlier.has_built::<ShownTints>() && content.has_built::<FileHashes>()).then(|| {
            ShownBefore {
                earlier: earlier.clone(),
            }
        })
    }

    /// Whether `part` shows what it showed: it and its material are the rows the earlier load
    /// read, and its meshes and its masks' pictures hash as they did.
    fn holds(
        &self,
        loading: &Loading,
        content: &Content,
        id: ModelPartId,
        part: &ModelPartDef,
    ) -> bool {
        let (was, now) = (
            &self.earlier.built::<FileHashes>().0,
            &content.built::<FileHashes>().0,
        );
        let alike = |path: &str| {
            now.get(path)
                .is_some_and(|hash| was.get(path) == Some(hash))
        };
        let mut meshes = part.meshes.iter().chain(part.builds.values().flatten());
        loading.kept(content, id)
            && meshes.all(|mesh| alike(mesh.as_str()))
            && part.material.is_none_or(|material| {
                loading.kept(content, material)
                    && material
                        .get(content)
                        .masks
                        .iter()
                        .all(|mask| alike(&mask.image.path()))
            })
    }
}

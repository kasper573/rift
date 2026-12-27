//! The material every mesh of the world is drawn with: bevy's standard lighting over the model's
//! own colours, a rough dielectric with a faint sheen, and a face marked as glowing shining unlit.
//! A material its model makes let light through is glass, and keeps the model's own finish.
//! A prop may have the game draw some of its materials in place of that look, each named by its
//! material: in pictures of the game's own, by a shader of the game's, or both.

use std::sync::Arc;

use bevy::asset::{AssetPath, RenderAssetUsages, embedded_path};
use bevy::ecs::system::SystemParam;
use bevy::ecs::system::SystemState;
use bevy::gltf::{Gltf, GltfAssetLabel, GltfMaterial, GltfMaterialName};
use bevy::image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline,
};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError,
    TextureDimension, TextureFormat,
};
use bevy::render::storage::ShaderBuffer;
use bevy::shader::{Shader, ShaderRef};
use bevy::tasks::futures::check_ready;
use bevy::world_serialization::WorldInstanceReady;

use image::imageops::{self, FilterType};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::gpu::clearing::CLEARING_BUFFER;
use super::gpu::upload;
use super::shine::SHINE_BUFFER;
use crate::core::assets;
use crate::core::render::Look;
use crate::core::vfx::board::ShaderBoardImage;
use crate::core::vfx::shader::PARAMS_BYTES;
use crate::core::vfx::uniform::{ParamsUniform, SiteUniform, VfxShaderKey};
use crate::core::work::{Work, WorkKind, WorkStep, WorkTask};

/// A material's pictures scaled to the size they are drawn at.
pub static SCALING: WorkKind = WorkKind::new("Scaling textures", WorkStep::Preparing);

pub type WorldMaterial = ExtendedMaterial<StandardMaterial, WorldLook>;

/// The textures a material draws with, as a glTF model sets them.
pub fn textures(material: &StandardMaterial) -> impl Iterator<Item = &Handle<Image>> {
    [
        &material.base_color_texture,
        &material.emissive_texture,
        &material.metallic_roughness_texture,
        &material.normal_map_texture,
        &material.occlusion_texture,
    ]
    .into_iter()
    .flatten()
}

/// How the world draws a mesh beyond its standard material, which has none of these: the game's
/// shader where one draws the mesh, with its parameters, the shader board it reads and
/// the site its prelude reads, and the wear laid over its colours.
#[derive(Asset, AsBindGroup, Clone, Debug, TypePath)]
#[bind_group_data(WorldLookKey)]
pub struct WorldLook {
    #[uniform(101)]
    pub params: ParamsUniform,
    #[texture(102, sample_type = "float", filterable = false)]
    pub board: Handle<Image>,
    #[uniform(103)]
    pub site: SiteUniform,
    #[texture(104)]
    #[sampler(105)]
    pub wear_mask: Option<Handle<Image>>,
    #[texture(106)]
    #[sampler(107)]
    pub wear_mottle: Option<Handle<Image>>,
    #[uniform(108)]
    pub wear: WearUniform,
    #[storage(109, read_only)]
    pub shine: Handle<ShaderBuffer>,
    #[storage(110, read_only)]
    pub clearing: Handle<ShaderBuffer>,
    pub shader: Option<Handle<Shader>>,
}

/// A material of a scene drawn the game's way: the material by the name its model gives it, the
/// pictures its colours and its relief are read from in place of the model's own, the shader that
/// draws it with the parameters it is filled with, and the share of the light on either side of a
/// face that shines through to the other.
#[derive(Clone, Debug)]
pub struct MaterialLook {
    pub material: String,
    pub color: Option<Handle<Image>>,
    pub normal: Option<Handle<Image>>,
    pub wear: Option<LookWear>,
    pub shader: Option<Handle<Shader>>,
    pub params: ParamsUniform,
    pub translucency: f32,
    /// Whether what is drawn in it casts a shadow.
    pub shadow: bool,
}

/// Wear laid over a look's colours by the mesh's second texture coordinates: where `mask` shows
/// it, in the colour `mottle` picks between `colors`.
#[derive(Clone, Debug, PartialEq)]
pub struct LookWear {
    pub mask: Handle<Image>,
    pub mottle: Handle<Image>,
    pub colors: [LinearRgba; 2],
}

/// What a world material's shaders are built for: the game's shader when one draws it, and
/// whether it lays wear over its colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WorldLookKey {
    shader: Option<VfxShaderKey>,
    worn: bool,
}

impl From<&WorldLook> for WorldLookKey {
    fn from(look: &WorldLook) -> WorldLookKey {
        WorldLookKey {
            shader: look.shader.as_ref().map(VfxShaderKey::of),
            worn: look.wear_mask.is_some(),
        }
    }
}

/// The colours a world material's wear is mixed between, as its shader reads them.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct WearUniform {
    pub low: Vec4,
    pub high: Vec4,
}

impl MaterialExtension for WorldLook {
    fn fragment_shader() -> ShaderRef {
        embedded("material.wesl")
    }

    fn prepass_fragment_shader() -> ShaderRef {
        embedded("material_prepass.wesl")
    }

    /// The game's shader draws the mesh where one is given.
    fn specialize(
        _pipeline: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<WorldLook>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let WorldLookKey { shader, worn } = key.bind_group_data;
        if worn {
            descriptor.vertex.shader_defs.push("WORN".into());
            if let Some(fragment) = descriptor.fragment.as_mut() {
                fragment.shader_defs.push("WORN".into());
            }
        }
        let Some(shader) = shader else {
            return Ok(());
        };
        let shader = shader.handle();
        descriptor.vertex.shader = shader.clone();
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader = shader;
        }
        Ok(())
    }
}

fn world_alpha(alpha: AlphaMode) -> AlphaMode {
    match alpha {
        AlphaMode::Mask(cutoff) => AlphaMode::Mask(cutoff),
        AlphaMode::Opaque => AlphaMode::Mask(0.0),
        _ => AlphaMode::Mask(0.5),
    }
}

pub(super) fn embedded(shader: &str) -> ShaderRef {
    ShaderRef::Path(AssetPath::from_path_buf(embedded_path!(shader)).with_source("embedded"))
}

/// How every surface of the world takes the light.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct SurfaceFinish {
    /// How rough every surface is, and how much light it reflects head-on: a rough dielectric
    /// keeps a faint sheen where a face turns toward the light or away from the eye.
    pub roughness: f32,
    /// How much light every surface reflects head-on.
    pub reflectance: f32,
    /// How smooth and how metallic a painted metal is: smooth enough that a facet turned to the
    /// light flashes and its neighbours darken, so plate reads as metal beside cloth and skin.
    pub metal_roughness: f32,
    /// How metallic a painted metal is, from 0 to 1.
    pub metallic: f32,
}

/// How glass is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glass {
    /// Seen through: what lies behind a pane shows through it, bent as the model's glass bends
    /// light.
    Clear,
    /// A smooth face of the pane's own colour: how what stands in numbers draws it, in passes
    /// that cut pixels and never read what lies behind them.
    Solid,
}

/// Whether a model makes `material` let light through.
pub fn is_glass(material: &StandardMaterial) -> bool {
    material.specular_transmission > 0.0
}

/// The world material a mesh gets for the standard material it was loaded with, every surface
/// alike a rough dielectric over the model's own colours. Nothing else in the world is blended: a
/// material cut out by its texture's alpha stays cut at its own cutoff, a blended one is cut
/// where it is mostly clear, and any other is masked at a cutoff of zero, which drops nothing by
/// itself: bevy lets a material's shaders drop pixels only when its alpha mode says they may, and
/// a prop clearing from the camera's subject drops them in every pass. Glass keeps the finish its
/// model gives it, and is drawn as `glass` says. Clear glass is blended, though it covers all
/// that lies behind it, to leave the depth as it was: what is drawn after it, a flame behind its
/// pane, is cut by the depth.
pub fn world_material(
    base: StandardMaterial,
    finish: &SurfaceFinish,
    glass: Glass,
) -> WorldMaterial {
    let base = match (is_glass(&base), glass) {
        (true, Glass::Clear) => StandardMaterial {
            alpha_mode: AlphaMode::Blend,
            ..base
        },
        (true, Glass::Solid) => StandardMaterial {
            alpha_mode: world_alpha(base.alpha_mode),
            specular_transmission: 0.0,
            ..base
        },
        (false, _) => StandardMaterial {
            alpha_mode: world_alpha(base.alpha_mode),
            ..dielectric(base, finish)
        },
    };
    ExtendedMaterial {
        base,
        extension: WorldLook {
            params: ParamsUniform::default(),
            board: Handle::default(),
            site: SiteUniform::default(),
            wear_mask: None,
            wear_mottle: None,
            wear: WearUniform::default(),
            shine: SHINE_BUFFER,
            clearing: CLEARING_BUFFER,
            shader: None,
        },
    }
}

/// `base` as every surface of the world is: a rough dielectric over its own colours.
pub(super) fn dielectric(base: StandardMaterial, finish: &SurfaceFinish) -> StandardMaterial {
    StandardMaterial {
        perceptual_roughness: finish.roughness,
        metallic: 0.0,
        reflectance: finish.reflectance,
        ..base
    }
}

/// The world material a mesh gets for `base` under `look`, as translucent as the look says: its
/// colours and its relief read from the look's pictures where it has them. Where the look's
/// shader draws it, reading `board`, both of a face's sides are drawn and lit alike by the normal
/// the mesh carries, as foliage, which a shader is mostly for, points its normals where its light
/// should fall rather than off its faces.
pub fn looked_material(
    base: StandardMaterial,
    finish: &SurfaceFinish,
    look: &MaterialLook,
    board: Handle<Image>,
) -> WorldMaterial {
    let base = StandardMaterial {
        base_color_texture: look.color.clone().or(base.base_color_texture),
        normal_map_texture: look.normal.clone().or(base.normal_map_texture),
        ..base
    };
    let mut material = world_material(base, finish, Glass::Solid);
    material.base.diffuse_transmission = look.translucency;
    if let Some(wear) = &look.wear {
        material.extension.wear_mask = Some(wear.mask.clone());
        material.extension.wear_mottle = Some(wear.mottle.clone());
        material.extension.wear = WearUniform {
            low: wear.colors[0].to_vec4(),
            high: wear.colors[1].to_vec4(),
        };
    }
    if let Some(shader) = &look.shader {
        material.base.double_sided = false;
        material.base.cull_mode = None;
        material.extension.shader = Some(shader.clone());
        material.extension.params = look.params;
        material.extension.board = board;
    }
    material
}

/// What tells a look apart from another: its pictures, its shader, its parameters and its
/// translucency bit for bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LookKey {
    color: Option<AssetId<Image>>,
    normal: Option<AssetId<Image>>,
    wear: Option<WearKey>,
    shader: Option<AssetId<Shader>>,
    params: [u32; PARAMS_BYTES / 4],
    translucency: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct WearKey {
    mask: AssetId<Image>,
    mottle: AssetId<Image>,
    colors: [[u32; 4]; 2],
}

/// The world materials standing in for each standard material under each look, its glass drawn
/// one way or the other, shared by every mesh loaded with it and dressed alike, and by every mesh
/// whose material comes out holding the same values: models are made apart and repeat one
/// another's materials, and each material a frame draws costs it a binding of its own.
#[derive(Resource, Default)]
pub(super) struct MaterialCache {
    made: HashMap<MadeFor, MaterialValues>,
    /// Each world material made, with how many entries of `made` it stands for.
    alike: HashMap<MaterialValues, (Handle<WorldMaterial>, usize)>,
}

type MadeFor = (AssetId<StandardMaterial>, Option<LookKey>, Glass);

/// Every value a world material holds, its pictures and buffers by the handles it holds them by,
/// as its `Debug` text tells them: a standard material holds some sixty, and a key naming each
/// would merge two materials apart in one that bevy adds.
#[derive(Clone, PartialEq, Eq, Hash)]
struct MaterialValues(String);

impl MaterialValues {
    fn of(material: &WorldMaterial) -> MaterialValues {
        MaterialValues(format!("{material:?}"))
    }
}

impl MaterialCache {
    fn material(
        &mut self,
        made_for: MadeFor,
        make: impl FnOnce() -> WorldMaterial,
        materials: &mut Assets<WorldMaterial>,
    ) -> Handle<WorldMaterial> {
        if let Some(values) = self.made.get(&made_for) {
            return self.alike[values].0.clone();
        }
        let material = make();
        let values = MaterialValues::of(&material);
        let (handle, standing_for) = self
            .alike
            .entry(values.clone())
            .or_insert_with(|| (materials.add(material), 0));
        *standing_for += 1;
        let handle = handle.clone();
        self.made.insert(made_for, values);
        handle
    }

    /// Forgets the materials made for what `keep` turns down, and those no longer made for anything.
    fn forget(&mut self, mut keep: impl FnMut(&MadeFor) -> bool) {
        let alike = &mut self.alike;
        self.made.retain(|made_for, values| {
            let kept = keep(made_for);
            if !kept && let Some((_, standing_for)) = alike.get_mut(values) {
                *standing_for -= 1;
                if *standing_for == 0 {
                    alike.remove(values);
                }
            }
            kept
        });
    }
}

/// Forgets the world materials made for standard materials that are gone or changed, or drawn in pictures
/// read again since, so the pictures they draw with go with them rather than piling up each time
/// an area's scenes load anew or a picture is read at another size.
pub(super) fn forget_dropped(
    mut events: MessageReader<AssetEvent<StandardMaterial>>,
    mut cache: ResMut<MaterialCache>,
    mut pictures: ResMut<MaterialPictures>,
) {
    if !pictures.replaced.is_empty() {
        let replaced = std::mem::take(&mut pictures.replaced);
        cache.forget(|(_, look, _)| {
            look.is_none_or(|look| {
                let drawn_in = [look.color, look.normal]
                    .into_iter()
                    .flatten()
                    .chain(look.wear.iter().flat_map(|wear| [wear.mask, wear.mottle]));
                !drawn_in
                    .into_iter()
                    .any(|picture| replaced.contains(&picture))
            })
        });
    }
    let outdated: HashSet<AssetId<StandardMaterial>> = events
        .read()
        .filter_map(|event| match *event {
            AssetEvent::Removed { id } | AssetEvent::Modified { id } => Some(id),
            _ => None,
        })
        .collect();
    if !outdated.is_empty() {
        cache.forget(|(standard, ..)| !outdated.contains(standard));
    }
}

/// The materials a scene's meshes are dressed from.
#[derive(SystemParam)]
pub(super) struct Wardrobe<'w> {
    standard: Res<'w, Assets<StandardMaterial>>,
    materials: ResMut<'w, Assets<WorldMaterial>>,
    cache: ResMut<'w, MaterialCache>,
    board: Option<Res<'w, ShaderBoardImage>>,
    look: Option<Res<'w, Look>>,
}

impl Wardrobe<'_> {
    /// The world material standing in for `standard` under `look`, its glass drawn as `glass`
    /// where no look draws it, which every mesh with that standard material dressed alike shares.
    pub(super) fn material_for(
        &mut self,
        standard: &Handle<StandardMaterial>,
        look: Option<&MaterialLook>,
        glass: Glass,
    ) -> Option<Handle<WorldMaterial>> {
        let base = self.standard.get(standard)?.clone();
        let finish = self.look.as_ref()?.materials;
        let board = self
            .board
            .as_ref()
            .map(|board| board.image.clone())
            .unwrap_or_default();
        let make = |base: StandardMaterial| match look {
            Some(look) => looked_material(base, &finish, look, board),
            None => world_material(base, &finish, glass),
        };
        let looked = look.map(|look| LookKey {
            color: look.color.as_ref().map(Handle::id),
            normal: look.normal.as_ref().map(Handle::id),
            wear: look.wear.as_ref().map(|wear| WearKey {
                mask: wear.mask.id(),
                mottle: wear.mottle.id(),
                colors: wear
                    .colors
                    .map(|color| color.to_f32_array().map(f32::to_bits)),
            }),
            shader: look.shader.as_ref().map(Handle::id),
            params: look.params.bits(),
            translucency: look.translucency.to_bits(),
        });
        let glass = look.map_or(glass, |_| Glass::Solid);
        let made_for = (standard.id(), looked, glass);
        Some(
            self.cache
                .material(made_for, || make(base), &mut self.materials),
        )
    }
}

/// What a picture a material is drawn in holds: the colours of a surface, its relief as the way
/// each point of it faces, or how much of something covers each point of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureKind {
    Color,
    Relief,
    Mask,
}

/// The pictures the game's materials are drawn in, each read once however many materials and
/// models draw in it, and kept with its smaller copies down to a pixel: a picture repeats across
/// a wall or a roof, and without them it glitters wherever it is seen from far off.
#[derive(Resource, Default)]
pub struct MaterialPictures {
    pictures: HashMap<(String, PictureKind), Pictured>,
    /// The pictures read again since the materials drawn in them were made.
    replaced: Vec<AssetId<Image>>,
}

struct Pictured {
    /// What the file held when it was read, so a picture changed since is read again.
    held: String,
    /// The most pixels across it is kept at, so a picture asked for at another size is read
    /// again.
    largest: Option<u32>,
    state: PictureState,
}

enum PictureState {
    Reading(Handle<Image>),
    Scaling(WorkTask<Option<Image>>),
    /// Waits for a frame whose budget for the GPU holds it.
    Scaled(Image),
    Ready(Handle<Image>),
    Unreadable,
}

/// How far a picture a material asked for has come.
pub enum PictureRead {
    /// Still being read and scaled: ask again next frame.
    Waiting,
    Ready(Handle<Image>),
    /// Its file can't be read as a picture, which the log says once: what asked for it draws
    /// without it rather than wait for what never comes.
    Unreadable,
}

/// The picture at `path` of the game folder, holding `held`, as materials draw in it at no more
/// than `largest` pixels across, where that is given: ready once it is read and scaled, which
/// takes a few frames from the first time it is asked for.
pub fn material_picture(
    world: &mut World,
    path: &str,
    held: &str,
    kind: PictureKind,
    largest: Option<u32>,
) -> PictureRead {
    world.resource_scope(|world, mut pictures: Mut<MaterialPictures>| {
        let key = (path.to_owned(), kind);
        let known = pictures.pictures.get(&key);
        if known.is_none_or(|known| known.held != held || known.largest != largest) {
            if let Some(Pictured {
                state: PictureState::Ready(picture),
                ..
            }) = known
            {
                let picture = picture.id();
                pictures.replaced.push(picture);
            }
            let reading = world
                .resource::<Work>()
                .loads(world.resource::<AssetServer>(), &assets::TEXTURES)
                .with_settings(|settings: &mut ImageLoaderSettings| {
                    settings.asset_usage = RenderAssetUsages::MAIN_WORLD;
                })
                .load(path.to_owned());
            pictures.pictures.insert(
                key.clone(),
                Pictured {
                    held: held.to_owned(),
                    largest,
                    state: PictureState::Reading(reading),
                },
            );
        }
        let is_reading = |known: &Pictured| matches!(known.state, PictureState::Reading(_));
        if pictures.pictures.get(&key).is_some_and(is_reading) {
            pictures.scale_read(world, path);
        }
        let Some(known) = pictures.pictures.get_mut(&key) else {
            return PictureRead::Waiting;
        };
        let state = &mut known.state;
        if let PictureState::Scaling(scaling) = state
            && let Some(done) = check_ready(scaling)
        {
            *state = match done {
                Some(scaled) => PictureState::Scaled(scaled),
                None => {
                    warn!("the picture {path} of a material can't be scaled");
                    PictureState::Unreadable
                }
            };
        }
        if let PictureState::Scaled(scaled) = state
            && upload::spend(world, scaled.data.as_ref().map_or(0, Vec::len))
        {
            let scaled = std::mem::take(scaled);
            let picture = world.resource_mut::<Assets<Image>>().add(scaled);
            *state = PictureState::Ready(picture);
        }
        match state {
            PictureState::Reading(reading) => {
                let failed = (world.resource::<AssetServer>())
                    .load_state(&*reading)
                    .is_failed();
                if !failed {
                    return PictureRead::Waiting;
                }
                warn!("the picture {path} of a material can't be read");
                *state = PictureState::Unreadable;
                PictureRead::Unreadable
            }
            PictureState::Scaling(_) | PictureState::Scaled(_) => PictureRead::Waiting,
            PictureState::Ready(picture) => PictureRead::Ready(picture.clone()),
            PictureState::Unreadable => PictureRead::Unreadable,
        }
    })
}

impl MaterialPictures {
    /// Has the picture at `path` scaled once it is read, for everything it is asked for as. It is
    /// taken from the assets rather than copied: a picture is many megabytes.
    fn scale_read(&mut self, world: &mut World, path: &str) {
        let mut reading: Vec<(PictureKind, &mut Pictured)> = (self.pictures.iter_mut())
            .filter(|((at, _), known)| {
                at == path && matches!(known.state, PictureState::Reading(_))
            })
            .map(|((_, kind), known)| (*kind, known))
            .collect();
        let Some((_, first)) = reading.first() else {
            return;
        };
        let PictureState::Reading(handle) = &first.state else {
            return;
        };
        let Some(read) = world.resource_mut::<Assets<Image>>().remove(handle) else {
            return;
        };
        let read = Arc::new(read);
        let work = world.resource::<Work>();
        for (kind, known) in &mut reading {
            let (read, kind, largest) = (read.clone(), *kind, known.largest);
            known.state = PictureState::Scaling(work.spawn(&SCALING, async move {
                scaled(Arc::unwrap_or_clone(read), kind, largest)
            }));
        }
    }
}

/// `read`, halved until it is no more than `largest` pixels across where that is given, with
/// every smaller copy of itself down to a pixel, repeating every way.
fn scaled(read: Image, kind: PictureKind, largest: Option<u32>) -> Option<Image> {
    let mut full = read.try_into_dynamic().ok()?.to_rgba8();
    while largest.is_some_and(|largest| full.width().max(full.height()) > largest.max(1)) {
        full = imageops::resize(
            &full,
            (full.width() / 2).max(1),
            (full.height() / 2).max(1),
            FilterType::Triangle,
        );
    }
    let (width, height) = full.dimensions();
    let levels = width.max(height).max(1).ilog2() + 1;
    let data = (0..levels)
        .scan(full, |level, _| {
            let bytes = level.as_raw().clone();
            *level = imageops::resize(
                level,
                (level.width() / 2).max(1),
                (level.height() / 2).max(1),
                FilterType::Triangle,
            );
            Some(bytes)
        })
        .flatten()
        .collect();
    let mut image = Image::new_uninit(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        match kind {
            PictureKind::Color => TextureFormat::Rgba8UnormSrgb,
            PictureKind::Relief | PictureKind::Mask => TextureFormat::Rgba8Unorm,
        },
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.mip_level_count = levels;
    image.data = Some(data);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        anisotropy_clamp: PICTURE_SHARPNESS,
        ..ImageSamplerDescriptor::linear()
    });
    Some(image)
}

/// How many samples a picture seen at a slant is read with.
const PICTURE_SHARPNESS: u16 = 16;

/// The world material a part of `model` drawn in its glTF `material` gets under `look`, its glass
/// solid, shared with every mesh loaded with that material and dressed alike: once the model has
/// loaded.
pub fn part_material(
    world: &mut World,
    model: &Handle<Gltf>,
    material: Option<&Handle<GltfMaterial>>,
    look: Option<&MaterialLook>,
) -> Option<Handle<WorldMaterial>> {
    let label = match material {
        Some(material) => format!("{}/std", material.path()?.label()?),
        None => format!("{}/std", GltfAssetLabel::DefaultMaterial),
    };
    let standard = world
        .resource::<AssetServer>()
        .get_handle::<StandardMaterial>(model.path()?.clone().with_label(label))?;
    let mut wardrobe = SystemState::<Wardrobe>::new(world);
    let made = wardrobe
        .get_mut(world)
        .ok()?
        .material_for(&standard, look, Glass::Solid);
    wardrobe.apply(world);
    made
}

/// The world material of a surface no model gives a material of its own, under `look`: matte and
/// white where the look has no colours for it, shared by every such surface dressed alike.
pub fn plain_material(world: &mut World, look: &MaterialLook) -> Option<Handle<WorldMaterial>> {
    let plain = world.get_resource::<PlainMaterial>()?.0.clone();
    let mut wardrobe = SystemState::<Wardrobe>::new(world);
    let made = wardrobe
        .get_mut(world)
        .ok()?
        .material_for(&plain, Some(look), Glass::Solid);
    wardrobe.apply(world);
    made
}

/// The standard material [`plain_material`] dresses.
#[derive(Resource)]
pub(super) struct PlainMaterial(Handle<StandardMaterial>);

impl FromWorld for PlainMaterial {
    fn from_world(world: &mut World) -> PlainMaterial {
        PlainMaterial(
            world
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial {
                    perceptual_roughness: 1.0,
                    ..default()
                }),
        )
    }
}

/// Whether a part drawn in `look` casts a shadow, `glass` telling whether its model's own material
/// is a pane: light passes through glass and through what its look lets pass.
pub fn casts_shadow(look: Option<&MaterialLook>, glass: bool) -> bool {
    match look {
        Some(look) => look.shadow,
        None => !glass,
    }
}

/// The looks a scene's materials are drawn in, each by the name its model gives the material: set
/// on the scene's root before the scene spawns, so its meshes are dressed in them from the first.
#[derive(Component, Clone, Debug, Default)]
pub struct SceneLooks(pub Vec<MaterialLook>);

/// Every scene that finishes spawning trades its standard materials for world ones, each in the
/// look its root's [`SceneLooks`] gives its material, casting a shadow only where the look does,
/// and otherwise its glass clear and casting no shadow: light passes through a pane.
pub(super) fn dress_scenes(
    ready: On<WorldInstanceReady>,
    children: Query<&Children>,
    meshes: Query<(&MeshMaterial3d<StandardMaterial>, Option<&GltfMaterialName>)>,
    looks: Query<&SceneLooks>,
    mut wardrobe: Wardrobe,
    mut commands: Commands,
) {
    let looks = looks.get(ready.entity).ok();
    for entity in children.iter_descendants(ready.entity) {
        let Ok((material, name)) = meshes.get(entity) else {
            continue;
        };
        let look = looks
            .zip(name)
            .and_then(|(looks, name)| looks.0.iter().find(|look| look.material == name.0));
        let Some(dressed) = wardrobe.material_for(&material.0, look, Glass::Clear) else {
            continue;
        };
        let glass = look.is_none() && wardrobe.standard.get(&material.0).is_some_and(is_glass);
        let mut mesh = commands.entity(entity);
        mesh.remove::<MeshMaterial3d<StandardMaterial>>()
            .insert(MeshMaterial3d(dressed));
        if !casts_shadow(look, glass) {
            mesh.insert(NotShadowCaster);
        }
    }
}

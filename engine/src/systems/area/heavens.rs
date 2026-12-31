//! An area's heavens as shader stages: the sky, a dome round the camera at the far end of every ray,
//! laid over the air, painted by a content shader the area names with what lies beyond the air
//! and in it (the weather's clouds, from the field of cloud drifting over the area, the moon and
//! the stars),
//! told where the sun or the moon stands, how deep the night is and the weather the covers read;
//! and the rain, shells round the eye, each a sphere the rain is drawn on, blended over the world
//! in front of which it falls, painted by a content shader the area's weather names.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::math::DVec2;
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::pbr::{Material, MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, encase,
};
use bevy::render::storage::ShaderBuffer;
use bevy::shader::Shader;

use crate::core::render::Look;
use crate::core::render::RenderOrigin;
use crate::core::render::world::clouds::{self, CLOUD_TILE, CloudCover};
use crate::core::render::world::sky::{AIR_WAYS, brightened_apart, turned_apart};

use crate::core::render::camera::NEAR_PLANE;
use crate::core::units::{Meters, Radians};
use crate::core::vfx::uniform::{ParamsUniform, SiteUniform, VfxShaderKey};

/// The def a sky's shader is compiled under to be drawn into the sky's picture.
pub const SKY_PICTURE: &str = "SKY_PICTURE";

/// A sort distance past any the view holds: a blended mesh biased by it draws before every other.
const BEHIND_EVERYTHING: f32 = 1.0e9;

/// A shader painting the sky, with the parameters it is filled with, the weather it reads, the
/// sky's lights, and the field of cloud drifting over the area: on the dome round the camera,
/// or, as `picture`, spread over the face the sky's picture is drawn on.
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
#[bind_group_data(SkyShaderKey)]
pub struct SkyMaterial {
    #[uniform(100)]
    pub site: SiteUniform,
    #[uniform(101)]
    pub params: ParamsUniform,
    #[texture(102, sample_type = "float", filterable = false)]
    pub weather: Handle<Image>,
    #[storage(103, read_only)]
    pub heavens: Handle<ShaderBuffer>,
    #[texture(104)]
    #[sampler(105)]
    pub clouds: Handle<Image>,
    pub shader: Handle<Shader>,
    pub picture: bool,
}

/// Which compiled shader a sky draws with, and which of its two ways it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SkyShaderKey {
    shader: VfxShaderKey,
    picture: bool,
}

/// The sky's lights as the sky header reads them: the unit way toward the light the world is lit
/// by (the sun, or by night the full moon), how much of it shines (none below the horizon), its
/// colour as it reaches the ground, the unit way toward the moon, how far into the night the sky
/// is, 0 day to 1 full night, how wide the moon's disc is, in radians, the unit way toward the
/// sun and its colour as it reaches the
/// clouds, how the sky has turned with its sun (what carries a way of the world to the way of
/// the sky's own it looks along), whether the stars twinkle, 1 or 0, how much air a light from
/// beyond it crosses along each of the air's ways up from the horizon, and the field of cloud:
/// the height it lies at, how many times as far off as that the sky shows it, where the render
/// origin lies in the world, which its place there is told from, the ground a tile of it covers, how far the wind has carried its finer
/// make, where in its noise cloud begins under a clear sky and under a full cover, and where it
/// begins holding water when none of it does and when most does, how far past that it is thick,
/// how each of its reads is turned, scaled and carried for points told from the
/// render origin, and how far its broad swells move where cloud begins; how far the wind carries
/// the rain sideways for every metre it falls; and how cloud covers the sky over the ground, as
/// the points of a grid tell it, the first's place from the render origin east and south in x and
/// y, how far apart they lie in z and how many to a row in w, and each point's cover and how much
/// of its cloud holds water in x and y, row by row.
#[derive(ShaderType, Clone, Debug, PartialEq)]
pub struct Heavens {
    pub toward: Vec3,
    pub shining: f32,
    pub color: Vec4,
    pub moon: Vec3,
    pub night: f32,
    pub sun: Vec3,
    pub sun_color: Vec4,
    pub turned: Mat3,
    pub twinkling: f32,
    pub moon_size: f32,
    pub air: [Vec4; AIR_WAYS],
    pub cloud_base: f32,
    pub cloud_afar: f32,
    pub origin: Vec2,
    pub cloud_tile: f32,
    pub drift: Vec2,
    pub cloud_edges: Vec4,
    pub cloud_softness: f32,
    pub cloud_reads: [Vec4; 10],
    pub cloud_swing: f32,
    pub rain_lean: Vec2,
    pub cover_grid: Vec4,
    #[shader(size(runtime))]
    pub cover: Vec<Vec4>,
}

impl Heavens {
    /// The world lit from `toward` in `color`, `strength` times as strong as the full sun, shining
    /// fully once the light clears the horizon; the sun standing toward `sun` and reaching the
    /// clouds in `sun_color`, `sun_strength` times as strong as at its fullest, the moon standing
    /// opposite it, and `night` of the way into the night, under clouds that look as `look` says.
    pub fn new(
        (toward, color, strength): (Vec3, Color, f32),
        (sun, sun_color, sun_strength): (Vec3, Color, f32),
        night: f32,
        look: &Look,
    ) -> Heavens {
        let shed = |color: Color, strength: f32| {
            let linear = color.to_linear() * strength;
            Vec4::new(linear.red, linear.green, linear.blue, 1.0)
        };
        Heavens {
            toward,
            shining: (toward.y * 10.0 + 0.5).clamp(0.0, 1.0),
            color: shed(color, strength),
            moon: -sun,
            night,
            sun,
            sun_color: shed(sun_color, sun_strength),
            ..Heavens::clear(look)
        }
    }

    /// These heavens turned as `turned` has their sky, their stars twinkling or held still.
    pub fn turned(self, turned: Mat3, twinkling: bool) -> Heavens {
        Heavens {
            turned,
            twinkling: f32::from(u8::from(twinkling)),
            ..self
        }
    }

    /// These heavens seen through air a light from beyond it crosses `crossed` of along each of
    /// the air's ways up from the horizon.
    pub fn through(self, crossed: [Vec3; AIR_WAYS]) -> Heavens {
        Heavens {
            air: crossed.map(|crossed| crossed.extend(0.0)),
            ..self
        }
    }

    /// These heavens under `weather`'s clouds: covering the sky over the ground as its cover
    /// says, their rain carried as far. The field is read for points told from a place `origin`
    /// lies at in it, in tiles; the clouds' finer make, which repeats, is carried `drift` along.
    pub fn covered(self, weather: SkyWeather, (drift, origin): (Vec2, DVec2)) -> Heavens {
        let cover = &weather.cover;
        let at = weather.origin.at();
        let told_from = DVec2::new(at.x, at.y);
        Heavens {
            drift,
            origin: told_from.as_vec2(),
            cloud_reads: clouds::cloud_reads(origin),
            rain_lean: weather.rain_lean,
            cover_grid: cover.told_from(weather.origin.at()),
            cover: cover.told(),
            ..self
        }
    }

    /// Whether these heavens differ from `other` by as much as a picture of them shows whose
    /// pixels lie `pixel` apart at the most: the clouds carried as far as a pixel spans at their
    /// height, the lights turned or their strengths changed by as much as the sky's light takes
    /// for a change, and anything else changed at all.
    pub fn far_from(&self, other: &Heavens, pixel: Radians) -> bool {
        let Heavens {
            toward,
            shining,
            color,
            moon,
            night,
            sun,
            sun_color,
            turned,
            twinkling,
            moon_size,
            air,
            cloud_base,
            cloud_afar,
            origin,
            cloud_tile,
            drift,
            cloud_edges,
            cloud_softness,
            cloud_reads,
            cloud_swing,
            rain_lean,
            cover_grid,
            ref cover,
        } = *self;
        let share_apart = |a: f32, b: f32| brightened_apart(Vec3::splat(a), Vec3::splat(b));
        let spanned = pixel.0 * cloud_base;
        let carried = |a: Vec2, b: Vec2| a.distance(b) > spanned;
        let reads_carried = cloud_reads
            .as_chunks::<2>()
            .0
            .iter()
            .zip(other.cloud_reads.as_chunks::<2>().0)
            .any(|([turn, shift], [was_turned, was_shifted])| {
                turn != was_turned
                    || carried(shift.xy() * cloud_tile, was_shifted.xy() * cloud_tile)
            });
        turned_apart(toward, other.toward)
            || turned_apart(moon, other.moon)
            || turned_apart(sun, other.sun)
            || (0..3).any(|column| turned_apart(turned.col(column), other.turned.col(column)))
            || share_apart(shining, other.shining)
            || share_apart(night, other.night)
            || brightened_apart(color.xyz(), other.color.xyz())
            || brightened_apart(sun_color.xyz(), other.sun_color.xyz())
            || air
                .iter()
                .zip(&other.air)
                .any(|(a, b)| brightened_apart(a.xyz(), b.xyz()))
            || carried(drift, other.drift)
            || reads_carried
            || origin != other.origin
            || (twinkling, moon_size, cloud_base, cloud_afar, cloud_tile)
                != (
                    other.twinkling,
                    other.moon_size,
                    other.cloud_base,
                    other.cloud_afar,
                    other.cloud_tile,
                )
            || (cloud_edges, cloud_softness, cloud_swing)
                != (other.cloud_edges, other.cloud_softness, other.cloud_swing)
            || rain_lean != other.rain_lean
            || (cover_grid, cover) != (other.cover_grid, &other.cover)
    }

    /// A sky of no light under clouds that look as `look` says, covering none of it.
    pub fn clear(look: &Look) -> Heavens {
        let clouds = &look.clouds;
        Heavens {
            toward: Vec3::Y,
            shining: 0.0,
            color: Vec4::ZERO,
            moon: Vec3::NEG_Y,
            night: 0.0,
            sun: Vec3::Y,
            sun_color: Vec4::ZERO,
            turned: Mat3::IDENTITY,
            twinkling: 1.0,
            moon_size: look.sky.moon_size.radians().0,
            air: [Vec4::ZERO; AIR_WAYS],
            cloud_base: clouds.height.0 as f32,
            cloud_afar: (clouds.looks_high.0 / clouds.height.0).max(1.0) as f32,
            origin: Vec2::ZERO,
            cloud_tile: CLOUD_TILE.0 as f32,
            drift: Vec2::ZERO,
            cloud_edges: clouds::cloud_edges(clouds),
            cloud_softness: clouds.softness,
            cloud_reads: clouds::cloud_reads(DVec2::ZERO),
            cloud_swing: clouds::BROAD_SWING,
            rain_lean: Vec2::ZERO,
            cover_grid: Vec4::new(0.0, 0.0, 1.0, 1.0),
            cover: vec![Vec4::ZERO],
        }
    }
}

/// The weather a sky paints: how cloud covers the sky over the ground, told to the shader from
/// the render origin `origin`, and how far the wind carries the rain sideways for every metre it
/// falls.
#[derive(Clone, Debug, PartialEq)]
pub struct SkyWeather {
    pub cover: CloudCover,
    pub origin: RenderOrigin,
    pub rain_lean: Vec2,
}

/// The heavens a scenery's sky and rain read, laid in a shader buffer of the scenery's own: laid
/// anew as they move, in place, so the materials that read them are never written after they are
/// made.
#[derive(Component, Clone, Debug)]
pub struct HeavensBuffer(pub Handle<ShaderBuffer>);

impl HeavensBuffer {
    /// A buffer holding `heavens`, to lay in the shader buffers.
    pub fn holding(heavens: &Heavens) -> ShaderBuffer {
        let mut laid = encase::StorageBuffer::new(Vec::<u8>::new());
        laid.write(heavens)
            .expect("the heavens fit the buffer they size");
        ShaderBuffer::new(laid.into_inner(), RenderAssetUsages::default())
    }
}

impl From<&SkyMaterial> for SkyShaderKey {
    fn from(sky: &SkyMaterial) -> SkyShaderKey {
        SkyShaderKey {
            shader: VfxShaderKey::of(&sky.shader),
            picture: sky.picture,
        }
    }
}

impl Material for SkyMaterial {
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Premultiplied
    }

    /// The dome and the rain's shells both stand round the eye, so by distance alone their order
    /// is a toss-up, and the sky drawn second covers the rain wherever it shows. The sky lies
    /// behind everything blended, and is sorted so.
    fn depth_bias(&self) -> f32 {
        BEHIND_EVERYTHING
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let SkyShaderKey { shader, picture } = key.bind_group_data;
        let shader = shader.handle();
        descriptor.vertex.shader = shader.clone();
        if picture {
            descriptor.vertex.shader_defs.push(SKY_PICTURE.into());
        }
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader = shader;
            if picture {
                fragment.shader_defs.push(SKY_PICTURE.into());
            }
        }
        descriptor.primitive.cull_mode = None;
        if let Some(depth) = descriptor.depth_stencil.as_mut() {
            depth.depth_write_enabled = Some(false);
        }
        Ok(())
    }
}

/// The dome the sky drawn with `material` is painted on, round whatever camera looks at it.
pub fn dome(meshes: &mut Assets<Mesh>, material: Handle<SkyMaterial>) -> impl Bundle {
    (
        Mesh3d(meshes.add(Sphere::new(1.0).mesh().uv(48, 24))),
        MeshMaterial3d(material),
        Transform::default(),
        NoFrustumCulling,
        NotShadowCaster,
        NotShadowReceiver,
    )
}

/// How near the eye a shell may lie: wholly beyond the camera's near plane, which clips it, though
/// the facets of its sphere dip inside its radius.
pub const NEAREST_SHELL: Meters = Meters(NEAR_PLANE.0 * 2.0);

/// A shader drawing the rain on its shells, with the parameters it is filled with, the weather it
/// reads, the sky's lights and the field of cloud drifting over the area, as the sky's dome has.
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
#[bind_group_data(VfxShaderKey)]
pub struct RainMaterial {
    #[uniform(100)]
    pub site: SiteUniform,
    #[uniform(101)]
    pub params: ParamsUniform,
    #[texture(102, sample_type = "float", filterable = false)]
    pub weather: Handle<Image>,
    #[storage(103, read_only)]
    pub heavens: Handle<ShaderBuffer>,
    #[texture(104)]
    #[sampler(105)]
    pub clouds: Handle<Image>,
    pub shader: Handle<Shader>,
}

impl From<&RainMaterial> for VfxShaderKey {
    fn from(rain: &RainMaterial) -> VfxShaderKey {
        VfxShaderKey::of(&rain.shader)
    }
}

impl Material for RainMaterial {
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let shader = key.bind_group_data.handle();
        descriptor.vertex.shader = shader.clone();
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader = shader;
        }
        descriptor.primitive.cull_mode = None;
        if let Some(depth) = descriptor.depth_stencil.as_mut() {
            depth.depth_write_enabled = Some(false);
        }
        Ok(())
    }
}

/// The shells the rain drawn with `material` falls on, a sphere at each of `shells` round
/// whatever camera looks at them, in one mesh from the farthest in, so each pixel blends the
/// nearer rain over the farther.
pub fn shells(
    meshes: &mut Assets<Mesh>,
    shells: &[Meters],
    material: Handle<RainMaterial>,
) -> impl Bundle {
    (
        Mesh3d(meshes.add(shell_mesh(shells))),
        MeshMaterial3d(material),
        Transform::default(),
        NoFrustumCulling,
        NotShadowCaster,
        NotShadowReceiver,
    )
}

fn shell_mesh(shells: &[Meters]) -> Mesh {
    let mut farthest_first = shells.to_vec();
    farthest_first.sort_by(|a, b| b.0.total_cmp(&a.0));
    let sphere = Sphere::new(1.0).mesh().uv(32, 16);
    let unit: Vec<[f32; 3]> = sphere
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .and_then(|positions| positions.as_float3())
        .map(<[[f32; 3]]>::to_vec)
        .unwrap_or_default();
    let unit_indices: Vec<u32> = sphere
        .indices()
        .map(|indices| indices.iter().map(|index| index as u32).collect())
        .unwrap_or_default();
    let mut positions = Vec::with_capacity(unit.len() * farthest_first.len());
    let mut indices = Vec::with_capacity(unit_indices.len() * farthest_first.len());
    for radius in farthest_first {
        let first = positions.len() as u32;
        positions.extend(
            unit.iter()
                .map(|at| (Vec3::from_array(*at) * radius.0 as f32).to_array()),
        );
        indices.extend(unit_indices.iter().map(|index| first + index));
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_indices(Indices::U32(indices))
}

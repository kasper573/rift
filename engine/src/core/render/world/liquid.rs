//! A body of liquid as it is drawn: a sheet lying on the liquid's surface wherever it stands over
//! the ground, drawn after everything solid over a copy of the picture behind it, through the
//! content shader the liquid names. What the liquid is like from within, how fast it takes each
//! colour out of the light crossing it and what it sends back, is worked out here from the few
//! plain things said of it, and handed to the sheet and to the ground under it as a table.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, RenderPipelineDescriptor, SpecializedMeshPipelineError,
    TextureDimension, TextureFormat,
};
use bevy::shader::Shader;

use super::SIGHT_LENGTHS;
use crate::core::units::Meters;
use crate::core::vfx::uniform::{ParamsUniform, SiteUniform, VfxShaderKey};

/// A liquid's material: the engine's lit surface under the content shader the liquid names.
pub type LiquidMaterial = ExtendedMaterial<StandardMaterial, LiquidVfx>;

#[derive(Asset, TypePath, AsBindGroup, Clone, Debug, Default)]
#[bind_group_data(VfxShaderKey)]
pub struct LiquidVfx {
    #[uniform(100)]
    pub site: SiteUniform,
    #[uniform(101)]
    pub params: ParamsUniform,
    #[texture(102, sample_type = "float", filterable = false)]
    pub board: Handle<Image>,
    #[texture(103)]
    #[sampler(104)]
    pub field: Handle<Image>,
    pub shader: Handle<Shader>,
}

impl From<&LiquidVfx> for VfxShaderKey {
    fn from(vfx: &LiquidVfx) -> VfxShaderKey {
        VfxShaderKey::of(&vfx.shader)
    }
}

impl MaterialExtension for LiquidVfx {
    fn specialize(
        _pipeline: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let shader = key.bind_group_data.handle();
        descriptor.vertex.shader = shader.clone();
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader = shader;
        }
        Ok(())
    }
}

/// A liquid's material: solid, since its sheet draws over a copy of what lies behind it and
/// shows that through itself, and writing its depth, so what is drawn after it lies on the
/// surface.
pub fn material(
    site: SiteUniform,
    params: ParamsUniform,
    shader: Handle<Shader>,
    board: Handle<Image>,
    field: Handle<Image>,
) -> LiquidMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 1.0,
            metallic: 0.0,
            reflectance: 0.0,
            cull_mode: None,
            alpha_mode: AlphaMode::Opaque,
            ..default()
        },
        extension: LiquidVfx {
            site,
            params,
            board,
            field,
            shader,
        },
    }
}

/// How far from the shore a sheet on liquid tells its points they lie at most: past it, every
/// point lies this far out.
pub const SHORE_REACH: Meters = Meters(16.0);

/// How far behind the shoreline dry ground beside the liquid is told to lie at most, so a sheet
/// finds the shoreline between the points of its mesh.
pub const SHORE_BACK: Meters = Meters(4.0);

/// How far round a point of the liquid its openness is sought: the farthest from dry ground the
/// liquid lies within this of it.
pub const OPEN_REACH: Meters = Meters(6.0);

/// What a body of liquid is like from within: how deep a white bed still shows through it looking
/// straight down, the colour of its depths under a white light, and how much light it sends
/// back from within, 0 to 1. And what its surface shows of its own: the light it glows with, in
/// times the picture's white, whatever the hour, and whether snow lies on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidOptics {
    pub clarity: Meters,
    pub depths: LinearRgba,
    pub murk: f32,
    pub glow: LinearRgba,
    pub settles: bool,
}

/// The least a colour of a liquid's depths counts as, of its strongest: a colour the depths hold
/// none of still crosses a little liquid.
const LEAST_KEPT: f32 = 1.0 / 64.0;

impl LiquidOptics {
    /// How fast the liquid takes each colour out of the light crossing it, a metre: the colour its
    /// depths hold most of is taken slowest, just fast enough that a white bed `clarity` under
    /// it, the light going down and coming back, is left a twentieth of its contrast. The
    /// others are taken faster the less the depths hold of them.
    pub fn fading(&self) -> Vec3 {
        let depths = Vec3::new(self.depths.red, self.depths.green, self.depths.blue);
        let slowest = SIGHT_LENGTHS / (2.0 * (self.clarity.0 as f32).max(f32::EPSILON));
        let strongest = depths.max_element().max(f32::EPSILON);
        let kept = (depths / strongest).max(Vec3::splat(LEAST_KEPT));
        Vec3::splat(slowest) / Vec3::new(kept.x.sqrt(), kept.y.sqrt(), kept.z.sqrt())
    }
}

/// Each liquid's fading and murk in the first row, the colour of its depths in the second, and its
/// glow and whether snow lies on it in the third: a clear, colourless liquid where there is none.
pub fn looks_image(liquids: &[LiquidOptics]) -> Image {
    let none = [LiquidOptics {
        clarity: Meters(f64::from(f32::MAX)),
        depths: LinearRgba::WHITE,
        murk: 0.0,
        glow: LinearRgba::BLACK,
        settles: false,
    }];
    let liquids = if liquids.is_empty() { &none } else { liquids };
    let fading = liquids.iter().map(|liquid| {
        let fading = liquid.fading();
        [fading.x, fading.y, fading.z, liquid.murk]
    });
    let depths = liquids.iter().map(|liquid| {
        [
            liquid.depths.red,
            liquid.depths.green,
            liquid.depths.blue,
            1.0,
        ]
    });
    let shows = liquids.iter().map(|liquid| {
        [
            liquid.glow.red,
            liquid.glow.green,
            liquid.glow.blue,
            f32::from(u8::from(liquid.settles)),
        ]
    });
    Image::new(
        Extent3d {
            width: liquids.len() as u32,
            height: 3,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        fading
            .chain(depths)
            .chain(shows)
            .flatten()
            .flat_map(f32::to_le_bytes)
            .collect(),
        TextureFormat::Rgba32Float,
        RenderAssetUsages::RENDER_WORLD,
    )
}

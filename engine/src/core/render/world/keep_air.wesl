// Keeps the air a camera has worked out round an eye: its uniforms and its four tables copied
// into a place of their own, where the eyes that see through the air read them on the frames the
// camera rests.

import bevy_pbr::atmosphere::types::{Atmosphere, AtmosphereSettings, AtmosphereTransforms};
import bevy_pbr::render::mesh_view_types::Lights;

@group(0) @binding(0) var<uniform> atmosphere: Atmosphere;
@group(0) @binding(1) var<uniform> settings: AtmosphereSettings;
@group(0) @binding(2) var<uniform> transforms: AtmosphereTransforms;
@group(0) @binding(3) var<uniform> lights: Lights;
@group(0) @binding(4) var transmittance: texture_2d<f32>;
@group(0) @binding(5) var multiscattering: texture_2d<f32>;
@group(0) @binding(6) var sky_view: texture_2d<f32>;
@group(0) @binding(7) var aerial_view: texture_3d<f32>;
@group(0) @binding(8) var<storage, read_write> kept_atmosphere: Atmosphere;
@group(0) @binding(9) var<storage, read_write> kept_settings: AtmosphereSettings;
@group(0) @binding(10) var<storage, read_write> kept_transforms: AtmosphereTransforms;
@group(0) @binding(11) var<storage, read_write> kept_lights: Lights;
@group(0) @binding(12) var kept_transmittance: texture_storage_2d<rgba16float, write>;
@group(0) @binding(13) var kept_multiscattering: texture_storage_2d<rgba16float, write>;
@group(0) @binding(14) var kept_sky_view: texture_storage_2d<rgba16float, write>;
@group(0) @binding(15) var kept_aerial_view: texture_storage_3d<rgba16float, write>;

// One texel of every table at `at`, across and down it, and the uniforms by the first.
@compute @workgroup_size(8, 8, 1)
fn keep(@builtin(global_invocation_id) at: vec3<u32>) {
    if all(at == vec3(0u)) {
        kept_atmosphere = atmosphere;
        kept_settings = settings;
        kept_transforms = transforms;
        kept_lights = lights;
    }
    if all(at.xy < textureDimensions(transmittance)) {
        textureStore(kept_transmittance, at.xy, textureLoad(transmittance, at.xy, 0));
    }
    if all(at.xy < textureDimensions(multiscattering)) {
        textureStore(kept_multiscattering, at.xy, textureLoad(multiscattering, at.xy, 0));
    }
    if all(at.xy < textureDimensions(sky_view)) {
        textureStore(kept_sky_view, at.xy, textureLoad(sky_view, at.xy, 0));
    }
    let deep = textureDimensions(aerial_view);
    if all(at.xy < deep.xy) {
        for (var z = 0u; z < deep.z; z++) {
            let texel = vec3(at.xy, z);
            textureStore(kept_aerial_view, texel, textureLoad(aerial_view, texel, 0));
        }
    }
}

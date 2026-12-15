import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};

import engine::core::render::world::clearing::VEIL;
import engine::core::render::world::opacity::thin;
import engine::core::render::world::shine::shone_color;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    let kept = thin(in.position.xy, in.world_position.xyz, in.instance_index);
    var out: FragmentOutput;
    out.color = shone_color(in, is_front);
    if VEIL {
        out.color.a = kept;
    }
    return out;
}

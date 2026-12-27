//! Draws vfx on the client, every layer in three dimensions: shapes, coats and patches of ground
//! drawn with their effect shaders, models, particles, lights, the looks laid over a thing's own
//! surface and the shake of the camera. Text the client letters is drawn with the text stage's
//! shaders over the presented frame.

mod effect;
mod particles;
mod play;
mod scene;
mod shapes;
mod site;
mod surface;

pub use effect::EffectMaterial;
pub use play::VfxPreview;
pub use scene::{DrawnElsewhere, DrawnOver, SiteExtent, VfxHand};
pub use site::{
    Run, SiteBody, SiteFrame, SitePlace, SiteTexture, TEXELS_PER_METER, TextMaterial, hide,
    present_shader, screen_piece,
};

use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::sync::{Arc, Weak};
use std::time::Duration;

use bevy::asset::uuid::Uuid;
use bevy::pbr::MaterialPlugin;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::shader::Shader;
use bevy::sprite_render::Material2dPlugin;
use bevy_hanabi::HanabiPlugin;

use super::{CompiledVfxShader, CompiledVfxShaders, VfxShaderId, standing};
use crate::core::content::Content;
use crate::core::render::camera::CameraShake;
use crate::core::render::sample::FrameWork;
use crate::core::render::transition::WorldViewSystems;
use crate::core::render::world::BodiesPosed;
use crate::core::render::world::shine::MeshesTagged;
use crate::core::units::Percent;

/// The materials every shader stage drawn by the engine is drawn with, and the content's shaders
/// compiled for them: what any world that draws content needs, the client's and the editor's
/// alike.
pub struct VfxMaterialsPlugin;

impl Plugin for VfxMaterialsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::core::render::RenderOrigin>();
        crate::shader_library!(app, "effect_frame.wesl");
        bevy::asset::embedded_asset!(app, "effect_vertex.wesl");
        app.add_plugins(Material2dPlugin::<TextMaterial>::default())
            .add_plugins(MaterialPlugin::<EffectMaterial>::default())
            .init_resource::<VfxShaders>()
            .init_resource::<FrameWork>()
            .add_systems(
                Update,
                load_shaders.run_if(resource_exists_and_changed::<Content>),
            );
        // The world's shaders sway on the frame's time from bevy's globals: wrapping it, as
        // bevy does every hour by default, would jump every swaying thing at once.
        if let Some(mut time) = app.world_mut().get_resource_mut::<Time<Virtual>>() {
            time.set_wrap_period(Duration::MAX);
        }
    }
}

/// How bright the light of a vfx that plays once is cast, beside how bright its file makes it:
/// what a player who wants flashes dimmed chooses.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct FlashStrength(pub Percent);

impl Default for FlashStrength {
    fn default() -> FlashStrength {
        FlashStrength(Percent::WHOLE)
    }
}

/// Every vfx instance drawn on its site as the game plays it, and what things carry for as long as
/// they stand.
pub struct VfxRenderPlugin;

impl Plugin for VfxRenderPlugin {
    fn build(&self, app: &mut App) {
        crate::core::work::WorkPlugin::ensure(app);
        app.init_resource::<crate::core::render::RenderOrigin>();
        app.add_plugins((VfxMaterialsPlugin, HanabiPlugin))
            .init_resource::<play::ParticleAssets>()
            .init_resource::<play::Shining>()
            .init_resource::<CameraShake>()
            .init_resource::<FlashStrength>()
            .add_observer(play::forget)
            .add_systems(
                Update,
                play::recompile.run_if(resource_exists_and_changed::<Content>),
            )
            .add_systems(
                PostUpdate,
                (play::redraw, standing::play, play::play)
                    .chain()
                    .in_set(WorldViewSystems)
                    .after(BodiesPosed)
                    .before(MeshesTagged)
                    .before(bevy::transform::TransformSystems::Propagate),
            );
    }
}

/// The shader a row compiles to in `content`, once this world holds it ([`hold_shaders`]).
pub fn compiled_shader(
    world: &World,
    content: &Content,
    shader: VfxShaderId,
) -> Option<Handle<Shader>> {
    let compiled = content.built::<CompiledVfxShaders>().0.get(&shader)?;
    let drawn_with = named(compiled.name());
    let shaders = world.get_resource::<VfxShaders>()?;
    (shaders.compiled.contains_key(&drawn_with.id())).then_some(drawn_with)
}

/// Has this world hold every shader `content` compiled for as long as anything holds that content,
/// whatever content the world is given since: what stands of a content is drawn by its own
/// shaders. Lets go of those of contents nothing holds any longer.
pub fn hold_shaders(world: &mut World, content: &Content) {
    if !world.contains_resource::<VfxShaders>() {
        return;
    }
    world.resource_scope(|world, mut shaders: Mut<VfxShaders>| {
        let mut assets = world.resource_mut::<Assets<Shader>>();
        for compiled in content.built::<CompiledVfxShaders>().0.values() {
            let id = named(compiled.name()).id();
            let holders = shaders.compiled.entry(id).or_insert_with(|| {
                assets
                    .insert(id, compiled.asset().clone())
                    .expect("a uuid asset id never goes stale");
                Vec::new()
            });
            let held = Arc::downgrade(compiled);
            if !holders.iter().any(|holder| holder.ptr_eq(&held)) {
                holders.push(held);
            }
        }
        shaders.compiled.retain(|id, holders| {
            holders.retain(|holder| holder.strong_count() > 0);
            if holders.is_empty() {
                assets.remove(*id);
            }
            !holders.is_empty()
        });
    });
}

/// The shaders this world holds, each with those of the contents holding it that compile to its
/// text.
#[derive(Resource, Default)]
struct VfxShaders {
    compiled: HashMap<AssetId<Shader>, Vec<Weak<CompiledVfxShader>>>,
}

fn load_shaders(world: &mut World) {
    let content = world.resource::<Content>().clone();
    hold_shaders(world, &content);
}

/// The handle of the shader asset named `name`.
fn named(name: &str) -> Handle<Shader> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut hasher);
    let uuid = Uuid::from_u128(u128::from(hasher.finish()) << 64 | u128::from(name.len() as u64));
    Handle::Uuid(uuid, PhantomData)
}

/// Paints the material `handle` as `painted`, unless `same` finds it painted so already: a
/// material written to is prepared anew for the GPU, so one that holds still is left alone.
fn repaint<M: Asset>(world: &mut World, handle: &Handle<M>, painted: M, same: fn(&M, &M) -> bool) {
    let mut materials = world.resource_mut::<Assets<M>>();
    if materials.get(handle).is_some_and(|was| same(was, &painted)) {
        return;
    }
    let Some(mut material) = materials.get_mut(handle) else {
        return;
    };
    *material = painted;
    drop(material);
    world.resource_mut::<FrameWork>().vfx_writes += 1;
}

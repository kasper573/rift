//! The content's shaders compiled as the renderer compiles them, without a GPU: each composed with
//! its stage's own header, as the client composes it, against bevy's shader libraries and the
//! engine's, under the shader defs of every pass the stage draws in, and validated. What a shader's
//! file alone can't show shows here: a header importing what no library holds, or a pass whose
//! defs leave the shader reading what isn't there.

use std::path::PathBuf;

use bevy::app::PluginsState;
use bevy::asset::AssetPath;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::settings::{RenderCreation, WgpuSettings};
use bevy::shader::{ShaderCache, ShaderCacheError, ShaderCacheSource};
use bevy::tasks::block_on;
use bevy::tasks::futures_lite::StreamExt;
use bevy::window::ExitCondition;
use rayon::prelude::*;

use super::render::{VfxMaterialsPlugin, compiled_shader};
use super::shader::{VfxShaderDef, VfxShaderId};
use super::stage::ShaderPass;
use crate::core::content::Content;
use crate::core::render::Look;
use crate::core::render::world::WorldScenePlugin;

/// A shader that doesn't compile in a pass it draws in, and what the compiler says.
#[derive(Clone, Debug)]
pub struct UncompiledShader {
    pub shader: VfxShaderId,
    pub pass: String,
    pub message: String,
}

/// Every shader of `content` that doesn't compile in a pass it draws in, as the renderer compiles
/// it for a game that looks as `look` says.
pub fn uncompiled(content: &Content, look: Look) -> Vec<UncompiledShader> {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin {
                render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                    backends: None,
                    ..default()
                })),
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>()
            .disable::<bevy::log::LogPlugin>(),
    )
    .add_plugins((WorldScenePlugin, VfxMaterialsPlugin))
    .insert_resource(look)
    .insert_resource(content.clone());
    settle(&mut app);
    let world = app.world();
    let libraries: Vec<(AssetId<Shader>, &Shader)> =
        world.resource::<Assets<Shader>>().iter().collect();
    let asked: Vec<(VfxShaderId, AssetId<Shader>)> = content
        .ids::<VfxShaderDef>()
        .filter_map(|id| Some((id, compiled_shader(world, content, id)?.id())))
        .collect();
    // A cache compiles one shader at a time, so each core takes a share of the shaders into a
    // cache of its own.
    let share = asked.len().div_ceil(rayon::current_num_threads()).max(1);
    asked
        .par_chunks(share)
        .flat_map_iter(|asked| {
            let mut cache: ShaderCache<(), ()> = ShaderCache::new((), validate);
            for (id, shader) in &libraries {
                cache.set_shader(*id, (*shader).clone());
            }
            let mut failed = Vec::new();
            for &(id, handle) in asked {
                for ShaderPass { name, defs } in (id.get(content).stage.spec().passes)() {
                    let message = match cache.get(0, handle, &defs) {
                        Ok(_) => continue,
                        Err(ShaderCacheError::ShaderImportNotYetAvailable) => {
                            "imports a module no shader library holds".to_owned()
                        }
                        Err(error) => error.to_string(),
                    };
                    failed.push(UncompiledShader {
                        shader: id,
                        pass: name.to_owned(),
                        message,
                    });
                }
            }
            failed
        })
        .collect()
}

/// Updates `app` until its shaders have loaded: the content's composed, and every library's,
/// which load as assets of their own a few frames on.
fn settle(app: &mut App) {
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    let embedded = embedded_files(app.world().resource::<AssetServer>());
    loop {
        app.update();
        let assets = app.world().resource::<AssetServer>();
        let loading = embedded
            .iter()
            .flat_map(|path| assets.get_path_ids(path))
            .any(|id| assets.load_state(id).is_loading());
        if !loading {
            return;
        }
    }
}

/// Every file embedded in the binary: the shader libraries among them, bevy's and the engine's,
/// load from there.
fn embedded_files(assets: &AssetServer) -> Vec<AssetPath<'static>> {
    let reader = assets
        .get_source("embedded")
        .expect("bevy's asset plugin registers the embedded source")
        .reader();
    let mut files = Vec::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let mut entries = block_on(reader.read_directory(&folder))
            .expect("a folder of the embedded source reads, being in memory");
        while let Some(entry) = block_on(entries.next()) {
            let folder = block_on(reader.is_directory(&entry))
                .expect("the embedded source tells a folder, being in memory");
            if folder {
                folders.push(entry);
            } else {
                files.push(AssetPath::from_path_buf(entry).with_source("embedded"));
            }
        }
    }
    files
}

/// Parses and validates a composed module as the GPU driver would.
fn validate(
    _: &(),
    source: ShaderCacheSource,
    _: &bevy::shader::ValidateShader,
) -> Result<(), ShaderCacheError> {
    let ShaderCacheSource::Wgsl(source) = source else {
        return Ok(());
    };
    let module = naga::front::wgsl::parse_str(&source)
        .map_err(|error| ShaderCacheError::CreateShaderModule(error.emit_to_string(&source)))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|error| ShaderCacheError::CreateShaderModule(error.emit_to_string(&source)))?;
    Ok(())
}

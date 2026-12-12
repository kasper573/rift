use bevy::app::PluginGroupBuilder;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::window::ExitCondition;

/// Bevy's plugins for a tool that draws with no window and exits once its work is done.
///
/// Pipelines are compiled on the frame that asks for them: compiled in the background, one could
/// still be inside the graphics driver when the tool exits, which crashes the process.
pub fn plugins() -> PluginGroupBuilder {
    DefaultPlugins
        .set(WindowPlugin {
            primary_window: None,
            exit_condition: ExitCondition::DontExit,
            ..default()
        })
        .set(RenderPlugin {
            synchronous_pipeline_compilation: true,
            ..default()
        })
        .disable::<bevy::winit::WinitPlugin>()
}

use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use wgpu::DeviceType;

/// Refuses to draw on a software renderer that stood in for a graphics card nobody could reach.
///
/// When a GPU's driver fails (its kernel module and libraries at different versions after an
/// update, say), the graphics library quietly falls back to a renderer on the CPU, which draws
/// the game at a few frames a second and wrongly. That is no way to play or edit a game, so a
/// program that lands on one exits and says why. A software renderer asked for by name, as a
/// machine with no GPU asks for one to draw a snapshot, is drawn on as asked.
pub struct HardwareAdapterPlugin;

impl Plugin for HardwareAdapterPlugin {
    fn build(&self, app: &mut App) {
        let named = std::env::var_os(ADAPTER_NAMED_BY).is_some();
        app.add_systems(Update, refuse_software_renderer.run_if(move || !named));
    }
}

/// The variable through which the graphics library is told which adapter to draw on.
const ADAPTER_NAMED_BY: &str = "WGPU_ADAPTER_NAME";

fn refuse_software_renderer(
    adapter: Option<Res<RenderAdapterInfo>>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(adapter) = adapter.filter(|adapter| adapter.is_added()) else {
        return;
    };
    if adapter.device_type == DeviceType::Cpu {
        error!(
            "No graphics card could be reached: the only adapter found is {} ({}), a renderer \
             on the CPU, which is too slow to play or edit a game and draws it wrongly. The \
             graphics card's driver may be broken, as after an update that needs a restart. \
             To draw on this adapter anyway, name it in {ADAPTER_NAMED_BY}.",
            adapter.name, adapter.driver
        );
        exit.write(AppExit::error());
    }
}

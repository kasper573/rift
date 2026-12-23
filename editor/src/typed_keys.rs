//! The keys as the interface reads them, each with the modifiers held as it went down. The reader
//! of bevy_egui, whose place this takes, gives every key of a frame the modifiers held as the frame
//! ends, so a chord pressed and let go within one frame loses them and types its letter.

use bevy::input::keyboard::{Key, KeyboardFocusLost, KeyboardInput};
use bevy::prelude::*;
use bevy_egui::helpers::{bevy_to_egui_key, bevy_to_egui_physical_key};
use bevy_egui::input::{EguiContextMessageReader, EguiInputEvent, ModifierKeysState};
use bevy_egui::{EguiClipboard, EguiGlobalSettings, EguiInputSet};
use ui::egui;

pub struct TypedKeysPlugin;

impl Plugin for TypedKeysPlugin {
    fn build(&self, app: &mut App) {
        let mut settings = app.world_mut().resource_mut::<EguiGlobalSettings>();
        let inputs = &mut settings.input_system_settings;
        inputs.run_write_keyboard_input_messages_system = false;
        app.add_systems(PreUpdate, write_keys.in_set(EguiInputSet::ReadBevyMessages));
    }
}

pub fn write_keys(
    mut held: Local<ModifierKeysState>,
    mut lost: MessageReader<KeyboardFocusLost>,
    mut keys: EguiContextMessageReader<KeyboardInput>,
    mut clipboard: ResMut<EguiClipboard>,
    mut events: MessageWriter<EguiInputEvent>,
) {
    if lost.read().count() > 0 {
        *held = ModifierKeysState::default();
    }
    for (message, context) in keys.read_with_non_window_focused(|message| message.window) {
        let pressed = message.state.is_pressed();
        match &message.logical_key {
            Key::Shift => held.shift = pressed,
            Key::Control => held.ctrl = pressed,
            Key::Alt => held.alt = pressed,
            Key::Super | Key::Meta => held.win = pressed,
            _ => {}
        }
        let mut write = |event| {
            events.write(EguiInputEvent { context, event });
        };
        if pressed && held.text_input_is_allowed() {
            match &message.logical_key {
                Key::Character(typed) if !typed.contains(char::is_control) => {
                    write(egui::Event::Text(typed.to_string()));
                }
                Key::Space => write(egui::Event::Text(" ".to_owned())),
                _ => {}
            }
        }
        let physical_key = bevy_to_egui_physical_key(&message.key_code);
        // A layout without Latin letters is known by where its keys stand.
        let Some(key) = bevy_to_egui_key(&message.logical_key).or(physical_key) else {
            continue;
        };
        let modifiers = held.to_egui_modifiers();
        write(egui::Event::Key {
            key,
            physical_key,
            pressed,
            repeat: false,
            modifiers,
        });
        if !(pressed && modifiers.command) {
            continue;
        }
        match key {
            egui::Key::C => write(egui::Event::Copy),
            egui::Key::X => write(egui::Event::Cut),
            egui::Key::V => {
                if let Some(text) = clipboard.get_text() {
                    write(egui::Event::Text(text));
                }
            }
            _ => {}
        }
    }
}

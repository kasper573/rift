use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState;
use bevy::input::keyboard::{Key as TypedKey, KeyCode, KeyboardFocusLost, KeyboardInput};
use bevy::prelude::{Entity, Messages, World};
use bevy_egui::EguiClipboard;
use bevy_egui::input::{EguiInputEvent, FocusedNonWindowEguiContext, WindowToEguiContextMap};
use editor::keymap::{EditorKey, KeyScope};
use editor::typed_keys;
use strum::VariantArray;
use ui::egui;
use ui::egui::{Context, Event, Key, Modifiers, RawInput};

#[test]
fn a_chord_claims_its_key_alone_with_more_modifiers_held_and_a_finer_step_keeps_its_key() {
    {
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        assert_eq!(pressed_by(Key::Z, ctrl_shift), vec![EditorKey::Redo]);
        assert_eq!(
            pressed_by(Key::Z, Modifiers::COMMAND),
            vec![EditorKey::Undo]
        );
        assert_eq!(
            pressed_by(Key::F5, Modifiers::SHIFT),
            vec![EditorKey::StopPlay]
        );
        assert_eq!(
            pressed_by(Key::P, Modifiers::SHIFT),
            vec![EditorKey::FootprintsOverlay]
        );
    }
    {
        let pressed = pressed_by(Key::ArrowLeft, Modifiers::SHIFT);
        assert_eq!(pressed, vec![EditorKey::Move]);
    }
}

#[test]
fn every_key_is_named_and_listed_in_the_sheet_once() {
    let listed: Vec<EditorKey> = KeyScope::VARIANTS
        .iter()
        .flat_map(|scope| scope.keys())
        .collect();
    assert_eq!(listed.len(), EditorKey::VARIANTS.len());
    for key in EditorKey::VARIANTS {
        assert!(listed.contains(key), "{key:?} is not on the sheet");
        assert!(!key.name().is_empty(), "{key:?} has no name");
        assert!(!key.about().is_empty(), "{key:?} says nothing");
    }
}

fn pressed_by(key: Key, modifiers: Modifiers) -> Vec<EditorKey> {
    let ctx = Context::default();
    let input = RawInput {
        events: vec![
            Event::ModifiersChanged(modifiers),
            Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            },
        ],
        ..RawInput::default()
    };
    let mut pressed = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        pressed = EditorKey::VARIANTS
            .iter()
            .copied()
            .filter(|editor_key| ui.input(|i| editor_key.pressed(i)))
            .collect();
    });
    output.textures_delta.clear();
    pressed
}

#[test]
fn a_field_typed_into_keeps_undo_to_itself_and_ctrl_s_does_nothing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = crate::support::open(crate::support::game(), &scratch);
    let made = editor::rows::new_file(&mut editor, "npc", "Hog", None).expect("a new npc");
    let told = editor.messages.newest().cloned();
    let mut frames = crate::support::Frames::new(egui::vec2(800.0, 600.0));
    let mut typed = String::new();
    let mut frame = |editor: &mut editor::app::Editor, events: Vec<Event>| {
        frames.run(events, |ui| {
            ui.text_edit_singleline(&mut typed).request_focus();
            editor::shell::shortcuts(editor, ui.ctx());
        });
    };

    frame(&mut editor, Vec::new());
    frame(&mut editor, crate::support::key(Key::Z, Modifiers::COMMAND));
    assert!(crate::support::files(&mut editor).contains(&made));
    frame(&mut editor, crate::support::key(Key::S, Modifiers::COMMAND));
    assert!(!editor.busy.is_busy());
    assert_eq!(editor.messages.newest().cloned(), told);
    assert_eq!(typed, "");
    let project = editor.project.as_ref().expect("a project");
    assert_eq!(project.history.applied(), project.history.steps().len());
}

#[test]
fn a_chord_pressed_and_let_go_within_one_frame_is_the_chord_and_types_nothing() {
    let mut world = World::new();
    world.init_resource::<Messages<KeyboardFocusLost>>();
    world.init_resource::<Messages<KeyboardInput>>();
    world.init_resource::<Messages<EguiInputEvent>>();
    world.init_resource::<EguiClipboard>();
    world.init_resource::<WindowToEguiContextMap>();
    let window = world.spawn_empty().id();
    world.insert_resource(FocusedNonWindowEguiContext(window));
    let ctrl = (KeyCode::ControlLeft, TypedKey::Control);
    let a = (KeyCode::KeyA, TypedKey::Character("a".into()));
    for ((key_code, logical_key), state) in [
        (ctrl.clone(), ButtonState::Pressed),
        (a.clone(), ButtonState::Pressed),
        (a.clone(), ButtonState::Released),
        (ctrl, ButtonState::Released),
        (a, ButtonState::Pressed),
    ] {
        world.write_message(typed(window, key_code, logical_key, state));
    }

    let ran = world.run_system_once(typed_keys::write_keys);
    ran.expect("the keys are read");

    let events: Vec<Event> = world
        .resource_mut::<Messages<EguiInputEvent>>()
        .drain()
        .map(|written| written.event)
        .collect();
    let presses: Vec<Modifiers> = events
        .iter()
        .filter_map(|event| match event {
            Event::Key {
                key: Key::A,
                pressed: true,
                modifiers,
                ..
            } => Some(*modifiers),
            _ => None,
        })
        .collect();
    assert!(presses[0].command && presses[1].is_none(), "{events:?}");
    let texts = events
        .iter()
        .filter(|event| matches!(event, Event::Text(_)));
    assert_eq!(texts.count(), 1, "only the letter typed alone: {events:?}");
}

fn typed(
    window: Entity,
    key_code: KeyCode,
    logical_key: TypedKey,
    state: ButtonState,
) -> KeyboardInput {
    KeyboardInput {
        key_code,
        logical_key,
        state,
        text: None,
        repeat: false,
        window,
    }
}

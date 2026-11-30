use bevy::prelude::*;
use bevy_egui::EguiPreUpdateSet;
use bevy_egui::input::EguiWantsInput;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::map::InputAction;
use crate::core::gui;
use crate::systems::dialogue::stage;
use crate::systems::hud;

/// Where the player is this frame, innermost first: the place that decides which actions are
/// read.
#[derive(
    Resource, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq,
)]
#[serde(rename_all = "snake_case")]
pub enum InputScope {
    /// The interface has the keyboard: a text field, or a list that is open.
    Typing,
    /// A modal is up.
    Modal,
    /// Talking, with or without a panel docked.
    Conversation,
    /// On a screen outside the world, such as choosing a character.
    Screen,
    Menu,
    #[default]
    World,
}

impl InputAction {
    /// Where the action is read as a key or a held button. A click or a drag on a widget is read
    /// wherever the widget is drawn, and a turn of the wheel wherever the pointer is.
    pub fn scopes(self) -> &'static [InputScope] {
        use InputScope::{Conversation, Menu, Modal, Screen, Typing, World};
        match self {
            InputAction::SubmitText
            | InputAction::CompleteText
            | InputAction::PageBack
            | InputAction::PageForward
            | InputAction::NextChatTab
            | InputAction::PreviousChatTab
            | InputAction::RecallEarlier
            | InputAction::RecallLater => &[Typing],
            InputAction::TakeDefault => &[Modal],
            InputAction::PickChoice | InputAction::ChoosePrevious | InputAction::ChooseNext => {
                &[Conversation, Screen]
            }
            InputAction::Randomize => &[Screen],
            InputAction::Advance
            | InputAction::Choice1
            | InputAction::Choice2
            | InputAction::Choice3
            | InputAction::Choice4
            | InputAction::Choice5
            | InputAction::Choice6
            | InputAction::Choice7
            | InputAction::Choice8
            | InputAction::Choice9 => &[Conversation],
            InputAction::AcceptRequest | InputAction::DenyRequest => &[Conversation, Menu, World],
            InputAction::Respawn
            | InputAction::TurnLeft
            | InputAction::TurnRight
            | InputAction::TiltUp
            | InputAction::TiltDown
            | InputAction::CameraHome
            | InputAction::ZoomIn
            | InputAction::ZoomOut
            | InputAction::Emotes
            | InputAction::NameItems
            | InputAction::StepOff
            | InputAction::ActorOptions => &[World],
            InputAction::OpenCharacter
            | InputAction::OpenSkills
            | InputAction::OpenQuests
            | InputAction::OpenMap
            | InputAction::OpenHistory
            | InputAction::OpenSocial
            | InputAction::OpenSettings
            | InputAction::BarSlot1
            | InputAction::BarSlot2
            | InputAction::BarSlot3
            | InputAction::BarSlot4
            | InputAction::BarSlot5
            | InputAction::BarSlot6
            | InputAction::BarSlot7
            | InputAction::BarSlot8
            | InputAction::BarSlot9
            | InputAction::FocusChat => &[Menu, World],
            InputAction::Dismiss
            | InputAction::Interact
            | InputAction::TurnCamera
            | InputAction::TiltCamera
            | InputAction::Select
            | InputAction::InspectItem
            | InputAction::UseItem
            | InputAction::DropItem
            | InputAction::SplitStack
            | InputAction::PlaceItem
            | InputAction::PlaceStack
            | InputAction::CarryItem
            | InputAction::PinToBar
            | InputAction::RaiseRank
            | InputAction::LowerRank
            | InputAction::InspectSkill
            | InputAction::UseSlot
            | InputAction::SlotOptions
            | InputAction::AddToChat => &[Typing, Modal, Conversation, Screen, Menu, World],
        }
    }
}

/// Whether the place the player is in reads `action`.
pub fn reads(world: &World, action: InputAction) -> bool {
    action.scopes().contains(world.resource::<InputScope>())
}

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<InputScope>()
        .add_systems(PreUpdate, decide.before(EguiPreUpdateSet::BeginPass));
}

// Before the interface begins its pass, where a key may hand the keyboard on: a press is read in
// the place the player was in when they made it, so one press never takes two steps.
fn decide(world: &mut World) {
    let scope = if typing(world) {
        InputScope::Typing
    } else if hud::confirming(world) {
        InputScope::Modal
    } else if crate::systems::screen::choosing_character(world) {
        InputScope::Screen
    } else if stage::leavable(world) {
        InputScope::Conversation
    } else if hud::menu::is_open(world) {
        InputScope::Menu
    } else {
        InputScope::World
    };
    world.resource_mut::<InputScope>().set_if_neq(scope);
}

fn typing(world: &World) -> bool {
    let list_open = world
        .get_resource::<EguiWantsInput>()
        .is_some_and(EguiWantsInput::is_popup_open);
    list_open || gui::context(world).is_some_and(|gui| gui.text_edit_focused())
}
